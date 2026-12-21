//! Sessions, their lease and the steps of a turn against a real PostgreSQL.

use std::time::Duration;

use serde_json::json;
use switchboard_core::{
    Error,
    content::{ContentBlock, Message},
    environment::{EnvironmentConfig, Networking, Packages},
    event::{Confirmation, EventBody, IncomingEvent, StopReason},
    id::{Kind, new_id},
    service::EventQuery,
    session::{SessionAgent, SessionStatus},
};
use switchboard_db::{
    Db,
    run::{After, CallKind, CallStatus, Thread, ToolCall},
    sessions::SessionRecord,
    testing::TestDb,
    wake::Wake,
};

const LEASE: Duration = Duration::from_secs(60);

fn message(text: &str) -> IncomingEvent {
    IncomingEvent::Message {
        content: vec![ContentBlock::text(text)],
    }
}

async fn session(db: &Db, first: &str) -> String {
    session_with_id(db, None, first).await
}

async fn session_with_id(db: &Db, id: Option<String>, first: &str) -> String {
    let agent: SessionAgent =
        serde_json::from_value(json!({"name": "ops", "model": {"id": "m"}})).expect("an agent");
    let spaces = db.spaces().await.expect("the workspaces");
    let record = SessionRecord {
        id,
        space_id: spaces[0].id.clone(),
        title: None,
        agent,
        deployment_id: None,
        environment_id: "env_1".into(),
        environment: EnvironmentConfig {
            packages: Packages::default(),
            networking: Networking::Unrestricted,
        },
        vault_ids: Vec::new(),
        resources: Vec::new(),
        budget: None,
        metadata: std::collections::BTreeMap::new(),
        first_message: if first.is_empty() {
            Vec::new()
        } else {
            vec![ContentBlock::text(first)]
        },
        uploads: Vec::new(),
        sender: None,
    };
    db.create_session(&record).await.expect("a session").id
}

async fn main_thread(db: &Db, session: &str) -> Thread {
    db.threads(session).await.expect("threads").remove(0)
}

fn call(thread: &Thread, kind: CallKind, status: CallStatus) -> ToolCall {
    ToolCall {
        id: new_id(Kind::Event),
        thread_id: thread.id.clone(),
        provider_call_id: "call_1".into(),
        kind,
        mcp_server_name: None,
        name: "tool".into(),
        input: json!({}),
        status,
        result: Vec::new(),
        is_error: false,
    }
}

/// Records a call that waits for the outside and pauses the session for it.
async fn pause(
    db: &Db,
    id: &str,
    owner: &str,
    kind: CallKind,
    status: CallStatus,
) -> (ToolCall, After) {
    let thread = main_thread(db, id).await;
    let call = call(&thread, kind, status);
    let mut step = db.step(id, owner).await.expect("a step");
    let body = EventBody::AgentCustomToolUse {
        name: "tool".into(),
        input: json!({}),
    };
    step.new_call(&thread, &call, &body)
        .await
        .expect("recorded");
    step.commit().await.expect("committed");
    let stop = StopReason::RequiresAction {
        event_ids: vec![call.id.clone()],
    };
    let after = db
        .step(id, owner)
        .await
        .expect("a step")
        .end_turn(&thread, stop)
        .await
        .expect("paused");
    (call, after)
}

fn result(call: &ToolCall) -> IncomingEvent {
    IncomingEvent::CustomToolResult {
        custom_tool_use_id: call.id.clone(),
        content: vec![ContentBlock::text("done")],
        is_error: false,
    }
}

async fn status(db: &Db, id: &str) -> SessionStatus {
    db.session(id).await.expect("read").expect("found").status
}

#[tokio::test]
async fn a_session_gets_the_id_its_caller_recorded() {
    let test = TestDb::new().await;
    let recorded = new_id(Kind::Session);
    let id = session_with_id(&test.db, Some(recorded.clone()), "hello").await;
    assert_eq!(id, recorded);
}

#[tokio::test]
async fn one_pod_runs_a_session_and_a_lost_lease_writes_nothing() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "hello").await;
    assert_eq!(
        db.orphaned_sessions().await.expect("listed"),
        std::slice::from_ref(&id)
    );
    let (left, right) = tokio::join!(
        db.claim_session(&id, "a", LEASE),
        db.claim_session(&id, "b", LEASE)
    );
    assert!(left.expect("claimed") != right.expect("claimed"));

    sqlx::query("update sessions set lease_owner = 'a', lease_until = now() - interval '1 second'")
        .execute(db.pool())
        .await
        .expect("expired");
    assert!(db.claim_session(&id, "c", LEASE).await.expect("taken over"));
    assert!(!db.renew_session(&id, "a", LEASE).await.expect("renewed"));
    assert!(matches!(db.step(&id, "a").await, Err(Error::Conflict(_))));
    db.step(&id, "c").await.expect("the new owner goes on");
}

#[tokio::test]
async fn messages_that_arrive_during_a_turn_start_the_next_one() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "one").await;
    assert!(db.claim_session(&id, "a", LEASE).await.expect("claimed"));
    let thread = main_thread(db, &id).await;
    let mut step = db.step(&id, "a").await.expect("step");
    let content = step.take_messages().await.expect("taken");
    assert_eq!(content, [ContentBlock::text("one")]);
    step.append_message(&thread, &Message::user(content))
        .await
        .expect("stored");
    step.commit().await.expect("committed");

    db.send(&id, vec![message("two"), message("three")])
        .await
        .expect("queued");
    let after = db
        .step(&id, "a")
        .await
        .expect("step")
        .end_turn(&thread, StopReason::EndTurn)
        .await;
    assert_eq!(after.expect("ended"), After::GoOn);
    let mut step = db.step(&id, "a").await.expect("still ours");
    assert_eq!(step.take_messages().await.expect("taken").len(), 2);
    step.commit().await.expect("committed");
    let after = db
        .step(&id, "a")
        .await
        .expect("step")
        .end_turn(&thread, StopReason::EndTurn)
        .await;
    assert_eq!(after.expect("ended"), After::Idle);
    assert_eq!(status(db, &id).await, SessionStatus::Idle);

    db.send(&id, vec![message("four")]).await.expect("woken");
    assert_eq!(status(db, &id).await, SessionStatus::Running);
    let events = db
        .events(&id, &EventQuery::default())
        .await
        .expect("events");
    let numbers: Vec<i64> = events.iter().map(|event| event.seq).collect();
    assert_eq!(
        numbers,
        (1..=i64::try_from(events.len()).expect("few")).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn a_paused_session_waits_for_its_result() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "one").await;
    assert!(db.claim_session(&id, "a", LEASE).await.expect("claimed"));
    let (call, after) = pause(db, &id, "a", CallKind::Custom, CallStatus::NeedsResult).await;
    assert_eq!(after, After::Idle);

    db.send(&id, vec![message("patience")])
        .await
        .expect("taken");
    assert_eq!(
        status(db, &id).await,
        SessionStatus::Idle,
        "a message does not end the pause"
    );
    // two pods answer the same call at once: it counts once
    let (left, right) = tokio::join!(
        db.send(&id, vec![result(&call)]),
        db.send(&id, vec![result(&call)])
    );
    assert!(left.is_ok() != right.is_ok());
    assert_eq!(status(db, &id).await, SessionStatus::Running);
    let open = db.open_calls(&call.thread_id).await.expect("calls");
    assert_eq!(
        (open[0].status, open[0].result.len()),
        (CallStatus::Done, 1)
    );
}

#[tokio::test]
async fn an_answer_that_is_faster_than_the_pause_is_not_lost() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "one").await;
    assert!(db.claim_session(&id, "a", LEASE).await.expect("claimed"));
    let thread = main_thread(db, &id).await;
    let call = call(&thread, CallKind::Custom, CallStatus::NeedsResult);
    let mut step = db.step(&id, "a").await.expect("step");
    let body = EventBody::AgentCustomToolUse {
        name: "tool".into(),
        input: json!({}),
    };
    step.new_call(&thread, &call, &body)
        .await
        .expect("recorded");
    step.commit().await.expect("committed");
    db.send(&id, vec![result(&call)]).await.expect("answered");
    let stop = StopReason::RequiresAction {
        event_ids: vec![call.id.clone()],
    };
    let after = db
        .step(&id, "a")
        .await
        .expect("step")
        .end_turn(&thread, stop)
        .await
        .expect("asked");
    assert_eq!(after, After::GoOn);
}

#[tokio::test]
async fn people_allow_and_deny_calls_once() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "one").await;
    assert!(db.claim_session(&id, "a", LEASE).await.expect("claimed"));
    let (call, _) = pause(
        db,
        &id,
        "a",
        CallKind::Toolset,
        CallStatus::NeedsConfirmation,
    )
    .await;
    let deny = IncomingEvent::ToolConfirmation {
        tool_use_id: call.id.clone(),
        result: Confirmation::Deny,
        deny_message: Some("not now".into()),
    };
    db.send(&id, vec![deny.clone()]).await.expect("denied");
    assert!(matches!(
        db.send(&id, vec![deny]).await,
        Err(Error::Conflict(_))
    ));
    let open = db.open_calls(&call.thread_id).await.expect("calls");
    assert!(open[0].is_error && open[0].status == CallStatus::Done);
    assert!(
        open[0].result[0]
            .as_text()
            .expect("text")
            .contains("not now")
    );
}

#[tokio::test]
async fn a_failed_send_records_nothing() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "").await;
    let unknown = IncomingEvent::CustomToolResult {
        custom_tool_use_id: "sevt_unknown1".into(),
        content: Vec::new(),
        is_error: false,
    };
    assert!(db.send(&id, vec![message("one"), unknown]).await.is_err());
    assert!(
        db.events(&id, &EventQuery::default())
            .await
            .expect("events")
            .is_empty()
    );
    assert_eq!(status(db, &id).await, SessionStatus::Idle);
    db.send(&id, vec![IncomingEvent::Interrupt {}])
        .await
        .expect("nothing to interrupt");
    assert_eq!(status(db, &id).await, SessionStatus::Idle);
}

#[tokio::test]
async fn archived_sessions_take_nothing_more() {
    let test = TestDb::new().await;
    let db = &test.db;
    let id = session(db, "one").await;
    assert!(
        matches!(db.archive_session(&id).await, Err(Error::Conflict(_))),
        "it runs"
    );
    assert!(db.claim_session(&id, "a", LEASE).await.expect("claimed"));
    db.set_sandbox(&id, "a", Some("box"))
        .await
        .expect("recorded");
    let thread = main_thread(db, &id).await;
    db.step(&id, "a")
        .await
        .expect("step")
        .end_turn(&thread, StopReason::BudgetReached)
        .await
        .expect("ended");
    assert_eq!(
        db.archive_session(&id).await.expect("archived").as_deref(),
        Some("box")
    );
    assert_eq!(db.archive_session(&id).await.expect("again"), None);
    assert!(matches!(
        db.send(&id, vec![message("two")]).await,
        Err(Error::Conflict(_))
    ));
    db.delete_session(&id).await.expect("deleted");
    db.delete_session(&id).await.expect("deleted already");
}

#[tokio::test]
async fn every_pod_hears_about_new_events() {
    let test = TestDb::new().await;
    let other = Db::connect(&test.url, TestDb::cipher())
        .await
        .expect("a second pod");
    let wake = Wake::start(&other);
    let (mut events, mut text) = (wake.events(), wake.text());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let id = session(&test.db, "one").await;
    let heard = tokio::time::timeout(Duration::from_secs(5), events.recv()).await;
    assert_eq!(heard.expect("in time").expect("open"), id);
    test.db
        .send_text(&id, None, &"ä\"".repeat(3_000))
        .await
        .expect("sent");
    let mut received = String::new();
    while received.chars().count() < 6_000 {
        let delta = tokio::time::timeout(Duration::from_secs(5), text.recv()).await;
        received.push_str(&delta.expect("in time").expect("open").text);
    }
    assert_eq!(received, "ä\"".repeat(3_000));
}

#[tokio::test]
async fn uploads_belong_to_one_session_and_follow_its_sandbox() {
    let test_db = TestDb::new().await;
    let db = &test_db.db;
    let upload = db.put_upload("a.csv", b"1").await.expect("stored");
    let ids = vec![upload.clone()];
    let (one, other) = (session(db, "").await, session(db, "").await);
    let send = |id: String| {
        let ids = ids.clone();
        async move { db.send_from(&id, None, vec![message("Look")], &ids).await }
    };
    send(one.clone()).await.expect("sent");
    send(one.clone()).await.expect("the session has it already");
    assert!(send(other.clone()).await.is_err());
    let events = db.events(&other, &EventQuery::default()).await;
    assert!(events.expect("events").is_empty(), "all or nothing");

    let missing = async |sandbox: &str| db.missing_uploads(&one, sandbox).await.expect("read");
    assert_eq!(missing("first").await, [(upload.clone(), "a.csv".into())]);
    db.set_upload_placed(&upload, "first").await.expect("kept");
    assert!(missing("first").await.is_empty());
    assert_eq!(missing("second").await.len(), 1, "a new sandbox is empty");

    let attachment = db.put_file("b.csv", "text/csv", b"1", None).await;
    let attachment = vec![attachment.expect("stored")];
    assert!(db.uploads(&attachment).await.is_err(), "not an upload");
    db.delete_session(&one).await.expect("deleted");
    assert_eq!(db.file_content(&upload).await.expect("read"), None);
}

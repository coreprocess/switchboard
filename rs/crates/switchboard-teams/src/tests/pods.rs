//! Several pods, and pods that die.

use std::time::Duration;

use serde_json::json;
use switchboard_core::event::EventBody;

use super::support::{
    CHANNEL, CONVERSATION_DEPLOYMENT, TEAM,
    agent::{Gate, Turn},
    bench::{Bench, Options, Said, bench},
    eventually, jane, settle,
};
use crate::{
    sessions::{WORKING_TEXT, end_notice},
    store::{
        jobs::RunStatus,
        sessions::{RunRef, SessionEntry, SessionKind, SessionState},
    },
};

async fn two_pods() -> Bench {
    bench(Options {
        pods: 2,
        ..Options::default()
    })
    .await
}

async fn lease_owner(bench: &Bench, session_id: &str) -> Option<String> {
    let entry = bench
        .sb()
        .store
        .session_entry(session_id)
        .await
        .expect("read");
    entry.expect("there").lease_owner
}

#[tokio::test(flavor = "multi_thread")]
async fn another_pod_takes_over_a_session_whose_pod_died() {
    let bench = two_pods().await;
    let gate = Gate::default();
    let at_gate = gate.clone();
    bench.sessions.script(move |turn: Turn| {
        let gate = at_gate.clone();
        async move {
            gate.pass().await;
            turn.say("Finally done.");
        }
    });
    let root = bench.say("slow").await;
    bench.shows(&root, WORKING_TEXT).await;
    let session_id = bench.owner(&root).await;
    // the follower "dies": its lease belongs to a pod that never renews it, and it loses it with the next renewal
    sqlx::query("update teams_sessions set lease_owner = 'pod-dead', lease_until = $2 where session_id = $1")
        .bind(&session_id)
        .bind(bench.clock.now() + Duration::from_secs(1))
        .execute(bench.sb().store.pool())
        .await
        .expect("stored");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        lease_owner(&bench, &session_id).await.as_deref(),
        Some("pod-dead")
    );
    gate.open();
    bench.shows(&root, "Finally done.").await;
    assert_eq!(bench.world.shown(&root), ["Finally done."]);
    eventually("the lease is given back", async || {
        lease_owner(&bench, &session_id).await.is_none()
    })
    .await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pod_that_stops_hands_its_sessions_over() {
    let bench = two_pods().await;
    let gate = Gate::default();
    let at_gate = gate.clone();
    bench.sessions.script(move |turn: Turn| {
        let gate = at_gate.clone();
        async move {
            gate.pass().await;
            turn.say("Done on another pod.");
        }
    });
    let root = bench.say("slow").await;
    bench.shows(&root, WORKING_TEXT).await;
    let session_id = bench.owner(&root).await;
    let owner = lease_owner(&bench, &session_id).await.expect("followed");
    let index = usize::from(owner == "pod-1");
    bench.pods[index].stop().await;
    assert_ne!(lease_owner(&bench, &session_id).await, Some(owner));
    gate.open();
    bench.shows(&root, "Done on another pod.").await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_seen_by_two_pods_is_carried_out_once() {
    let bench = two_pods().await;
    let root = bench.answered("plain question").await;
    let session_id = bench.owner(&root).await;
    let input = json!({ "text": "Only once" });
    let call = bench
        .sessions
        .emit_call(&session_id, "send_update", input.clone(), async |_| {})
        .await;
    let answer = async |pod: usize| {
        bench.pods[pod]
            .answer_call(&session_id, &call, "send_update", &input)
            .await
            .expect("answered");
    };
    tokio::join!(answer(0), answer(1));
    settle().await;
    let shown = bench.world.shown(&root);
    assert_eq!(shown.iter().filter(|text| *text == "Only once").count(), 1);
    assert_eq!(bench.sessions.results(&session_id, &call).len(), 1);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn any_pod_takes_replies() {
    let bench = two_pods().await;
    let root = bench.say_to(1, Said::new("which pod?")).await;
    bench.shows(&root, "Echo: which pod?").await;
    bench.say_to(0, Said::reply(&root, "the other one")).await;
    bench.shows(&root, "Echo: the other one").await;
    bench.created(1).await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_seen_by_two_pods_is_told_once() {
    let bench = two_pods().await;
    let root = bench.answered("hello").await;
    let session_id = bench.owner(&root).await;
    tokio::join!(
        async {
            bench.pods[0]
                .end_session(&session_id, "terminated")
                .await
                .expect("ended")
        },
        async {
            bench.pods[1]
                .end_session(&session_id, "terminated")
                .await
                .expect("ended")
        }
    );
    settle().await;
    let notices = bench.world.shown(&root);
    let notices = notices.iter().filter(|text| text.starts_with("ℹ️")).count();
    assert_eq!(notices, 1);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn answers_are_relayed_without_any_report() {
    let bench = two_pods().await;
    let root = bench.answered("hello").await;
    let session_id = bench.owner(&root).await;
    eventually("nobody follows", async || {
        lease_owner(&bench, &session_id).await.is_none()
    })
    .await;
    bench
        .sessions
        .silent
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let message = switchboard_core::event::IncomingEvent::Message {
        content: vec![switchboard_core::content::ContentBlock::text("unheard")],
    };
    let sessions: &dyn switchboard_core::service::SessionService = &*bench.sessions;
    sessions
        .send(&session_id, vec![message])
        .await
        .expect("taken");
    bench.shows(&root, "Echo: unheard").await;
    let answers = bench.sessions.bodies(&session_id, |body| match body {
        EventBody::AgentMessage { .. } => Some(()),
        _ => None,
    });
    assert_eq!(answers.len(), 2);
    bench.stop().await;
}

/// What a pod leaves behind that died between recording a session and creating it.
async fn record_without_session(bench: &Bench, root_id: Option<&str>, run: Option<RunRef>) {
    let now = bench.clock.now();
    let (job_id, run_key) = run.map(|run| (run.job_id, run.run_key)).unzip();
    let entry = SessionEntry {
        session_id: "sesn_neverborn".to_owned(),
        team_id: TEAM.to_owned(),
        channel_id: CHANNEL.to_owned(),
        kind: job_id
            .as_ref()
            .map_or(SessionKind::Conversation, |_| SessionKind::Job),
        root_id: root_id.map(str::to_owned),
        job_id,
        run_key,
        deployment_id: CONVERSATION_DEPLOYMENT.to_owned(),
        ordinal: 1,
        state: SessionState::Active,
        end_reason: None,
        ended_at: None,
        watermark: 0,
        lease_owner: Some("pod-dead".to_owned()),
        lease_until: Some(now + Duration::from_secs(1)),
        working_message_id: None,
        stopping: None,
        created_at: now,
        last_activity: now,
    };
    let stored = bench.sb().store.insert_session(&entry).await;
    stored.expect("stored");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_pod_died_before_creating_it_is_told_once() {
    let bench = two_pods().await;
    let post = bench.person_post(None, "hello", &jane());
    bench.world.person_posted(post.clone());
    record_without_session(&bench, Some(&post.id), None).await;
    let notice = end_notice("deleted");
    bench.shows(&post.id, &notice).await;
    bench.reply(&post.id, "anyone?").await;
    bench.shows(&post.id, "Echo: anyone?").await;
    settle().await;
    assert_eq!(bench.world.shown(&post.id), [&notice, "Echo: anyone?"]);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_whose_pod_died_before_creating_its_session_fails() {
    let bench = two_pods().await;
    let job = bench.add_job("0 3 * * *", false).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    assert!(store.claim_run(&job, "manual", now).await.expect("stored"));
    let run = RunRef {
        job_id: job.job_id.clone(),
        run_key: "manual".to_owned(),
    };
    record_without_session(&bench, None, Some(run)).await;
    eventually("the channel learns of it", async || {
        !bench
            .world
            .own_threads("⚠️ **A job run failed**")
            .is_empty()
    })
    .await;
    settle().await;
    assert_eq!(bench.world.own_threads("").len(), 1);
    let run = store.latest_run(&job.job_id).await.expect("read");
    assert_eq!(run.expect("there").status, RunStatus::Failed);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_known_by_the_id_it_was_recorded_with() {
    let bench = two_pods().await;
    bench.sessions.fail_creation();
    let root = bench.say("hello").await;
    let count = async || {
        let count = sqlx::query_scalar("select count(*) from teams_sessions");
        let count: i64 = count
            .fetch_one(bench.sb().store.pool())
            .await
            .expect("read");
        count
    };
    assert_eq!(count().await, 0, "what was not created is not recorded");
    bench.reply(&root, "again").await;
    bench.shows(&root, "Echo: again").await;
    assert_eq!(bench.sessions.ids(), [bench.owner(&root).await]);
    assert_eq!(count().await, 1);
    bench.stop().await;
}

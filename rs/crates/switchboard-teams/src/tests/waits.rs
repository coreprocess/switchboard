//! The tool `wait`.

use std::time::Duration;

use serde_json::{Value, json};

use super::support::{
    CHANNEL,
    agent::{Gate, Turn},
    bench::{Bench, Options, Said, bench},
    eventually, settle,
};
use crate::{
    sessions::WORKING_TEXT,
    store::tool_calls::{CallStatus, Watched},
    tools::waits::SeenMessage,
};

const OWN_MESSAGE_HINT: &str = "A message for you is waiting. End your turn to receive it.";

async fn waiting_bench(pods: usize) -> Bench {
    let bench = bench(Options {
        pods,
        ..Options::default()
    })
    .await;
    bench.sessions.script(async |turn: Turn| {
        let last = turn.last_line();
        match last.strip_prefix("wait ") {
            Some(input) => {
                let input = serde_json::from_str(input).expect("JSON");
                let waited = turn.call("wait", input).await;
                turn.say(format!("Waited: {}", waited.text));
            }
            None => turn.say(format!("Echo: {last}")),
        }
    });
    bench
}

/// What the agent learned from its wait, once it ended.
async fn waited(bench: &Bench, root: &str) -> Value {
    let result = async || {
        let shown = bench.world.shown(root);
        shown
            .iter()
            .find_map(|text| text.strip_prefix("Waited: ").map(str::to_owned))
    };
    eventually("the wait ends", async || result().await.is_some()).await;
    serde_json::from_str(&result().await.expect("just seen")).expect("a JSON result")
}

async fn is_waiting(bench: &Bench, root: &str) {
    eventually("the wait begins", async || {
        let session_id = bench.owner(root).await;
        let entry = bench
            .sb()
            .store
            .session_entry(&session_id)
            .await
            .expect("read");
        entry.is_some_and(|entry| entry.lease_owner.is_none() && entry.working_message_id.is_some())
            && bench.sessions.status(&session_id) == switchboard_core::session::SessionStatus::Idle
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_ends_at_its_deadline() {
    let bench = waiting_bench(1).await;
    let root = bench.say(r#"wait {"minutes":0.01}"#).await;
    assert_eq!(waited(&bench, &root).await, json!({ "reason": "timeout" }));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_lasts_five_minutes_at_most() {
    let bench = waiting_bench(1).await;
    let root = bench.say(r#"wait {"minutes":60}"#).await;
    is_waiting(&bench, &root).await;
    bench.advance(Duration::from_secs(4 * 60));
    settle().await;
    assert_eq!(bench.world.shown(&root), [WORKING_TEXT]);
    bench.advance(Duration::from_secs(61));
    assert_eq!(waited(&bench, &root).await, json!({ "reason": "timeout" }));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_in_a_watched_thread_ends_the_wait() {
    let bench = waiting_bench(2).await;
    let watched = bench.answered("news here").await;
    let input = json!({ "minutes": 1, "conversation_id": watched });
    let root = bench.say(&format!("wait {input}")).await;
    is_waiting(&bench, &root).await;
    bench
        .say_to(1, Said::reply(&watched, "A new finding"))
        .await;
    let result = waited(&bench, &root).await;
    assert_eq!(result["reason"], "conversation_message");
    assert_eq!(result["conversation_id"], watched.as_str());
    assert_eq!(result["message"]["from"], "Jane Doe");
    assert_eq!(result["message"]["text"], "A new finding");
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_does_not_wait_for_its_own_thread() {
    let bench = waiting_bench(1).await;
    let post = bench.person_post(None, "", &super::support::jane());
    let text = format!(r#"wait {{"minutes":1,"conversation_id":"{}"}}"#, post.id);
    let post = crate::tests::support::world::Post { text, ..post };
    bench.world.person_posted(post.clone());
    bench.deliver(0, &post, Vec::new()).await;
    eventually("the refusal", async || {
        let shown = bench.world.shown(&post.id);
        shown
            .iter()
            .any(|text| text.starts_with("Waited: ") && text.contains("own conversation"))
    })
    .await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_for_the_session_end_its_wait_once() {
    let bench = waiting_bench(2).await;
    let root = bench.say(r#"wait {"minutes":5}"#).await;
    is_waiting(&bench, &root).await;
    tokio::join!(
        bench.say_to(0, Said::reply(&root, "Reply on pod 0")),
        bench.say_to(1, Said::reply(&root, "Reply on pod 1"))
    );
    let result = waited(&bench, &root).await;
    assert_eq!(
        result,
        json!({ "reason": "own_message", "hint": OWN_MESSAGE_HINT })
    );
    eventually("an answer to both", async || {
        let shown = bench.world.shown(&root).join("\n");
        shown.contains("Echo: Reply on pod")
    })
    .await;
    let session_id = bench.owner(&root).await;
    let received = bench.sessions.received(&session_id).join("\n");
    assert!(received.contains("Reply on pod 0") && received.contains("Reply on pod 1"));
    let results = bench.sessions.bodies(&session_id, |body| {
        (body.type_name() == "user.custom_tool_result").then_some(())
    });
    assert_eq!(results.len(), 1, "answered once");
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_from_before_the_wait_ends_it_at_once() {
    let bench = bench(Options::default()).await;
    let (work, hold) = (Gate::default(), Gate::default());
    let gates = (work.clone(), hold.clone());
    bench.sessions.script(move |turn: Turn| {
        let (work, hold) = gates.clone();
        async move {
            if turn.last_line() == "work, then wait" {
                work.pass().await;
                let waited = turn.call("wait", json!({ "minutes": 1 })).await;
                turn.say(format!("Waited: {}", waited.text));
                return;
            }
            hold.pass().await;
            turn.say(format!("Echo: {}", turn.last_line()));
        }
    });
    let root = bench.say("work, then wait").await;
    bench.shows(&root, WORKING_TEXT).await;
    bench.reply(&root, "Queued question").await;
    work.open();
    assert_eq!(waited(&bench, &root).await["reason"], "own_message");
    // the queued message starts the next turn, which shows that the agent works
    bench.shows(&root, WORKING_TEXT).await;
    hold.open();
    bench.shows(&root, "Echo: Queued question").await;
    assert_eq!(bench.world.shown(&root).len(), 2);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_from_outside_the_platform_ends_the_wait() {
    let bench = waiting_bench(1).await;
    let root = bench.say(r#"wait {"minutes":5}"#).await;
    is_waiting(&bench, &root).await;
    let message = switchboard_core::event::IncomingEvent::Message {
        content: vec![switchboard_core::content::ContentBlock::text(
            "From the web",
        )],
    };
    let sessions: &dyn switchboard_core::service::SessionService = &*bench.sessions;
    sessions
        .send(&bench.owner(&root).await, vec![message])
        .await
        .expect("taken");
    assert_eq!(waited(&bench, &root).await["reason"], "own_message");
    bench.shows(&root, "Echo: From the web").await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_is_answered_once_whichever_pods_see_its_end() {
    let bench = waiting_bench(2).await;
    let root = bench.answered("waiting session").await;
    let session_id = bench.owner(&root).await;
    let store = &bench.sb().store;
    let wait = async |minutes: i64, watched: Option<Watched>| {
        let now = bench.clock.now();
        let until = now + time::Duration::minutes(minutes);
        let wait = async |call_id: &str| {
            let started = store.start_call(&session_id, call_id, "wait", now).await;
            assert!(started.expect("stored"));
            store
                .start_wait(&session_id, call_id, until, watched.as_ref())
                .await
                .expect("stored");
        };
        bench
            .sessions
            .emit_call(&session_id, "wait", json!({}), wait)
            .await
    };
    let due = wait(-1, None).await;
    eventually("the due wait is answered", async || {
        !bench.sessions.results(&session_id, &due).is_empty()
    })
    .await;
    settle().await;
    assert_eq!(bench.sessions.results(&session_id, &due).len(), 1);

    let watched = wait(
        1,
        Some(Watched {
            channel_id: CHANNEL.to_owned(),
            root_id: "1793300000000".to_owned(),
        }),
    )
    .await;
    let message = SeenMessage {
        from: "Jane Doe".to_owned(),
        at: bench.clock.now(),
        text: "news".to_owned(),
    };
    tokio::join!(
        bench.pods[0].end_waits_watching(CHANNEL, "1793300000000", &message),
        bench.pods[1].end_waits_watching(CHANNEL, "1793300000000", &message)
    );
    settle().await;
    let results = bench.sessions.results(&session_id, &watched);
    assert_eq!(results.len(), 1);
    assert!(results[0].contains("conversation_message"));
    let call = store.call(&session_id, &watched).await.expect("read");
    assert_eq!(call.expect("there").status, CallStatus::Done);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wait_that_was_answered_another_way_is_not_sent_again() {
    let bench = waiting_bench(1).await;
    let root = bench.say(r#"wait {"minutes":1}"#).await;
    is_waiting(&bench, &root).await;
    let session_id = bench.owner(&root).await;
    // as an interrupt in the web app does
    let interrupt = switchboard_core::event::IncomingEvent::Interrupt {};
    switchboard_core::service::SessionService::send(&*bench.sessions, &session_id, vec![interrupt])
        .await
        .expect("sent");
    settle().await;
    bench.advance(Duration::from_secs(61));
    eventually("nothing is left to send", async || {
        let store = &bench.sb().store;
        let waiting = store
            .end_waits(
                crate::store::tool_calls::Waiting::Session(&session_id),
                "{}",
            )
            .await
            .expect("read");
        waiting.is_empty() && store.unanswered_waits().await.expect("read").is_empty()
    })
    .await;
    bench.stop().await;
}

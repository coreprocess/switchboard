//! Half-done work, ends nobody noticed, and turns that end in other ways.

use serde_json::json;
use switchboard_core::event::StopReason;

use super::support::{
    agent::Turn,
    bench::{Options, bench},
    eventually, settle,
};
use crate::{
    sessions::{WORKING_TEXT, end_notice},
    store::sessions::SessionState,
};

#[tokio::test(flavor = "multi_thread")]
async fn a_call_a_dead_pod_left_half_done_is_answered() {
    let bench = bench(Options::default()).await;
    let root = bench.answered("hello").await;
    let session_id = bench.owner(&root).await;
    let input = json!({ "text": "never posted" });
    let store = &bench.sb().store;
    let started = async |call_id: &str| {
        let now = bench.clock.now();
        let started = store
            .start_call(&session_id, call_id, "send_update", now)
            .await;
        assert!(started.expect("stored"));
    };
    let call = bench
        .sessions
        .emit_call(&session_id, "send_update", input, started)
        .await;
    let requires = StopReason::RequiresAction {
        event_ids: vec![call.clone()],
    };
    bench.sessions.emit(
        &session_id,
        switchboard_core::event::EventBody::StatusIdle {
            stop_reason: requires,
        },
    );
    eventually("the call is answered", async || {
        !bench.sessions.results(&session_id, &call).is_empty()
    })
    .await;
    let results = bench.sessions.results(&session_id, &call);
    assert!(results[0].contains("restarted while carrying out this call"));
    assert!(
        !bench
            .world
            .shown(&root)
            .iter()
            .any(|text| text == "never posted")
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_end_without_an_event_is_noticed() {
    let bench = bench(Options::default()).await;
    let root = bench.answered("to be archived").await;
    let session_id = bench.owner(&root).await;
    bench.sessions.archive_silently(&session_id);
    eventually("the end is noticed", async || {
        let entry = bench
            .sb()
            .store
            .session_entry(&session_id)
            .await
            .expect("read");
        entry.expect("there").state == SessionState::Ended
    })
    .await;
    bench.shows(&root, &end_notice("terminated")).await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_session_is_replaced_by_the_next_message() {
    let bench = bench(Options::default()).await;
    let root = bench.answered("hello").await;
    let session_id = bench.owner(&root).await;
    let sessions: &dyn switchboard_core::service::SessionService = &*bench.sessions;
    sessions.delete_session(&session_id).await.expect("deleted");
    bench.reply(&root, "still there?").await;
    bench.shows(&root, "Echo: still there?").await;
    assert_ne!(bench.owner(&root).await, session_id);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_last_text_of_a_turn_is_its_answer() {
    let bench = bench(Options::default()).await;
    bench.sessions.script(async |turn: Turn| {
        turn.say("Let me check…");
        turn.call("send_update", json!({ "text": "checking" }))
            .await;
        if turn.last_line() == "with an answer" {
            turn.say("All good.");
        }
    });
    let silent = bench.say("text then tool").await;
    bench.shows(&silent, "checking").await;
    eventually("the turn ends", async || {
        bench.world.shown(&silent) == ["checking"]
    })
    .await;
    let answered = bench.say("with an answer").await;
    bench.shows(&answered, "All good.").await;
    assert_eq!(bench.world.shown(&answered), ["checking", "All good."]);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn people_learn_why_a_turn_failed() {
    let bench = bench(Options::default()).await;
    bench
        .sessions
        .script(async |turn: Turn| match turn.last_line().as_str() {
            "fail" => turn.stop(StopReason::RetriesExhausted),
            "refuse" => turn.stop(StopReason::Refusal { explanation: None }),
            "expensive" => {
                turn.say("This is as far as I got.");
                turn.stop(StopReason::BudgetReached);
            }
            other => turn.say(format!("Echo: {other}")),
        });
    let root = bench.say("fail").await;
    bench
        .shows(
            &root,
            "⚠️ The agent’s turn failed after several retries. Send a message to try again.",
        )
        .await;
    bench.reply(&root, "refuse").await;
    bench
        .shows(&root, "⚠️ The agent declined to continue this turn.")
        .await;
    bench.reply(&root, "expensive").await;
    bench.shows(&root, &end_notice("budget_reached")).await;
    bench.shows(&root, "This is as far as I got.").await;
    bench.created(1).await;
    bench.reply(&root, "go on").await;
    bench.shows(&root, "Echo: go on").await;
    bench.created(2).await;
    settle().await;
    assert!(
        !bench
            .world
            .shown(&root)
            .iter()
            .any(|text| text == WORKING_TEXT)
    );
    bench.stop().await;
}

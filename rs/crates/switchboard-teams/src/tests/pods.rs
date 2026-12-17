//! Several pods, and pods that die.

use std::time::Duration;

use serde_json::json;
use switchboard_core::event::EventBody;

use super::support::{
    agent::{Gate, Turn},
    bench::{Bench, Options, Said, bench},
    eventually, settle,
};
use crate::sessions::WORKING_TEXT;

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

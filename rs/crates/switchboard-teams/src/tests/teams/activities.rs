//! What happens to activities when pods die or something else fails: they are handled in the end, once.

use std::sync::{Arc, atomic::Ordering};

use axum::http::StatusCode;
use serde_json::{Value, json};
use switchboard_core::{
    agent::Agent,
    service::{Integration, IntegrationCall},
};
use switchboard_db::Db;

use super::bench::{TeamsBench, id, teams_bench};
use crate::tests::support::{bench::Sandbox, cards::question, eventually};

/// As if the time a pod has an activity for were over.
async fn time_passes(db: &Db) {
    let query = "update teams_activities set until = now() - interval '1 second'";
    sqlx::query(query).execute(db.pool()).await.expect("valid");
}

/// How many activities are still to be handled, and how many bodies are kept.
async fn left(bench: &TeamsBench) -> i64 {
    let query = "select count(*) from teams_activities where body is not null";
    let count = sqlx::query_scalar(query).fetch_one(bench.test.db.pool());
    count.await.expect("read")
}

async fn texts(bench: &TeamsBench, agent: &Agent) -> Vec<String> {
    let received = bench.received(agent).await.into_iter().skip(1);
    received.map(|received| received.text).collect()
}

/// Posts a card in a thread; returns a click on its first button.
async fn card(bench: &TeamsBench, agent: &Agent, root_id: &str) -> Value {
    let thread_id = format!("{}/{root_id}", bench.channel("ops").await.id);
    let posted = bench
        .teams
        .call(IntegrationCall {
            agent,
            tool: "teams_post_card",
            input: &json!({ "thread_id": thread_id, "card": question() }),
            sandbox: &Sandbox::default(),
        })
        .await
        .expect("no internal error");
    assert!(!posted.is_error, "{posted:?}");
    let post = bench.world.own_posts(|post| post.card.is_some()).remove(0);
    let data = post.card.expect("a card")["actions"][0]["data"].clone();
    bench.click(root_id, "restart", data)
}

#[tokio::test(flavor = "multi_thread")]
async fn another_pod_goes_on_when_one_dies() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let other = bench.other_pod();
    let hooks = [&bench.agents.before_send, &bench.agents.after_send];
    for (hook, text) in hooks.into_iter().zip(["First", "Second"]) {
        hook.set(async { panic!("the pod dies") });
        bench.deliver(&bench.message(None, text)).await;
        assert_eq!(left(&bench).await, 1);
        other.handle_left().await.expect("read");
        assert_eq!(left(&bench).await, 1, "it still belongs to the first pod");
        time_passes(&bench.test.db).await;
        other.handle_left().await.expect("read");
        assert_eq!(left(&bench).await, 0);
    }
    assert_eq!(texts(&bench, &otto).await, ["First", "Second"], "each once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_survives_the_pod_that_took_it() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "The shop hangs");
    bench.deliver(&root).await;
    let click = card(&bench, &otto, id(&root)).await;
    // the card is locked when the pod dies
    bench
        .agents
        .before_send
        .set(async { panic!("the pod dies") });
    bench.deliver(&click).await;
    let other = bench.other_pod();
    time_passes(&bench.test.db).await;
    other.handle_left().await.expect("read");
    let received = bench.received(&otto).await;
    assert_eq!(received.len(), 3);
    let action = received[2].card.as_ref().expect("a click");
    assert_eq!(action.data["verb"], "restart");
    // Teams delivers it once more: the clicker sees the answered card
    let again = bench.deliver(&click).await;
    assert!(again.shown().contains("Jane Doe chose"), "{again:?}");
    assert_eq!(bench.received(&otto).await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_pods_with_the_same_activity_deliver_it_once() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let other = Arc::new(bench.other_pod());
    // the first pod is slow: right before it sends the message, another one has done so
    let (db, second) = (bench.test.db.clone(), Arc::clone(&other));
    bench.agents.before_send.set(async move {
        time_passes(&db).await;
        second.handle_left().await.expect("read");
    });
    bench.deliver(&bench.message(None, "Hello")).await;
    assert_eq!(texts(&bench, &otto).await, ["Hello"]);
    assert_eq!(left(&bench).await, 0);

    // at the same moment
    for number in 0..5 {
        let text = format!("Message {number}");
        bench
            .agents
            .before_send
            .set(async { panic!("the pod dies") });
        bench.deliver(&bench.message(None, &text)).await;
        time_passes(&bench.test.db).await;
        let (first, second) = tokio::join!(bench.teams.handle_left(), other.handle_left());
        first.expect("read");
        second.expect("read");
    }
    assert_eq!(texts(&bench, &otto).await.len(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_nobody_can_take_is_reported_in_the_end() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    bench.agents.outages.store(1_000, Ordering::Relaxed);
    let root = bench.message(None, "Hello");
    assert_eq!(bench.deliver(&root).await.status, StatusCode::OK);
    for _ in 1..5 {
        assert!(bench.world.shown(id(&root)).is_empty(), "too early");
        assert_eq!(left(&bench).await, 1);
        time_passes(&bench.test.db).await;
        bench.teams.handle_left().await.expect("read");
    }
    let shown = bench.world.shown(id(&root)).join("\n");
    assert!(
        shown.starts_with("⚠️ Switchboard had a problem with this message"),
        "{shown}"
    );
    assert_eq!(left(&bench).await, 0);
    assert!(texts(&bench, &otto).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_nobody_can_take_opens_the_card_again() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "The shop hangs");
    bench.deliver(&root).await;
    let click = card(&bench, &otto, id(&root)).await;
    bench.agents.outages.store(5, Ordering::Relaxed);
    // whoever clicked gets the answered card at once, without waiting for further attempts
    let answer = bench.deliver(&click).await;
    assert!(answer.shown().contains("Jane Doe chose"), "{answer:?}");
    assert_eq!(bench.agents.outages.load(Ordering::Relaxed), 4, "one try");
    for _ in 1..5 {
        assert_eq!(left(&bench).await, 1);
        time_passes(&bench.test.db).await;
        bench.teams.handle_left().await.expect("read");
    }
    assert_eq!(left(&bench).await, 0);
    let shown = async || bench.world.shown(id(&root));
    assert!(
        shown().await[1].contains("a problem with the click of Jane Doe"),
        "{:?}",
        shown().await
    );
    eventually("the open card", async || {
        !shown().await[0].contains("chose")
    })
    .await;

    let data = click["value"]["action"]["data"].clone();
    let again = bench.click(id(&root), "restart", data);
    let again = bench.deliver(&again).await;
    assert!(again.shown().contains("Jane Doe chose"), "{again:?}");
    assert_eq!(bench.received(&otto).await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_that_cannot_be_kept_is_refused_at_once() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "The shop hangs");
    bench.deliver(&root).await;
    let click = card(&bench, &otto, id(&root)).await;
    let rename = async |statement: &'static str| {
        let renamed = sqlx::query(statement).execute(bench.test.db.pool()).await;
        renamed.expect("renamed");
    };
    rename("alter table teams_activities rename to taken_away").await;
    let answer = bench.deliver(&click).await;
    assert_eq!(answer.status, StatusCode::OK);
    assert!(answer.shown().contains("please try again"), "{answer:?}");
    rename("alter table taken_away rename to teams_activities").await;
    let answer = bench.deliver(&click).await;
    assert!(answer.shown().contains("Jane Doe chose"), "{answer:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_pod_takes_what_others_left() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    bench
        .agents
        .before_send
        .set(async { panic!("the pod dies") });
    bench.deliver(&bench.message(None, "Hello")).await;
    time_passes(&bench.test.db).await;
    let other = bench.other_pod();
    other.start();
    assert_eq!(bench.told(&otto, 2).await.text, "Hello");
    eventually("nothing left", async || left(&bench).await == 0).await;
    other.stop().await;
}

//! People who wait learn when their agent cannot go on, and nothing else by itself.

use std::sync::Arc;

use serde_json::json;
use switchboard_core::agent::BlockKind;

use super::support::{bench::Bench, eventually, settle, world::Outage};
use crate::{platform::PlatformError, store::threads::ThreadKey};

async fn shows(bench: &Bench, thread: &ThreadKey, texts: &[&str]) {
    eventually(&format!("{texts:?} in the thread"), async || {
        bench.world.shown(&thread.root_id) == texts
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn switchboard_itself_writes_nothing_while_an_agent_works() {
    let bench = Bench::running(2).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Hello").await;
    settle().await;
    let interim =
        json!({ "thread_id": thread.to_string(), "text": "One moment", "more_follows": true });
    bench.call(&otto, "teams_reply", interim).await;
    settle().await;
    assert_eq!(bench.world.shown(&thread.root_id), ["One moment"]);
    assert!(bench.is_waiting(&thread).await);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_after_the_agent_rested_concerns_nobody() {
    let bench = Bench::running(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Just so you know").await;
    bench.rest(&otto.id).await;
    let followed = async || bench.store().followed(&otto.id).await.expect("read");
    eventually("nothing to follow", async || followed().await.is_empty()).await;
    assert!(bench.is_waiting(&thread).await, "nobody answered");
    bench
        .block(&otto.id, BlockKind::BudgetReached, "The budget is used up.")
        .await;
    settle().await;
    assert!(bench.world.shown(&thread.root_id).is_empty());
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn people_learn_once_why_an_agent_cannot_go_on() {
    let bench = Bench::running(2).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Hello").await;
    let unasked = json!({ "text": "A thread nobody waits in" });
    bench.call(&otto, "teams_open_thread", unasked).await;
    bench
        .block(&otto.id, BlockKind::BudgetReached, "The budget is used up.")
        .await;
    let notice = "⚠️ Otto cannot go on: The budget is used up. It goes on by itself as soon as the cause is gone.";
    shows(&bench, &thread, &[notice]).await;
    settle().await;
    assert_eq!(bench.world.own_posts(|post| post.text == notice).len(), 1);

    // the next message is told again
    bench.write(Some(&thread.root_id), "Hello?").await;
    bench
        .block(
            &otto.id,
            BlockKind::ModelFailed,
            "The model did not answer.",
        )
        .await;
    let failed =
        "⚠️ Otto cannot go on: The model did not answer. It tries again with the next message.";
    shows(&bench, &thread, &[notice, failed]).await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_block_is_not_told_for_a_message_on_its_way() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Hello").await;
    bench
        .block(&otto.id, BlockKind::BudgetReached, "The budget is used up.")
        .await;
    let notices = || {
        bench
            .world
            .own_posts(|post| post.text.starts_with("⚠️"))
            .len()
    };
    bench.sb().follow_everyone().await;
    eventually("the notice", async || notices() == 1).await;
    // someone looks at the agent right before it gets the next message
    let sb = Arc::clone(bench.sb());
    bench.pods[0].agents.before_send.set(async move {
        sb.follow_everyone().await;
        settle().await;
    });
    bench.write(Some(&thread.root_id), "Hello?").await;
    assert_eq!(notices(), 1);
    // nor does a look count that began before the message came
    let store = bench.store();
    let before = store.followed(&otto.id).await.expect("read").remove(0);
    bench.write(Some(&thread.root_id), "Really?").await;
    let claimed = store.claim_block_notice(&thread, before.notified_at, "BudgetReached");
    assert!(!claimed.await.expect("asked"));
    // it cannot go on with this one either
    bench
        .block(&otto.id, BlockKind::BudgetReached, "The budget is used up.")
        .await;
    bench.sb().follow_everyone().await;
    eventually("another notice", async || notices() == 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_that_could_not_be_posted_comes_later() {
    let bench = Bench::running(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Hello").await;
    bench.world.set_outage(Some(Outage {
        root_id: None,
        beginning: "⚠️",
        error: PlatformError::failed("Teams: HTTP 502"),
    }));
    bench
        .block(&otto.id, BlockKind::Refused, "It declined.")
        .await;
    eventually("a failed notice", async || bench.world.failed_posts() > 0).await;
    bench.world.set_outage(None);
    eventually("the notice", async || {
        bench
            .world
            .shown(&thread.root_id)
            .iter()
            .any(|text| text.contains("It declined."))
    })
    .await;
    bench.stop().await;
}

//! Whether Switchboard can read the channels, and who learns when it cannot.

use std::time::Duration;

use serde_json::json;

use super::support::{ADMIN, bench::Bench, world::Reading};

const WARNING: &str = "⚠️ **Switchboard cannot read this channel**";

async fn problem(bench: &Bench) -> Option<String> {
    let id = bench.channel().await.id;
    let channel = bench.db.channel(&id).await.expect("read");
    channel.expect("a channel").problem
}

#[tokio::test(flavor = "multi_thread")]
async fn a_denial_is_a_problem_and_a_daily_warning() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    bench.world.set_reading(Reading::Denied);
    let channel = bench.channel().await;
    let (first, second) = tokio::join!(
        bench.pods[0].sb.check_access(&channel),
        bench.pods[1].sb.check_access(&channel),
    );
    first.expect("checked");
    second.expect("checked");
    assert_eq!(
        problem(&bench).await.as_deref(),
        Some("Grant the permission to read again.")
    );
    let warnings = || bench.world.own_threads(WARNING);
    assert_eq!(warnings().len(), 1);
    assert_eq!(warnings()[0].mentions[0].id, ADMIN);

    // a refused read counts as a check, too
    bench.clock.advance(Duration::from_secs(24 * 60 * 60));
    bench.call(&otto, "teams_list_threads", json!({})).await;
    assert_eq!(warnings().len(), 2);

    bench.world.set_reading(Reading::Works);
    for pod in &bench.pods {
        let channel = bench.channel().await;
        pod.sb.check_access(&channel).await.expect("checked");
    }
    assert_eq!(problem(&bench).await, None);
    let latest = &warnings()[1].id;
    let shown = bench.world.shown(latest);
    assert_eq!(shown[1..], ["✅ Switchboard can read this channel again."]);
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_nobody_uses_get_no_warning() {
    let bench = Bench::new(1).await;
    bench.world.set_reading(Reading::Denied);
    bench.sb().check_channels().await.expect("checked");
    assert!(problem(&bench).await.is_some());
    assert!(bench.world.own_posts(|_| true).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_outage_changes_nothing() {
    let bench = Bench::new(1).await;
    bench.assigned_lead().await;
    bench.world.set_reading(Reading::Down);
    let channel = bench.channel().await;
    bench.sb().check_access(&channel).await.expect("checked");
    assert_eq!(problem(&bench).await, None);
    assert!(bench.world.own_posts(|_| true).is_empty());
}

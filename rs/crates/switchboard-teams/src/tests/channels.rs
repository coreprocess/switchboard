//! How Switchboard learns of channels, and forgets them.

use serde_json::json;

use super::support::{
    CHANNEL, OTHER_CHANNEL, TEAM, address, bench::Bench, eventually, settle, team, world::listed,
};

const PRIVATE: &str = "19:private-channel@thread.tacv2";

async fn names(bench: &Bench) -> Vec<String> {
    let channels = bench.db.channels().await.expect("read");
    channels
        .into_iter()
        .map(|channel| format!("{} › {}", channel.group_name, channel.name))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_activity_brings_all_channels_of_a_team() {
    let bench = Bench::new(2).await;
    assert_eq!(
        names(&bench).await,
        [
            "Dev Agents › General",
            "Dev Agents › logs",
            "Dev Agents › ops"
        ]
    );
    let channels = bench.db.channels().await.expect("read");
    assert!(channels.iter().all(|channel| channel.problem.is_none()));
    assert_eq!(
        channels[2].url.as_deref(),
        Some(format!("https://chat.example.com/{CHANNEL}").as_str())
    );

    // two pods that learn the same at once
    *bench.world.listed.lock().expect("no poison") = vec![
        listed(TEAM, "General"),
        listed("19:new@thread.tacv2", "new"),
    ];
    let (first, second) = tokio::join!(
        bench.pods[0].sb.look_at_team(TEAM),
        bench.pods[1].sb.look_at_team(TEAM),
    );
    first.expect("looked");
    second.expect("looked");
    let news = names(&bench).await;
    assert_eq!(news.iter().filter(|name| name.ends_with("new")).count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_follow_the_teams_list() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ops = bench.channel().await;
    *bench.world.listed.lock().expect("no poison") =
        vec![listed(TEAM, "General"), listed(OTHER_CHANNEL, "journal")];
    // moments ago it may just not have been in the list yet
    bench.sb().look_at_team(TEAM).await.expect("looked");
    assert_eq!(names(&bench).await.len(), 3);
    bench
        .sql("update channels set created_at = now() - interval '1 day'")
        .await;
    bench.sb().look_at_team(TEAM).await.expect("looked");
    assert_eq!(
        names(&bench).await,
        ["Dev Agents › General", "Dev Agents › journal"]
    );
    let told = bench.told(&otto, 2).await;
    assert!(
        told.header.contains("event=\"channel-removed\"") && told.header.contains(&ops.id),
        "{told:?}"
    );

    // a list that says nothing says nothing
    bench.world.listed.lock().expect("no poison").clear();
    assert!(bench.sb().look_at_team(TEAM).await.is_err());
    assert_eq!(names(&bench).await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_private_channel_is_known_by_its_messages() {
    let bench = Bench::new(1).await;
    let entry = bench
        .sb()
        .channel_of(&address(PRIVATE), Some("board"))
        .await
        .expect("known");
    assert!(!entry.is_listed);
    let channel = bench
        .db
        .channel(&entry.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!(channel.name, "board");
    assert!(
        channel
            .problem
            .expect("a problem")
            .contains("private or shared")
    );
    bench
        .sql("update channels set created_at = now() - interval '1 day'")
        .await;
    bench.sb().look_at_team(TEAM).await.expect("looked");
    let private = address(PRIVATE);
    let renamed = bench.sb().channel_changed(&private, Some("council")).await;
    renamed.expect("changed");
    assert!(
        names(&bench)
            .await
            .contains(&"Dev Agents › council".to_owned())
    );
    bench
        .sb()
        .channel_deleted(&address(PRIVATE))
        .await
        .expect("deleted");
    assert_eq!(names(&bench).await.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_wait_a_week_for_the_app_to_come_back() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    bench.sb().left_team(TEAM).await.expect("left");
    let ops = bench
        .db
        .channel(&bench.channel().await.id)
        .await
        .expect("read")
        .expect("there");
    assert!(
        ops.problem
            .expect("a problem")
            .contains("removed from this team")
    );
    bench.sb().heard_from(&team()).await.expect("heard");
    let ops = bench
        .db
        .channel(&ops.id)
        .await
        .expect("read")
        .expect("there");
    assert_eq!((ops.problem, ops.agent_id), (None, Some(otto.id.clone())));

    bench.sb().left_team(TEAM).await.expect("left");
    bench
        .sql("update teams_teams set gone_since = now() - interval '8 days'")
        .await;
    bench.sb().check_channels().await.expect("checked");
    assert!(names(&bench).await.is_empty());
    assert_eq!(bench.store().team(TEAM).await.expect("read"), None);
    bench.told(&otto, 2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_pod_per_interval_looks_at_the_channels() {
    let bench = Bench::running(2).await;
    eventually("a look", async || bench.world.reads() >= 3).await;
    settle().await;
    settle().await;
    assert_eq!(bench.world.reads(), 3, "each channel once");
    bench.clock.advance(std::time::Duration::from_secs(15 * 60));
    eventually("the next look", async || bench.world.reads() == 6).await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_channel_takes_its_tools_along() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    bench
        .sb()
        .channel_deleted(&address(CHANNEL))
        .await
        .expect("deleted");
    let why = bench.refused(&otto, "teams_list_threads", json!({})).await;
    assert!(why.contains("no channel any more"), "{why}");
}

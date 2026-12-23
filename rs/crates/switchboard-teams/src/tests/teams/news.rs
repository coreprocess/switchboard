//! Teams and channels that come, change and go, as Teams reports them.

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{
    bench::{BOT, TeamsBench, ada, teams_bench, with},
    server::GROUP,
};
use crate::tests::support::{OTHER_CHANNEL, TEAM, TENANT, world::listed};

const NEW: &str = "19:new@thread.tacv2";

async fn names(bench: &TeamsBench) -> Vec<String> {
    let channels = bench.channels().await;
    channels.into_iter().map(|channel| channel.name).collect()
}

async fn delivered(bench: &TeamsBench, news: &Value) {
    assert_eq!(bench.deliver(news).await.status, StatusCode::OK);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_installation_brings_the_teams_channels() {
    let bench = teams_bench().await;
    bench.installed().await;
    let channels = bench.channels().await;
    assert_eq!(names(&bench).await, ["General", "logs", "ops"]);
    assert!(
        channels
            .iter()
            .all(|channel| channel.group_name == "Dev Agents")
    );
    let url = channels[1].url.as_deref().expect("a link");
    assert_eq!(
        url,
        format!(
            "https://teams.microsoft.com/l/channel/{}/logs?groupId={GROUP}&tenantId={TENANT}",
            OTHER_CHANNEL.replace(':', "%3A").replace('@', "%40")
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_follow_their_news() {
    let bench = teams_bench().await;
    bench.installed().await;
    let list = |name: &str| {
        let mut listed_now = bench.world.listed.lock().expect("no poison");
        listed_now.retain(|channel| channel.channel_id != NEW);
        listed_now.push(listed(NEW, name));
    };
    list("new");
    let channel = |name: &str| json!({ "id": NEW, "name": name });
    delivered(&bench, &bench.news("channelCreated", channel("new"))).await;
    assert_eq!(names(&bench).await, ["General", "logs", "new", "ops"]);
    let known = bench.channel("new").await.id;
    list("newer");
    delivered(&bench, &bench.news("channelRenamed", channel("newer"))).await;
    assert_eq!(bench.channel("newer").await.id, known);
    delivered(&bench, &bench.news("channelDeleted", channel("newer"))).await;
    assert_eq!(names(&bench).await, ["General", "logs", "ops"]);
    // Switchboard does nothing about such news
    delivered(&bench, &bench.news("teamArchived", Value::Null)).await;
    delivered(&bench, &bench.news("teamDeleted", Value::Null)).await;
    assert!(names(&bench).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_app_is_a_problem_of_its_channels() {
    let bench = teams_bench().await;
    bench.installed().await;
    let removed = |member: &str| {
        let news = bench.news("teamMemberRemoved", Value::Null);
        with(news, json!({ "membersRemoved": [{ "id": member }] }))
    };
    delivered(&bench, &removed("29:someone")).await;
    assert_eq!(bench.channel("ops").await.problem, None);
    let update = |action: &str| {
        let news = bench.activity(TEAM, None);
        with(
            news,
            json!({ "type": "installationUpdate", "action": action, "from": ada() }),
        )
    };
    for news in [removed(BOT), update("remove"), update("remove-upgrade")] {
        delivered(&bench, &news).await;
        let problem = bench.channel("ops").await.problem.expect("a problem");
        assert!(problem.contains("removed from this team"), "{problem}");
        delivered(&bench, &update("add")).await;
        assert_eq!(bench.channel("ops").await.problem, None);
    }
}

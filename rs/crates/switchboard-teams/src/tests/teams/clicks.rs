//! Card clicks at the endpoint.

use axum::http::StatusCode;
use serde_json::json;
use switchboard_core::service::{Integration, IntegrationCall};

use super::bench::{TeamsBench, ada, id, teams_bench, with};
use crate::tests::support::{USER, bench::Sandbox};

const ELSEWHERE: &str = "19:elsewhere@thread.tacv2";

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_card_takes_the_first_click() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "Restart the service");
    bench.deliver(&root).await;
    let root_id = id(&root);
    let thread_id = format!("{}/{root_id}", bench.channel("ops").await.id);
    let card = json!({
        "type": "AdaptiveCard",
        "version": "1.5",
        "body": [{ "type": "TextBlock", "text": "Restart it?" }],
        "actions": [{ "type": "Action.Execute", "title": "Yes", "verb": "restart" }],
    });
    let posted = bench
        .teams
        .call(IntegrationCall {
            agent: &otto,
            tool: "teams_post_card",
            input: &json!({ "thread_id": thread_id, "card": card }),
            sandbox: &Sandbox::default(),
        })
        .await
        .expect("no internal error");
    assert!(!posted.is_error, "{posted:?}");
    let post = bench.world.own_posts(|post| post.card.is_some()).remove(0);
    let data = post.card.expect("a card")["actions"][0]["data"].clone();

    let mut refresh = bench.click(root_id, "restart", data.clone());
    refresh["value"]["trigger"] = "automatic".into();
    let refreshed = bench.deliver(&refresh).await;
    assert_eq!(refreshed.shown(), "Only a click counts.");
    let mut elsewhere = bench.click(root_id, "restart", data.clone());
    elsewhere["conversation"]["id"] = format!("{ELSEWHERE};messageid={root_id}").into();
    elsewhere["channelData"]["channel"]["id"] = ELSEWHERE.into();
    let refused = bench.deliver(&elsewhere).await;
    assert_eq!(
        refused.body["type"],
        "application/vnd.microsoft.activity.message"
    );

    // who clicked is what Teams says, not what the card says
    let forged = with(
        data.clone(),
        json!({ "by": "Ada Admin", "aadObjectId": "x" }),
    );
    let clicked = bench
        .deliver(&bench.click(root_id, "restart", forged))
        .await;
    assert_eq!(clicked.status, StatusCode::OK);
    assert_eq!(clicked.body["statusCode"], 200);
    assert_eq!(
        clicked.body["type"],
        "application/vnd.microsoft.card.adaptive"
    );
    assert!(clicked.shown().contains("✅ Jane Doe chose"), "{clicked:?}");
    let click = bench.told(&otto, 3).await;
    assert_eq!(click.from.person().expect("a person").id, USER);
    assert_eq!(click.card.expect("an action").data["verb"], "restart");

    let again = with(
        bench.click(root_id, "restart", data),
        json!({ "from": ada() }),
    );
    let again = bench.deliver(&again).await;
    assert!(again.shown().contains("Jane Doe chose"), "{again:?}");
    assert_eq!(bench.received(&otto).await.len(), 3);
}

async fn shown(bench: &TeamsBench, value: serde_json::Value) -> String {
    let click = with(bench.click("1", "x", json!({})), json!({ "value": value }));
    let reply = bench.deliver(&click).await;
    assert_eq!(reply.status, StatusCode::OK);
    reply.shown()
}

#[tokio::test(flavor = "multi_thread")]
async fn clicks_of_another_shape_are_answered_politely() {
    let bench = teams_bench().await;
    bench.installed().await;
    let long = "x".repeat(300);
    for value in [
        json!({ "action": 1 }),
        json!("x"),
        json!({ "action": { "verb": long } }),
    ] {
        assert_eq!(shown(&bench, value).await, "Unknown action.");
    }
    for data in [json!({}), json!({ "switchboard_card": "../x" })] {
        let value = json!({ "action": { "verb": "go", "data": data } });
        assert_eq!(shown(&bench, value).await, "Unknown card (go).");
    }
}

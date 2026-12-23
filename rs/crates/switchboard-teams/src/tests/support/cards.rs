//! A card with two buttons, and clicks on it.

use serde_json::{Value, json};
use switchboard_core::agent::Agent;

use super::{CHANNEL, address, bench::Bench, jane};
use crate::{
    cards::{CardClick, render::ButtonId},
    platform::CardJson,
    store::threads::ThreadKey,
};

pub fn question() -> Value {
    json!({
        "type": "AdaptiveCard",
        "version": "1.5",
        "body": [{ "type": "TextBlock", "text": "Restart the shop?" }],
        "actions": [
            { "type": "Action.Execute", "title": "Yes", "verb": "restart", "data": { "service": "shop" } },
            { "type": "Action.Execute", "title": "No", "verb": "cancel" },
        ],
    })
}

/// Posts the card; returns its ID.
pub async fn posted(bench: &Bench, agent: &Agent, thread: &ThreadKey) -> String {
    let input = json!({ "thread_id": thread.to_string(), "card": question() });
    let done = bench.call(agent, "teams_post_card", input).await;
    let id = done.split_whitespace().nth(2).expect("an ID");
    assert!(id.starts_with("card_"), "{done}");
    id.to_owned()
}

/// Jane's click on this button of the card in the ops channel; another activity every time.
pub fn click_on(card: &CardJson, thread: &ThreadKey, verb: &str) -> CardClick {
    let buttons = card["actions"].as_array().expect("actions");
    let button = buttons.iter().find(|button| button["verb"] == verb);
    let mut data = button.expect("a button")["data"].clone();
    data["comment"] = "go".into();
    let data = data.as_object().expect("an object").clone();
    CardClick {
        button: ButtonId::of_click(&data).expect("a button's ID"),
        verb: verb.to_owned(),
        data,
        by: jane(),
        channel: address(CHANNEL),
        root_id: Some(thread.root_id.clone()),
        activity: format!("click {}", switchboard_core::id::random_token(16)),
    }
}

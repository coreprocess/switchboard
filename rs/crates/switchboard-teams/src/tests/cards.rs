//! Cards of agents and confirmations: the first click wins.

use serde_json::{Value, json};
use switchboard_core::{
    event::{Confirmation, EventBody, IncomingEvent},
    service::SessionService,
};

use super::{
    assert_matches,
    support::{
        CHANNEL, FAST, USER,
        agent::Turn,
        bench::{Bench, Options, bench, click, clicked},
        channel, eventually, settle,
        world::Post,
    },
};
use crate::{
    cards::render::{CONFIRMATION_DATA_KEY, VERB_ALLOW, VERB_DENY},
    platform::{ChannelPlatform, Outbound, PlatformError},
    sessions::end_notice,
    store::cards::{CardState, Lock},
    text::Person,
};

pub fn card(title: &str, buttons: Value) -> Value {
    json!({
        "type": "AdaptiveCard",
        "version": "1.5",
        "body": [{ "type": "TextBlock", "text": title }],
        "actions": buttons,
    })
}

pub async fn script(turn: Turn) {
    let text = turn.text();
    let last = turn.last_line();
    if text.starts_with("[switchboard:card]") {
        let card_id = text
            .split_whitespace()
            .find_map(|word| word.strip_prefix("card="))
            .expect("the header names the card");
        let input =
            json!({ "card_id": card_id, "card": card("✅ Approved, restarting.", json!([])) });
        let updated = turn.call("update_card", input).await;
        turn.say(format!("Updated: {}", updated.is_error));
        return;
    }
    match last.as_str() {
        "show a card" => {
            let buttons = json!([
                { "type": "Action.Execute", "title": "Approve", "verb": "approve", "data": { "step": 1 } },
                { "type": "Action.Execute", "title": "Deny", "verb": "deny" },
            ]);
            let input = json!({ "card": card("Restart the worker?", buttons) });
            let shown = turn.call("show_card", input).await;
            assert!(!shown.is_error, "{}", shown.text);
            turn.say(format!(
                "card {}",
                shown.json()["card_id"].as_str().expect("an ID")
            ));
        }
        "submit card" => {
            let buttons = json!([{ "type": "Action.Submit", "title": "Go" }]);
            let shown = turn
                .call("show_card", json!({ "card": card("Old", buttons) }))
                .await;
            turn.say(format!("{}: {}", shown.is_error, shown.text));
        }
        "delete the temp files" => {
            let input = json!({ "command": "rm -rf /tmp/x" });
            let decision = turn.confirm("bash", input).await;
            turn.say(format!("Decided: {decision:?}"));
        }
        _ => turn.say(format!("Echo: {last}")),
    }
}

async fn carded() -> Bench {
    let bench = bench(Options {
        pods: 2,
        ..Options::default()
    })
    .await;
    bench.sessions.script(script);
    bench
}

/// A thread whose agent shows a card; its root and the card's ID.
pub async fn thread_with_card(bench: &Bench) -> (String, String) {
    let root = bench.say("show a card").await;
    let shown = async || {
        let shown = bench.world.shown(&root);
        shown
            .iter()
            .find_map(|text| text.strip_prefix("card ").map(str::to_owned))
    };
    eventually("the card's ID", async || shown().await.is_some()).await;
    let card_id = shown().await.expect("just seen");
    (root, card_id)
}

/// A thread whose agent asks for a confirmation; its root and the card as it was shown.
async fn thread_with_confirmation(bench: &Bench) -> (String, Post) {
    let root = bench.say("delete the temp files").await;
    eventually("the confirmation", async || {
        let shown = bench.world.shown(&root);
        shown
            .iter()
            .any(|text| text.contains("The agent asks to use a tool"))
    })
    .await;
    (root, bench.card_post("The agent asks to use a tool"))
}

fn confirmation_id(post: &Post) -> String {
    let shown = serde_json::to_value(&post.card).expect("JSON");
    let id = shown["actions"][0]["data"][CONFIRMATION_DATA_KEY].as_str();
    id.expect("an ID").to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_click_locks_the_card_and_reaches_the_agent() {
    let bench = carded().await;
    let (root, card_id) = thread_with_card(&bench).await;
    let post = bench.card_post(&card_id);
    assert_eq!(post.root_id, root);
    let data = json!({ "step": 1, "switchboard_card": card_id, "comment": "[teams] go" });
    let (a, b) = tokio::join!(
        bench.click(0, &post, &card_id, "approve", data),
        bench.click(
            1,
            &post,
            &card_id,
            "deny",
            json!({ "switchboard_card": card_id, "comment": "[teams] no" })
        )
    );
    for answer in [clicked(&a), clicked(&b)] {
        assert_matches(
            &answer,
            r#"chose \\"(Approve|Deny)\\" – waiting for the agent"#,
        );
        assert!(
            !answer.contains("Action.Execute"),
            "no buttons while locked"
        );
    }
    bench.shows(&root, "Updated: false").await;
    let session_id = bench.owner(&root).await;
    let clicks: Vec<String> = bench
        .sessions
        .received(&session_id)
        .into_iter()
        .filter(|text| text.starts_with("[switchboard:card]"))
        .collect();
    assert_eq!(clicks.len(), 1, "exactly one click reaches the session");
    assert_matches(
        &clicks[0],
        &format!(
            r#"^\[switchboard:card\] card={card_id} verb=(approve|deny) by="Jane Doe" aad={USER} at="#
        ),
    );
    assert!(
        clicks[0].contains(r#""comment": "[user-typed teams] "#),
        "{}",
        clicks[0]
    );
    assert!(bench.card_post("Approved, restarting.").id == post.id);
    let card = bench.sb().store.card(&card_id).await.expect("read");
    assert_eq!(card.expect("there").state, CardState::Open, "unlocked");
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clicks_from_elsewhere_do_not_count() {
    let bench = carded().await;
    let (_, card_id) = thread_with_card(&bench).await;
    let post = bench.card_post(&card_id);
    let mut elsewhere = click(&post, &card_id, "approve", json!({}));
    elsewhere.channel.channel_id = "19:elsewhere@thread.tacv2".to_owned();
    let mut other_thread = click(&post, &card_id, "approve", json!({}));
    other_thread.root_id = Some("1".to_owned());
    for click in [elsewhere, other_thread] {
        let answer = bench.sb().click_card(click).await.expect("handled");
        assert!(!clicked(&answer).contains("waiting for the agent"));
    }
    let card = bench.sb().store.card(&card_id).await.expect("read");
    assert_eq!(card.expect("there").state, CardState::Open);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_that_cannot_reach_the_agent_unlocks_the_card() {
    let bench = carded().await;
    let (root, card_id) = thread_with_card(&bench).await;
    let post = bench.card_post(&card_id);
    bench.sessions.refuse(&bench.owner(&root).await);
    let answer = bench.click(1, &post, &card_id, "approve", json!({})).await;
    assert_eq!(
        clicked(&answer),
        "The agent could not be reached; please try again."
    );
    let card = bench.sb().store.card(&card_id).await.expect("read");
    assert_eq!(card.expect("there").state, CardState::Open);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_needs_execute_actions() {
    let bench = carded().await;
    let root = bench.say("submit card").await;
    eventually("the refusal", async || {
        bench.world.shown(&root).iter().any(|text| {
            text.starts_with("true: ")
                && text.contains("Action.Submit is not supported, use Action.Execute")
        })
    })
    .await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cards_close_when_the_session_ends() {
    let bench = carded().await;
    let (root, card_id) = thread_with_card(&bench).await;
    let session_id = bench.owner(&root).await;
    bench.sessions.terminate(&session_id);
    bench.shows(&root, &end_notice("terminated")).await;
    let post = bench.card_post("Closed – the session ended");
    let answer = bench.click(0, &post, &card_id, "approve", json!({})).await;
    assert!(clicked(&answer).contains("Closed – the session ended"));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_deleted_by_people_stays_deleted() {
    let bench = carded().await;
    let (root, card_id) = thread_with_card(&bench).await;
    let post = bench.card_post(&card_id);
    let session_id = bench.owner(&root).await;
    bench.world.delete_thread(&root);
    bench.sessions.terminate(&session_id);
    let store = &bench.sb().store;
    eventually("the card is closed", async || {
        let card = store.card(&card_id).await.expect("read");
        card.expect("there").state == CardState::Closed
    })
    .await;
    eventually("the session is over", async || {
        bench.owner(&root).await.is_empty()
    })
    .await;
    assert!(bench.world.shown(&root).is_empty(), "nothing is posted");
    let platform: &dyn ChannelPlatform = &*bench.world;
    let update = platform
        .update(&channel(), &root, &post.id, &Outbound::text("x"))
        .await;
    assert!(matches!(update, Err(PlatformError::MessageGone)));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn people_confirm_a_tool_that_always_asks() {
    let bench = carded().await;
    let (root, post) = thread_with_confirmation(&bench).await;
    let confirmation_id = confirmation_id(&post);

    // messages wait until people decide, and people learn that
    bench.reply(&root, "Can you hear me?").await;
    bench
        .shows(
            &root,
            "⚠️ The agent is waiting for a confirmation; it reads this message afterwards.",
        )
        .await;

    let mut allow = click(&post, &confirmation_id, VERB_ALLOW, json!({}));
    allow.by = Person {
        name: Some("Ada Admin".to_owned()),
        ..allow.by
    };
    let deny = click(&post, &confirmation_id, VERB_DENY, json!({}));
    let first = bench.pods[0].click_confirmation(allow).await;
    assert!(clicked(&first.expect("handled")).contains("Approved by Ada Admin"));
    let second = bench.pods[1].click_confirmation(deny).await;
    assert!(
        clicked(&second.expect("handled")).contains("Approved by Ada Admin"),
        "decided once"
    );
    let decided = format!("Decided: {:?}", Confirmation::Allow);
    bench.shows(&root, &decided).await;
    bench.shows(&root, "Echo: Can you hear me?").await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmation_given_elsewhere_shows_on_the_card() {
    let bench = carded().await;
    let root = bench.say("delete the temp files").await;
    eventually("the confirmation", async || {
        bench
            .sb()
            .store
            .thread_cards(CHANNEL, &root)
            .await
            .expect("read")
            .len()
            == 1
    })
    .await;
    let session_id = bench.owner(&root).await;
    let call = bench.sessions.inspect(&session_id, |stored| {
        let call = stored
            .events
            .iter()
            .find(|event| event.body.type_name() == "agent.tool_use");
        call.expect("a call").id.clone()
    });
    let confirmation = switchboard_core::event::IncomingEvent::ToolConfirmation {
        tool_use_id: call,
        result: Confirmation::Deny,
        deny_message: None,
    };
    let sessions: &dyn switchboard_core::service::SessionService = &*bench.sessions;
    sessions
        .send(&session_id, vec![confirmation])
        .await
        .expect("taken");
    bench.shows(&root, "Decided: Deny").await;
    eventually("the card shows it", async || {
        bench
            .world
            .shown(&root)
            .iter()
            .any(|text| text.contains("❌ Denied by"))
    })
    .await;
    bench.stop().await;
}

/// Stops the turn, as in the web interface.
async fn interrupt(bench: &Bench, session_id: &str) {
    let sessions: &dyn SessionService = &*bench.sessions;
    sessions
        .send(session_id, vec![IncomingEvent::Interrupt {}])
        .await
        .expect("taken");
}

fn decisions(bench: &Bench, session_id: &str) -> Vec<(Confirmation, Option<String>)> {
    bench.sessions.bodies(session_id, |body| match body {
        EventBody::UserToolConfirmation {
            result,
            deny_message,
            ..
        } => Some((*result, deny_message.clone())),
        _ => None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_confirmation_closes_when_its_turn_is_stopped() {
    let bench = carded().await;
    let (root, post) = thread_with_confirmation(&bench).await;
    let session_id = bench.owner(&root).await;
    interrupt(&bench, &session_id).await;
    eventually("the card is closed", async || {
        let shown = bench.world.shown(&root).join("\n");
        shown.contains("no decision is needed any more") && !shown.contains("Action.Execute")
    })
    .await;
    let late = click(&post, &confirmation_id(&post), VERB_ALLOW, json!({}));
    let late = bench.sb().click_confirmation(late).await.expect("handled");
    assert!(clicked(&late).contains("no decision is needed any more"));
    bench.reply(&root, "hello again").await;
    bench.shows(&root, "Echo: hello again").await;
    settle().await;
    let shown = bench.world.shown(&root).join("\n");
    assert!(!shown.contains("waiting for a confirmation"), "{shown}");
    assert!(decisions(&bench, &session_id).is_empty());
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_nobody_waits_for_closes_the_card() {
    let bench = bench(Options {
        running: false,
        ..Options::default()
    })
    .await;
    bench.sessions.script(script);
    let (root, post) = thread_with_confirmation(&bench).await;
    let session_id = bench.owner(&root).await;
    // the click comes before the relay sees the end of the turn
    bench.sb().stop().await;
    interrupt(&bench, &session_id).await;
    settle().await;
    let late = click(&post, &confirmation_id(&post), VERB_ALLOW, json!({}));
    let late = bench.sb().click_confirmation(late).await.expect("handled");
    assert!(clicked(&late).contains("no decision is needed any more"));
    let open = bench.sb().store.confirmation_open(&session_id).await;
    assert!(!open.expect("read"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_decision_whose_pod_died_still_reaches_the_agent_once() {
    let bench = carded().await;
    let (root, post) = thread_with_confirmation(&bench).await;
    let session_id = bench.owner(&root).await;
    let store = &bench.sb().store;
    let card = store.card(&confirmation_id(&post)).await.expect("read");
    let card = card.expect("there");
    // the pod died right after it had locked the card
    let lock = Lock {
        by: "Jane Doe".to_owned(),
        aad: USER.to_owned(),
        choice: "deny".to_owned(),
        verb: VERB_DENY.to_owned(),
        data: "{}".to_owned(),
        at: bench.clock.now(),
    };
    let locked = store.lock_card(&card, &lock).await.expect("stored");
    assert!(locked.is_some());
    let again = click(&post, &card.card_id, VERB_ALLOW, json!({}));
    let again = bench.sb().click_confirmation(again).await.expect("handled");
    assert!(
        clicked(&again).contains("Denied by Jane Doe"),
        "the first click counts"
    );
    bench.shows(&root, "Decided: Deny").await;
    let before = bench.clock.now() + FAST.lease;
    eventually("the delivery is noted", async || {
        let left = store.undelivered_decisions(before).await.expect("read");
        left.is_empty()
    })
    .await;
    settle().await;
    let denied = "Denied by \"Jane Doe\" in Teams.".to_owned();
    assert_eq!(
        decisions(&bench, &session_id),
        [(Confirmation::Deny, Some(denied))]
    );
    bench.stop().await;
}

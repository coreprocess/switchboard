//! Cards: the first click counts, once, and only from the card's own thread.

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use serde_json::{Value, json};
use switchboard_core::space::Person;

use super::support::{
    ADMIN, OTHER_CHANNEL, address,
    bench::Bench,
    cards::{click_on, posted, question},
    eventually, jane,
    world::Outage,
};

use crate::{
    cards::{CardClick, ClickAnswer, render::ButtonId},
    platform::PlatformError,
    store::{cards::CardState, threads::ThreadKey},
};

const CHOSE_YES: &str = "Jane Doe chose \\\"Yes\\\"";

/// A click on a button of the card as it is now.
async fn click(bench: &Bench, card_id: &str, thread: &ThreadKey, verb: &str) -> CardClick {
    let card = bench.store().card(card_id).await.expect("read");
    click_on(&card.expect("a card").content, thread, verb)
}

fn shown(answer: &ClickAnswer) -> String {
    match answer {
        ClickAnswer::Card(card) => Value::Object(card.clone()).to_string(),
        ClickAnswer::Message(text) => text.clone(),
    }
}

/// Waits until people see the thread's first card so.
async fn shows(bench: &Bench, thread: &ThreadKey, so: impl Fn(&str) -> bool) {
    eventually("the card", async || {
        so(&bench.world.shown(&thread.root_id)[0])
    })
    .await;
}

fn outage() -> Outage {
    Outage {
        root_id: None,
        beginning: "",
        error: PlatformError::failed("Teams: HTTP 502"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_click_counts_on_whichever_pod() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let before = bench.received(&otto.id).await.len();
    let ada = Person {
        id: ADMIN.to_owned(),
        name: "Ada".to_owned(),
    };
    let second = CardClick {
        by: ada,
        ..click(&bench, &card_id, &thread, "cancel").await
    };
    let first = click(&bench, &card_id, &thread, "restart").await;
    let (first, second) = tokio::join!(
        bench.pods[0].sb.click_card(&first),
        bench.pods[1].sb.click_card(&second),
    );
    let (first, second) = (first.expect("handled"), second.expect("handled"));
    let received = bench.received(&otto.id).await;
    assert_eq!(received.len(), before + 1);
    let got = received.last().expect("a message");
    let action = got.card.as_ref().expect("a card action");
    assert_eq!(action.card_id, card_id);
    let by_jane = action.data["verb"] == "restart";
    assert_eq!(
        action.data,
        if by_jane {
            json!({ "service": "shop", "comment": "go", "verb": "restart" })
        } else {
            json!({ "comment": "go", "verb": "cancel" })
        }
    );
    // the engine tells from it what the agent wrote and what the person entered
    let pods = bench.pods.iter();
    let clicked = pods.flat_map(|pod| pod.agents.clicked.lock().expect("no poison").clone());
    let clicked: Vec<Value> = clicked.collect();
    assert_eq!(clicked.len(), 1);
    assert_eq!(clicked[0]["actions"][0]["data"]["service"], "shop");
    let status = if by_jane {
        "✅ Jane Doe chose \\\"Yes\\\""
    } else {
        "✅ Ada chose \\\"No\\\""
    };
    for answer in [&first, &second] {
        assert!(shown(answer).contains(status), "{answer:?}");
        assert_eq!(shown(answer).matches("\"isEnabled\":false").count(), 2);
    }
    assert_eq!(
        got.from.person().expect("a person").id == jane().id,
        by_jane
    );
    assert!(
        got.header.contains(&format!("card=\"{card_id}\"")),
        "{}",
        got.header
    );
    // everyone sees it, and the person waits for the agent
    shows(&bench, &thread, |card| card.contains(status)).await;
    assert!(bench.is_waiting(&thread).await);

    // the agent opens it again
    let update = json!({ "card_id": card_id, "card": question() });
    bench.call(&otto, "teams_update_card", update).await;
    let is_open = |card: &str| !card.contains("chose") && !card.contains("isEnabled");
    shows(&bench, &thread, is_open).await;
    assert!(!bench.is_waiting(&thread).await);
    let again = bench
        .sb()
        .click_card(&click(&bench, &card_id, &thread, "cancel").await)
        .await;
    assert!(shown(&again.expect("handled")).contains("chose \\\"No\\\""));
    assert_eq!(bench.received(&otto.id).await.len(), before + 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn clicks_from_elsewhere_do_not_count() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let before = bench.received(&otto.id).await.len();
    let good = click(&bench, &card_id, &thread, "restart").await;
    let foreign = [
        CardClick {
            root_id: Some("1".to_owned()),
            ..good.clone()
        },
        CardClick {
            root_id: None,
            ..good.clone()
        },
        CardClick {
            channel: address(OTHER_CHANNEL),
            ..good.clone()
        },
        CardClick {
            button: ButtonId {
                card_id: "card_unknown0".to_owned(),
                ..good.button.clone()
            },
            ..good.clone()
        },
    ];
    for click in foreign {
        let answer = bench.sb().click_card(&click).await.expect("handled");
        assert!(matches!(answer, ClickAnswer::Message(_)), "{answer:?}");
    }
    assert_eq!(bench.received(&otto.id).await.len(), before);
    let answer = bench.sb().click_card(&good).await.expect("handled");
    assert!(matches!(answer, ClickAnswer::Card(_)), "still open");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_goes_to_whoever_works_on_the_thread() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "The shop hangs").await;
    let cards = [
        posted(&bench, &ada, &thread).await,
        posted(&bench, &ada, &thread).await,
        posted(&bench, &ada, &thread).await,
    ];
    let release = json!({ "thread_id": thread.to_string() });
    bench.call(&ada, "teams_release", release.clone()).await;
    let click_it = async |card_id: &str| {
        let answer = bench
            .sb()
            .click_card(&click(&bench, card_id, &thread, "restart").await)
            .await;
        shown(&answer.expect("handled"))
    };
    // nobody is registered: the one whose card it is
    click_it(&cards[0]).await;
    assert_eq!(bench.received(&ada.id).await.len(), 1);
    // someone else is registered
    bench.call(&otto, "teams_register", release).await;
    let before = bench.received(&otto.id).await.len();
    click_it(&cards[1]).await;
    assert_eq!(bench.received(&ada.id).await.len(), 1);
    assert_eq!(bench.received(&otto.id).await.len(), before + 1);
    // nobody has the channel any more: the card stays open
    bench.assign(None).await;
    assert!(click_it(&cards[2]).await.contains("No agent is assigned"));
    let eve = bench.lead("Eve").await;
    bench.assign(Some(&eve)).await;
    click_it(&cards[2]).await;
    bench.told(&eve, 2).await;
    assert_eq!(bench.received(&ada.id).await.len(), 1, "not of this crew");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_goes_on_where_it_ended() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let before = bench.received(&otto.id).await.len();
    bench.pods[0].agents.outages.store(1, Ordering::Relaxed);
    let first = click(&bench, &card_id, &thread, "restart").await;
    let failed = bench.sb().click_card(&first).await;
    assert!(failed.is_err_and(|error| error.is_passing()));
    // it is still to be delivered, so no other click counts
    let other = click(&bench, &card_id, &thread, "cancel").await;
    let other = bench.sb().click_card(&other).await.expect("handled");
    assert!(shown(&other).contains(CHOSE_YES), "{other:?}");

    for _ in 0..2 {
        let again = bench.pods[1].sb.click_card(&first).await;
        assert!(shown(&again.expect("handled")).contains(CHOSE_YES));
    }
    let received = bench.received(&otto.id).await;
    assert_eq!(received.len(), before + 1, "once");
    let action = received[before].card.as_ref().expect("a click");
    assert_eq!(action.data["verb"], "restart");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_does_not_change_while_a_click_is_on_its_way() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let click = click(&bench, &card_id, &thread, "restart").await;
    let (minute, now) = (Duration::from_secs(60), bench.clock.now());
    let kept = bench
        .store()
        .keep_activity(&click.activity, "{}", minute, now)
        .await;
    assert!(kept.expect("kept"));
    bench.pods[0].agents.outages.store(1, Ordering::Relaxed);
    assert!(bench.sb().click_card(&click).await.is_err());
    let update = json!({ "card_id": card_id, "card": question() });
    let why = bench
        .refused(&otto, "teams_update_card", update.clone())
        .await;
    assert!(why.contains("the click is on its way to you"), "{why}");

    bench.sb().click_card(&click).await.expect("handled");
    bench.call(&otto, "teams_update_card", update).await;
    shows(&bench, &thread, |card| !card.contains("chose")).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_on_what_the_card_was_before_does_not_count() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let before = bench.received(&otto.id).await.len();
    let old = click(&bench, &card_id, &thread, "restart").await;
    let mut changed = question();
    changed["body"][0]["text"] = "Delete the shop?".into();
    let update = json!({ "card_id": card_id, "card": changed });
    bench.call(&otto, "teams_update_card", update).await;

    let answer = bench.sb().click_card(&old).await.expect("handled");
    let answer = shown(&answer);
    assert!(
        answer.contains("Delete the shop?") && !answer.contains("isEnabled"),
        "the card as it is: {answer}"
    );
    assert_eq!(bench.received(&otto.id).await.len(), before);
    let new = click(&bench, &card_id, &thread, "restart").await;
    let answer = bench.sb().click_card(&new).await.expect("handled");
    assert!(shown(&answer).contains(CHOSE_YES));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_fails_keeps_the_click_that_came_meanwhile() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let before = bench.received(&otto.id).await.len();
    // the new card shows, but Switchboard is told that it does not
    let (sb, id, root) = (Arc::clone(bench.sb()), card_id.clone(), thread.clone());
    bench.world.meanwhile.set(async move {
        let card = sb.store.card(&id).await.expect("read").expect("a card");
        let click = click_on(&card.content, &root, "restart");
        let answer = sb.click_card(&click).await.expect("handled");
        assert!(shown(&answer).contains(CHOSE_YES), "{answer:?}");
    });
    bench.world.set_outage(Some(outage()));
    let update = json!({ "card_id": card_id, "card": question() });
    bench.refused(&otto, "teams_update_card", update).await;
    bench.world.set_outage(None);
    assert_eq!(bench.received(&otto.id).await.len(), before + 1);
    let card = bench.store().card(&card_id).await.expect("read");
    let state = card.expect("a card").state;
    assert_eq!(state, CardState::Locked, "no second click counts");
}

#[tokio::test(flavor = "multi_thread")]
async fn everyone_sees_a_click_that_came_at_once() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    // the card shows, but Switchboard does not know yet where
    let (sb, world, root) = (
        Arc::clone(bench.sb()),
        Arc::clone(&bench.world),
        thread.clone(),
    );
    bench.world.meanwhile.set(async move {
        let post = world.own_posts(|post| post.card.is_some()).remove(0);
        let click = click_on(&post.card.expect("a card"), &root, "restart");
        let answer = sb.click_card(&click).await.expect("handled");
        assert!(shown(&answer).contains(CHOSE_YES), "{answer:?}");
    });
    posted(&bench, &otto, &thread).await;
    shows(&bench, &thread, |card| card.contains(CHOSE_YES)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_answer_does_not_settle_a_click() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let click = click(&bench, &card_id, &thread, "restart").await;
    let sb = Arc::clone(bench.sb());
    bench.world.meanwhile.set(async move {
        sb.click_card(&click).await.expect("handled");
    });
    let reply = json!({ "thread_id": thread.to_string(), "text": "I look into it" });
    bench.call(&otto, "teams_reply", reply).await;
    assert!(
        bench.is_waiting(&thread).await,
        "for an answer to the click"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_card_the_platform_rejects_takes_no_thread() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    bench.world.set_outage(Some(Outage {
        error: PlatformError::Rejected("Teams: HTTP 400: bad card".to_owned()),
        ..outage()
    }));
    let input = json!({ "thread_id": thread.to_string(), "card": question() });
    let why = bench.refused(&otto, "teams_post_card", input).await;
    assert!(
        why.contains("bad card") && !why.contains("registered"),
        "{why}"
    );
    assert_eq!(bench.registered(&thread).await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn cards_that_cannot_be_shown_are_refused() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let input = json!({ "thread_id": thread.to_string(), "card": { "type": "Card" } });
    let why = bench.refused(&otto, "teams_post_card", input).await;
    assert!(why.contains("AdaptiveCard"), "{why}");
    let card_id = posted(&bench, &otto, &thread).await;
    let message = bench.world.own_posts(|post| post.card.is_some());
    assert!(bench.world.delete(&message[0].id));
    let update = json!({ "card_id": card_id, "card": question() });
    let why = bench
        .refused(&otto, "teams_update_card", update.clone())
        .await;
    assert!(why.contains("the card is gone"), "{why}");
    let why = bench.refused(&otto, "teams_update_card", update).await;
    assert!(why.contains("there is no card"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_that_nobody_sees_does_not_count() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let card_id = posted(&bench, &otto, &thread).await;
    let first = bench
        .sb()
        .click_card(&click(&bench, &card_id, &thread, "restart").await)
        .await;
    assert!(shown(&first.expect("handled")).contains("chose"));
    let before = bench.received(&otto.id).await.len();
    bench.world.set_outage(Some(outage()));
    let update = json!({ "card_id": card_id, "card": question() });
    bench.refused(&otto, "teams_update_card", update).await;
    bench.world.set_outage(None);
    // people still see the answered card
    let again = bench
        .sb()
        .click_card(&click(&bench, &card_id, &thread, "cancel").await)
        .await;
    assert!(shown(&again.expect("handled")).contains("chose \\\"Yes\\\""));
    assert_eq!(bench.received(&otto.id).await.len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_card_that_can_be_shown_takes_a_thread() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "The shop hangs").await;
    let release = json!({ "thread_id": thread.to_string() });
    let input = json!({ "thread_id": thread.to_string(), "card": { "type": "Card" } });
    bench.refused(&ada, "teams_post_card", input).await;
    assert_eq!(bench.registered(&thread).await, None);

    bench.world.set_outage(Some(outage()));
    let input = json!({ "thread_id": thread.to_string(), "card": question() });
    let why = bench.refused(&ada, "teams_post_card", input).await;
    assert!(
        why.contains("You are registered for this thread now"),
        "{why}"
    );
    assert_eq!(bench.registered(&thread).await, Some(ada.id.clone()));
    bench.call(&ada, "teams_release", release).await;
}

//! The tools with which agents describe, list, read and reach the conversations of their channel.

use std::time::Duration;

use serde_json::{Value, json};

use super::{
    assert_matches,
    continuations::end_session_of,
    support::{
        CHANNEL, OTHER_CHANNEL,
        agent::Caller,
        bench::{Bench, Options, Said, at, bench},
        eventually, jane,
        world::Reading,
    },
};
use crate::moment::iso;

async fn calling() -> (Bench, Caller) {
    let bench = bench(Options::default()).await;
    let caller = Caller::default();
    caller.install(&bench.sessions);
    (bench, caller)
}

fn ids(listed: &Value) -> Vec<String> {
    let conversations = listed["conversations"].as_array().expect("a list");
    conversations
        .iter()
        .map(|entry| entry["conversation_id"].as_str().expect("an ID").to_owned())
        .collect()
}

fn describe() -> Value {
    json!({
        "title": "Payment import failing",
        "summary": "Imports fail since 10:00.",
        "tags": ["INC-1", "import"],
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_are_listed_with_their_descriptions() {
    let (bench, caller) = calling().await;
    let mut legacy = bench.person_post(None, "Legacy incident notes", &jane());
    legacy.at = at("2026-10-01T08:00:00Z");
    bench.world.person_posted(legacy.clone());
    let since = iso(bench.clock.now() - Duration::from_secs(1));
    let (described, answer) = caller
        .call(&bench, "describe_conversation", describe())
        .await;
    assert_eq!(answer.json()["tags"], json!(["INC-1", "import"]));
    let plain = bench.answered("plain thread").await;
    let (lister, answer) = caller.call(&bench, "list_conversations", json!({})).await;
    let listed = answer.json();
    assert_eq!(
        ids(&listed),
        [&lister, &plain, &described, &legacy.id].map(String::as_str),
        "latest activity first"
    );
    let entries = listed["conversations"].as_array().expect("a list");
    assert_eq!(entries[0]["own"], true);
    assert_eq!(entries[1]["title"], "plain thread");
    assert_eq!(entries[2]["title"], "Payment import failing");
    assert_eq!(entries[2]["summary"], "Imports fail since 10:00.");
    assert_eq!(entries[2]["has_active_session"], true);
    assert!(
        entries[2]["opening_post"]
            .as_str()
            .is_some_and(|text| text.starts_with("call describe_conversation"))
    );
    assert_eq!(entries[3]["title"], "Legacy incident notes");
    assert_eq!(entries[3]["has_active_session"], false);
    assert!(
        entries[3]["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("https://"))
    );

    let (_, tagged) = caller
        .call(&bench, "list_conversations", json!({ "tags": ["inc-1"] }))
        .await;
    assert_eq!(ids(&tagged.json()), [described.as_str()]);
    for filter in [
        json!({ "active_only": true }),
        json!({ "activity_since": since }),
    ] {
        let (_, answer) = caller.call(&bench, "list_conversations", filter).await;
        let listed = ids(&answer.json());
        assert!(listed.contains(&described) && listed.contains(&plain));
        assert!(!listed.contains(&legacy.id));
    }
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_and_threads_are_read_in_pages() {
    let (bench, caller) = calling().await;
    let root = bench.person_post(None, "Many replies", &jane());
    bench.world.person_posted(root.clone());
    for index in 1..=40 {
        bench.advance(Duration::from_millis(5));
        let reply = bench.person_post(Some(&root.id), &format!("reply {index}"), &jane());
        bench.world.person_posted(reply);
    }
    for index in 0..25 {
        bench.advance(Duration::from_millis(5));
        bench
            .world
            .person_posted(bench.person_post(None, &format!("thread {index}"), &jane()));
    }
    let read = async |cursor: Option<&str>| {
        let mut input = json!({ "conversation_id": root.id });
        if let Some(cursor) = cursor {
            input["cursor"] = cursor.into();
        }
        caller.call(&bench, "read_conversation", input).await.1
    };
    let first = read(None).await.json();
    let entries = first["entries"].as_array().expect("a list");
    assert_eq!(entries.len(), 30);
    assert_eq!(entries[0]["text"], "reply 40");
    let second = read(first["cursor"].as_str()).await.json();
    let entries = second["entries"].as_array().expect("a list");
    assert_eq!(entries.len(), 11);
    assert_eq!(entries[10]["text"], "Many replies");
    assert_eq!(second.get("cursor"), None);
    let wrong = read(Some("nonsense!")).await;
    assert!(wrong.is_error);

    let (_, page) = caller.call(&bench, "list_conversations", json!({})).await;
    let page = page.json();
    let (_, rest) = caller
        .call(
            &bench,
            "list_conversations",
            json!({ "cursor": page["cursor"] }),
        )
        .await;
    let mut all = ids(&page);
    all.extend(ids(&rest.json()));
    assert!(
        all.contains(&root.id),
        "the oldest thread is on the second page"
    );
    let (_, wrong) = caller
        .call(&bench, "list_conversations", json!({ "cursor": "x" }))
        .await;
    assert!(wrong.is_error && wrong.text.contains("cursor"));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_is_read_as_people_see_it_with_what_switchboard_knows() {
    let (bench, caller) = calling().await;
    let root = bench.answered("Is the import broken?").await;
    let session_id = bench.owner(&root).await;
    let (_, answer) = caller
        .call(
            &bench,
            "read_conversation",
            json!({ "conversation_id": root }),
        )
        .await;
    let read = answer.json();
    let entries = read["entries"].as_array().expect("a list");
    let kinds: Vec<&str> = entries
        .iter()
        .map(|entry| entry["kind"].as_str().expect("a kind"))
        .collect();
    assert_eq!(kinds.len(), 3, "{kinds:?}");
    let answer = entries
        .iter()
        .find(|entry| entry["kind"] == "answer")
        .expect("an answer");
    assert_eq!(answer["from"], "agent");
    assert_eq!(answer["session"], session_id.as_str());
    assert_eq!(answer["text"], "Echo: Is the import broken?");
    let message = entries.last().expect("entries");
    assert_eq!(message["kind"], "message");
    assert_eq!(message["from"], "Jane Doe");
    assert_eq!(message["text"], "Is the import broken?");
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cards_are_read_with_their_state_and_last_click() {
    let (bench, caller) = calling().await;
    let shown = json!({ "card": super::cards::card("Roll back?", json!([
        { "type": "Action.Execute", "title": "Yes", "verb": "rollback", "data": { "to": 41 } },
    ])) });
    let (root, answer) = caller.call(&bench, "show_card", shown).await;
    let card_id = answer.json()["card_id"].as_str().expect("an ID").to_owned();
    let post = bench.card_post(&card_id);
    bench
        .click(0, &post, &card_id, "rollback", json!({ "to": 41 }))
        .await;
    let (_, answer) = caller
        .call(
            &bench,
            "read_conversation",
            json!({ "conversation_id": root }),
        )
        .await;
    let read = answer.json();
    let entries = read["entries"].as_array().expect("a list");
    let card = entries
        .iter()
        .find(|entry| entry["kind"] == "card")
        .expect("a card");
    assert!(
        card["text"]
            .as_str()
            .is_some_and(|text| text.starts_with("Roll back?"))
    );
    assert_eq!(card["card"]["card_id"], card_id.as_str());
    assert_eq!(card["card"]["state"], "locked");
    assert_eq!(card["card"]["last_click"]["verb"], "rollback");
    assert_eq!(card["card"]["last_click"]["by"], "Jane Doe");
    assert_matches(&card["card"]["last_click"]["data"].to_string(), r"to.*41");
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_for_another_thread_reaches_its_session() {
    let (bench, caller) = calling().await;
    let target = bench.answered("Is the import broken?").await;
    let before = bench.conversation(&target).await.expect("known");
    let text = "Deployment 42 was rolled back.";
    let input = json!({ "conversation_id": target, "message": text });
    let (sender, answer) = caller.call(&bench, "send_to_conversation", input).await;
    let sent = answer.json();
    assert_eq!(sent["conversation_id"], target.as_str());
    assert_eq!(sent["delivered"], true);
    assert!(
        sent["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("https://"))
    );
    bench.shows(&target, &format!("Echo: {text}")).await;
    let notes = bench
        .world
        .own_posts(|post| post.root_id == target && post.text.starts_with("🔁 **From "));
    assert_eq!(notes.len(), 1);
    assert!(notes[0].text.ends_with(&format!(":**\n\n{text}")));
    let received = bench.sessions.received(&bench.owner(&target).await);
    assert_matches(
        received.last().expect("a message"),
        &format!(
            r"^\[switchboard:session-message\] from_session=sesn_\w+ from_kind=conversation from_conversation={sender} at=\S+\nDeployment 42 was rolled back\.$"
        ),
    );
    let after = bench.conversation(&target).await.expect("known");
    assert!(after.last_activity > before.last_activity);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_for_a_thread_without_a_session_starts_one() {
    let (bench, caller) = calling().await;
    let target = bench.answered("plain thread").await;
    let previous = end_session_of(&bench, &target).await;
    let input = json!({ "conversation_id": target, "message": "Please check again." });
    caller.call(&bench, "send_to_conversation", input).await;
    bench.created(3).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        &format!(r"^\[switchboard:continuation\] previous_session={previous} reason=terminated"),
    );
    assert_matches(&first, r#"person "Jane Doe" .*wrote:\n {4}plain thread"#);
    assert_matches(
        &first,
        r"\n\[switchboard:session-message\] from_session=\S+ from_kind=conversation from_conversation=\d+ at=\S+\nPlease check again\.$",
    );
    assert_eq!(first.matches("Please check again.").count(), 1);

    let mut legacy = bench.person_post(None, "Legacy incident notes", &jane());
    legacy.at = at("2026-10-01T08:00:00Z");
    bench.world.person_posted(legacy.clone());
    let input = json!({ "conversation_id": legacy.id, "message": "Is this still relevant?" });
    caller.call(&bench, "send_to_conversation", input).await;
    bench.created(5).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        r"^\[switchboard:continuation\] previous_session=none reason=first_session",
    );
    assert_matches(
        &first,
        r#"2026-10-01T08:00:00.000Z · person "Jane Doe" .*\n {4}Legacy incident notes"#,
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_other_threads_of_the_channel_can_be_reached() {
    let (bench, caller) = calling().await;
    let mut elsewhere = bench.person_post(None, "In another channel", &jane());
    elsewhere.channel_id = OTHER_CHANNEL.to_owned();
    bench.world.person_posted(elsewhere.clone());
    let root = bench.answered("my own thread").await;
    for (target, expected) in [
        (root.as_str(), "own conversation"),
        (&elsewhere.id, "is not a conversation of your channel"),
        ("1234", "is not a conversation of your channel"),
    ] {
        let input = json!({ "conversation_id": target, "message": "hello" });
        let answer = caller
            .call_in(&bench, &root, "send_to_conversation", input)
            .await;
        assert!(
            answer.is_error && answer.text.contains(expected),
            "{}",
            answer.text
        );
    }
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_for_a_session_that_waits_for_people_is_kept() {
    let bench = bench(Options::default()).await;
    let caller = Caller::default();
    let scripted = caller.clone();
    bench.sessions.script(move |turn| {
        let caller = scripted.clone();
        async move {
            if turn.last_line() == "ask for a confirmation" {
                let decision = turn.confirm("bash", json!({ "command": "ls" })).await;
                return turn.say(format!("Decided: {decision:?}"));
            }
            caller.run(turn).await;
        }
    });
    let root = bench.say("ask for a confirmation").await;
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
    let input = json!({ "conversation_id": root, "message": "news from another thread" });
    let (_, answer) = caller.call(&bench, "send_to_conversation", input).await;
    assert_eq!(answer.json()["delivered"], true);
    bench
        .sb()
        .click_confirmation({
            let post = bench.card_post("The agent asks to use a tool");
            let card = bench
                .sb()
                .store
                .thread_cards(CHANNEL, &root)
                .await
                .expect("read");
            super::support::bench::click(&post, &card[0].card_id, "switchboard.allow", json!({}))
        })
        .await
        .expect("handled");
    bench.shows(&root, "Echo: news from another thread").await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_learn_when_the_channel_cannot_be_read() {
    let (bench, caller) = calling().await;
    bench.world.set_reading(Reading::Down);
    let (_, answer) = caller.call(&bench, "list_conversations", json!({})).await;
    assert!(answer.is_error);
    assert!(
        answer.text.contains("list_conversations failed"),
        "{}",
        answer.text
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn progress_is_posted_at_once_and_wrong_input_is_refused() {
    let (bench, caller) = calling().await;
    let (root, answer) = caller
        .call(
            &bench,
            "send_update",
            json!({ "text": "Step 1 of 2 done." }),
        )
        .await;
    assert!(!answer.is_error);
    assert_eq!(bench.world.shown(&root), ["Step 1 of 2 done.", "Called."]);
    let (_, answer) = caller
        .call(&bench, "send_update", json!({ "txt": "x" }))
        .await;
    assert!(
        answer.is_error && answer.text.contains("invalid input"),
        "{}",
        answer.text
    );
    let (_, answer) = caller
        .call(&bench, "convert_to_conversation", json!({ "message": "x" }))
        .await;
    assert!(answer.is_error && answer.text.contains("already owns a conversation"));
    let said = bench.say_to(0, Said::new("call made_up_tool {}")).await;
    bench.shows(&said, "Called.").await;
    bench.stop().await;
}

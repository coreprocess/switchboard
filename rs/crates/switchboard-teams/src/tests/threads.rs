//! Listing, reading and describing threads.

use std::time::Duration;

use serde_json::{Value, json};
use switchboard_core::agent::Agent;

use super::support::{
    CHANNEL, OTHER_CHANNEL, USER,
    bench::Bench,
    jane, png,
    world::{Post, Reading},
};
use crate::platform::{Fetched, ImageRef};

async fn list(bench: &Bench, agent: &Agent, filter: Value) -> Value {
    let text = bench.call(agent, "teams_list_threads", filter).await;
    serde_json::from_str(&text).expect("JSON")
}

fn titles(list: &Value) -> Vec<&str> {
    let threads = list["threads"].as_array().expect("a list");
    threads
        .iter()
        .map(|thread| thread["title"].as_str().expect("a title"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_from_before_are_listed_page_by_page() {
    let bench = Bench::new(1).await;
    for number in 0..45 {
        bench.show(CHANNEL, None, &format!("Topic {number}"));
        bench.clock.advance(Duration::from_secs(1));
    }
    let otto = bench.assigned_lead().await;
    let first = list(&bench, &otto, json!({})).await;
    assert_eq!((&first["total"], &first["pages"]), (&json!(45), &json!(3)));
    assert_eq!(titles(&first)[0], "Topic 44");
    assert_eq!(first["threads"][0]["waiting_since"], Value::Null);
    let last = list(&bench, &otto, json!({ "page": 3 })).await;
    assert_eq!(
        titles(&last),
        ["Topic 4", "Topic 3", "Topic 2", "Topic 1", "Topic 0"]
    );

    // later only news are read
    let reads = bench.world.reads();
    all_is_read(&bench).await;
    let old = bench.world.threads(CHANNEL)[44][0].id.clone();
    bench.show(CHANNEL, Some(&old), "News");
    let news = list(&bench, &otto, json!({})).await;
    assert_eq!(titles(&news)[0], "Topic 0");
    assert_eq!(bench.world.reads(), reads + 1);
}

/// So many threads, one a second.
fn show_topics(bench: &Bench, count: usize) {
    for number in 0..count {
        bench.show(CHANNEL, None, &format!("Topic {number}"));
        bench.clock.advance(Duration::from_secs(1));
    }
}

/// The bench's threads are from the future; now they are from before the last look at the channel.
async fn all_is_read(bench: &Bench) {
    bench
        .sql("update teams_channels set indexed_at = now() + interval '1 hour'")
        .await;
}

fn is_partial(list: &Value) -> bool {
    list["notes"].as_array().is_some_and(|notes| {
        notes[0]
            .as_str()
            .is_some_and(|note| note.starts_with("Older threads"))
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn every_thread_is_listed_in_the_end() {
    let bench = Bench::new(1).await;
    show_topics(&bench, 450);
    // a whole page of deleted threads says nothing about its time
    for thread in &bench.world.threads(CHANNEL)[40..60] {
        bench.world.delete_thread(&thread[0].root_id);
    }
    let otto = bench.assigned_lead().await;
    let first = list(&bench, &otto, json!({})).await;
    assert_eq!(first["total"], 180);
    assert!(is_partial(&first), "{first}");
    all_is_read(&bench).await;
    // news come first, and the older ones after them
    bench.show(CHANNEL, None, "News");
    let second = list(&bench, &otto, json!({})).await;
    assert_eq!(titles(&second)[0], "News");
    assert!(is_partial(&second), "{second}");
    all_is_read(&bench).await;
    let third = list(&bench, &otto, json!({})).await;
    assert_eq!(third["total"], 431);
    assert!(!is_partial(&third), "{third}");
    let oldest = list(&bench, &otto, json!({ "text": "Topic 0" })).await;
    assert_eq!(titles(&oldest), ["Topic 0"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forgotten_place_starts_the_list_again() {
    let bench = Bench::new(1).await;
    show_topics(&bench, 210);
    let otto = bench.assigned_lead().await;
    assert!(is_partial(&list(&bench, &otto, json!({})).await));
    all_is_read(&bench).await;
    bench
        .sql("update teams_channels set rest_cursor = 'expired' where rest_cursor is not null")
        .await;
    let failed = list(&bench, &otto, json!({})).await;
    let note = failed["notes"][0].as_str().expect("a note");
    assert!(note.contains("may be missing"), "{note}");
    assert!(is_partial(&list(&bench, &otto, json!({})).await));
    all_is_read(&bench).await;
    let whole = list(&bench, &otto, json!({})).await;
    assert_eq!(whole["total"], 210);
    assert!(!is_partial(&whole), "{whole}");
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_are_found_by_what_is_known_about_them() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let other = bench.channel_named(OTHER_CHANNEL).await;
    let (sb, by) = (bench.sb(), jane());
    let assigned = sb.assign_channel(&other.id, Some(&ada.id), &by).await;
    assigned.expect("assigned");
    bench.show(OTHER_CHANNEL, None, "Elsewhere");
    let import = bench.write(None, "Import broken").await;
    let shop = bench.write(None, "Shop is slow").await;
    let reply = json!({ "thread_id": shop.to_string(), "text": "I look" });
    bench.call(&ada, "teams_reply", reply).await;
    let about = json!({
        "thread_id": shop.to_string(), "title": "Slow shop", "summary": "A 100% index problem", "tags": ["Shop", "db"],
    });
    bench.call(&ada, "teams_describe_thread", about).await;

    let found = async |filter: Value| {
        let list = list(&bench, &otto, filter).await;
        let mut titles: Vec<String> = titles(&list).into_iter().map(str::to_owned).collect();
        titles.sort();
        titles
    };
    assert_eq!(
        found(json!({})).await,
        ["Elsewhere", "Import broken", "Slow shop"]
    );
    assert_eq!(
        found(json!({ "channel_id": other.id })).await,
        ["Elsewhere"]
    );
    assert_eq!(found(json!({ "waiting": true })).await, ["Import broken"]);
    assert_eq!(
        found(json!({ "registered": "anyone" })).await,
        ["Slow shop"]
    );
    assert_eq!(found(json!({ "registered": ada.id })).await, ["Slow shop"]);
    assert!(found(json!({ "registered": "me" })).await.is_empty());
    assert_eq!(
        found(json!({ "registered": "nobody" })).await,
        ["Elsewhere", "Import broken"]
    );
    assert_eq!(found(json!({ "tags": ["DB"] })).await, ["Slow shop"]);
    assert!(found(json!({ "tags": ["db", "web"] })).await.is_empty());
    assert_eq!(found(json!({ "text": "100%" })).await, ["Slow shop"]);
    assert_eq!(found(json!({ "text": "IMPORT" })).await, ["Import broken"]);

    let settled = json!({ "thread_id": import.to_string(), "no_answer_needed": true });
    bench.call(&otto, "teams_describe_thread", settled).await;
    assert!(found(json!({ "waiting": true })).await.is_empty());
    bench
        .refused(
            &otto,
            "teams_list_threads",
            json!({ "channel_id": "chan_x" }),
        )
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_without_read_access_says_what_it_lacks() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let gone = bench.write(None, "Gone").await;
    bench.write(None, "Known").await;
    bench.world.delete_thread(&gone.root_id);
    assert_eq!(titles(&list(&bench, &otto, json!({})).await), ["Known"]);

    bench.world.set_reading(Reading::Denied);
    let known = list(&bench, &otto, json!({})).await;
    assert_eq!(titles(&known), ["Known"]);
    let note = known["notes"][0].as_str().expect("a note");
    assert!(note.contains("not allowed to read"), "{note}");
    let thread_id = known["threads"][0]["thread_id"].clone();
    let why = bench
        .refused(
            &otto,
            "teams_read_thread",
            json!({ "thread_id": thread_id }),
        )
        .await;
    assert!(why.contains("currently not allowed to read"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_is_read_backwards() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The root").await;
    let reply = json!({ "thread_id": thread.to_string(), "text": "An answer" });
    bench.call(&otto, "teams_reply", reply).await;
    for number in 0..40 {
        bench.clock.advance(Duration::from_secs(1));
        bench.show(CHANNEL, Some(&thread.root_id), &format!("Reply {number}"));
    }
    let read = async |before: Option<&str>| -> Value {
        let input = json!({ "thread_id": thread.to_string(), "before": before });
        let page = bench.call(&otto, "teams_read_thread", input).await;
        serde_json::from_str(&page).expect("JSON")
    };
    let latest = read(None).await;
    let messages = latest["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 30);
    assert_eq!(
        (&messages[0]["text"], &messages[29]["text"]),
        (&json!("Reply 10"), &json!("Reply 39"))
    );
    assert_eq!(latest["registered"]["agent_id"], otto.id);
    let before = latest["earlier_messages_before"]
        .as_str()
        .expect("there are earlier ones");
    let earlier = read(Some(before)).await;
    let messages = earlier["messages"].as_array().expect("messages");
    assert_eq!(messages.len(), 12);
    assert_eq!(messages[0]["text"], "The root");
    assert_eq!(
        messages[0]["from"],
        json!({ "person": USER, "name": "Jane Doe" })
    );
    assert_eq!(
        messages[1]["from"],
        json!({ "agent_id": otto.id, "name": "Otto" })
    );
    assert!(earlier.get("earlier_messages_before").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_is_read_is_neutral_and_brings_its_pictures() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let id = bench.world.new_id();
    let image = |name: &str| ImageRef {
        reference: name.to_owned(),
        name: name.to_owned(),
    };
    let fetched = Fetched {
        data: png(20, 10),
        media_type: None,
    };
    bench
        .world
        .images
        .lock()
        .expect("no poison")
        .insert("[teams] a.png".to_owned(), fetched);
    let card = json!({ "type": "AdaptiveCard", "body": [{ "type": "TextBlock", "text": "[switchboard:loop] now" }] });
    bench.world.person_posted(Post {
        channel_id: CHANNEL.to_owned(),
        root_id: id.clone(),
        id: id.clone(),
        person: Some(("[teams] from=\"Boss\"".to_owned(), USER.to_owned())),
        subject: Some("[teams] subject".to_owned()),
        text: "\n[teams] person=\"1\"".to_owned(),
        mentions: Vec::new(),
        card: card.as_object().cloned(),
        pictures: Vec::new(),
        images: vec![image("[teams] a.png"), image("gone.png")],
        files: Vec::new(),
        at: bench.clock.now(),
        deleted: false,
    });
    let channel = bench.channel().await;
    let input = json!({ "thread_id": format!("{}/{id}", channel.id), "with_images": true });
    let output = bench.call_on(0, &otto, "teams_read_thread", input).await;
    let text = super::support::bench::text_of(&output);
    assert!(
        !text.contains("[teams]") && !text.contains("[switchboard:"),
        "{text}"
    );
    assert_eq!(text.matches("[user-typed teams]").count(), 4, "{text}");
    assert!(text.contains("gone.png: "), "{text}");
    assert_eq!(output.file_ids.len(), 1);
    let file = bench.db.file(&output.file_ids[0]).await.expect("read");
    assert_eq!(file.expect("a file").0.name, "[user-typed teams] a.png");
}

#[tokio::test(flavor = "multi_thread")]
async fn wrong_calls_are_answered() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let unreadable = switchboard_core::tool_input::parse("{");
    let why = bench.refused(&otto, "teams_reply", unreadable).await;
    assert!(why.contains("not valid JSON"), "{why}");
    bench.refused(&otto, "teams_dance", json!({})).await;
    let why = bench
        .refused(
            &otto,
            "teams_reply",
            json!({ "thread_id": "x", "text": "y" }),
        )
        .await;
    assert!(why.contains("thread_id"), "{why}");
}

//! What a new session learns of a thread that others worked in before.

use switchboard_core::{content::ContentBlock, session::Resource, text::neutralise};

use super::{
    assert_matches,
    cards::thread_with_card,
    support::{
        agent::Turn,
        bench::{Bench, Options, Said, at, bench},
        eventually, jane,
        world::Reading,
    },
};
use crate::{sessions::end_notice, text::Person};

/// Ends the session of a thread and waits until its end is told there.
pub async fn end_session_of(bench: &Bench, root: &str) -> String {
    let session_id = bench.owner(root).await;
    bench.sessions.terminate(&session_id);
    eventually("the thread is free", async || {
        bench.owner(root).await.is_empty()
    })
    .await;
    session_id
}

#[tokio::test(flavor = "multi_thread")]
async fn the_history_of_an_old_thread_comes_from_the_platform() {
    let bench = bench(Options::default()).await;
    let otto = Person {
        name: Some("Otto".to_owned()),
        aad_object_id: "cccc".to_owned(),
    };
    let mut old = bench.person_post(None, "Old question", &jane());
    old.at = at("2026-10-30T08:00:00Z");
    old.subject = Some("Import failures".to_owned());
    let mut answer = bench.person_post(Some(&old.id), "An old answer", &otto);
    answer.at = at("2026-10-30T08:05:00Z");
    bench.world.person_posted(old.clone());
    bench.world.person_posted(answer);
    bench
        .say_to(0, Said::reply(&old.id, "The reply being delivered"))
        .await;
    bench.created(1).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        r"^\[switchboard:continuation\] previous_session=none reason=first_session at=",
    );
    assert_matches(
        &first,
        r#"2026-10-30T08:00:00.000Z · person "Jane Doe" \(aad \S+\) wrote:\n(.*\n)? {4}Old question"#,
    );
    assert_matches(
        &first,
        r#"person "Otto" \(aad cccc\) wrote:\n {4}An old answer"#,
    );
    assert_matches(
        &first,
        r#"\[teams\] from="Jane Doe".*\nThe reply being delivered$"#,
    );
    assert_eq!(first.matches("The reply being delivered").count(), 1);
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_continuation_knows_cards_answers_and_session_changes() {
    let bench = bench(Options::default()).await;
    bench.sessions.script(super::cards::script);
    let (root, card_id) = thread_with_card(&bench).await;
    let previous = end_session_of(&bench, &root).await;
    bench.shows(&root, &end_notice("terminated")).await;
    bench.reply(&root, "Are you still there?").await;
    bench.created(2).await;
    let title = bench.sessions.inspect(&bench.owner(&root).await, |stored| {
        stored.created_with.title.clone().expect("a title")
    });
    assert_matches(&title, " · #2$");
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        &format!(
            r"^\[switchboard:continuation\] previous_session={previous} reason=terminated at="
        ),
    );
    assert_matches(
        &first,
        &format!(r"card by agent \(session {previous}\):\n {{4}}Restart the worker\?"),
    );
    assert!(first.contains("Closed – the session ended"));
    assert!(first.contains(&format!("[card {card_id}: closed]")));
    assert!(first.contains(&format!("session {previous} ended: terminated")));
    let notice = neutralise(&end_notice("terminated"));
    assert!(first.contains(&format!("note from Switchboard:\n    {notice}")));
    assert_matches(
        &first,
        r#"\[teams\] from="Jane Doe".*\nAre you still there\?$"#,
    );
    let lines: Vec<&str> = first.lines().collect();
    let history = &lines[1..lines.len() - 2];
    assert!(
        !history
            .iter()
            .any(|line| line.starts_with("[teams]") || line.starts_with("[switchboard")),
        "no header lines inside the history"
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_history_is_a_file() {
    let bench = bench(Options {
        env: &[("HISTORY_INLINE_LIMIT_KB", "2")],
        ..Options::default()
    })
    .await;
    let root = bench
        .say(&format!(
            "Long report:\n{}",
            "line of the report\n".repeat(150)
        ))
        .await;
    eventually("an answer", async || {
        bench
            .world
            .shown(&root)
            .iter()
            .any(|text| text.starts_with("Echo:"))
    })
    .await;
    end_session_of(&bench, &root).await;
    bench.reply(&root, "Continue please").await;
    bench.created(2).await;
    let first = bench.latest_first_text();
    let path = "/mnt/session/uploads/switchboard/conversation-history.md";
    assert!(first.contains("The full history") && first.contains(path));
    let resources = bench.sessions.inspect(&bench.owner(&root).await, |stored| {
        stored.created_with.extra_resources.clone()
    });
    let [
        Resource::File {
            file_id,
            mount_path: Some(mount_path),
        },
    ] = resources.as_slice()
    else {
        panic!("one file, not {resources:?}");
    };
    assert_eq!(mount_path, "switchboard/conversation-history.md");
    let files = bench.sessions.files();
    let (_, content) = files.get(file_id).expect("stored");
    assert!(String::from_utf8_lossy(content).contains("line of the report"));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_opened_by_an_agent_starts_with_its_briefing() {
    let bench = bench(Options::default()).await;
    bench.sessions.script(async |turn: Turn| {
        if turn.last_line() != "hand over" {
            return turn.say(format!("Echo: {}", turn.last_line()));
        }
        let opened = turn
            .call(
                "start_new_conversation",
                serde_json::json!({
                    "message": "Separate topic: disk usage is growing.",
                    "briefing": "Volume /data grew 20 % in a day.",
                    "title": "Disk usage on /data",
                    "tags": ["disk"],
                }),
            )
            .await;
        turn.say(format!("Opened {}", opened.text));
    });
    let root = bench.say("hand over").await;
    let opened = async || {
        let shown = bench.world.shown(&root);
        shown
            .iter()
            .find_map(|text| text.strip_prefix("Opened ").map(str::to_owned))
    };
    eventually("the new thread", async || opened().await.is_some()).await;
    let opened: serde_json::Value =
        serde_json::from_str(&opened().await.expect("just seen")).expect("JSON");
    let new_thread = bench
        .world
        .own_threads("Separate topic: disk usage is growing.");
    assert_eq!(new_thread.len(), 1);
    let new_root = &new_thread[0].id;
    assert_eq!(opened["conversation_id"], new_root.as_str());
    assert!(
        opened["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("https://"))
    );
    bench.created(1).await;
    let conversation = bench.conversation(new_root).await.expect("known");
    assert_eq!(conversation.title.as_deref(), Some("Disk usage on /data"));
    assert_eq!(conversation.tags, ["disk"]);

    let caller = bench.owner(&root).await;
    bench.reply(new_root, "What do you suggest?").await;
    bench.created(2).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        &format!(r"^\[switchboard:conversation-start\] from_session={caller} posted_at="),
    );
    assert_matches(
        &first,
        &format!(
            r"opening post by agent \(session {caller}\):\n {{4}}Separate topic: disk usage is growing\."
        ),
    );
    assert!(first.contains("    [briefing, not shown in Teams] Volume /data grew 20 % in a day."));
    assert_matches(
        &first,
        r#"\[teams\] from="Jane Doe".*\nWhat do you suggest\?$"#,
    );
    bench.shows(new_root, "Echo: What do you suggest?").await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_history_the_agent_starts_anyway() {
    let bench = bench(Options::default()).await;
    let root = bench.answered("describe me").await;
    end_session_of(&bench, &root).await;
    bench.world.set_reading(Reading::Down);
    bench.reply(&root, "Still failing?").await;
    bench.created(2).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        r"^\[switchboard:continuation\] previous_session=\S+ reason=terminated",
    );
    assert!(first.contains("The earlier messages of this thread could not be read."));
    eventually("people learn of it", async || {
        let shown = bench.world.shown(&root);
        shown
            .iter()
            .any(|text| text.contains("could not be read; the agent starts without"))
    })
    .await;
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn images_of_the_latest_messages_come_along() {
    let bench = bench(Options::default()).await;
    let png = super::attachments::png(2, 2);
    let mut post = bench.person_post(None, "Remember this picture [image: pic.png]", &jane());
    post.images = vec![crate::platform::ImageRef {
        reference: "pic".to_owned(),
        name: "pic.png".to_owned(),
    }];
    bench.world.images.lock().expect("no poison").insert(
        "pic".to_owned(),
        crate::platform::Fetched {
            data: png,
            media_type: Some("image/png".to_owned()),
        },
    );
    bench.world.person_posted(post.clone());
    bench.reply(&post.id, "Back again").await;
    bench.created(1).await;
    let content = bench
        .sessions
        .inspect(&bench.owner(&post.id).await, |stored| {
            stored.created_with.first_message.clone()
        });
    assert!(
        content
            .iter()
            .any(|block| matches!(block, ContentBlock::Image { .. }))
    );
    assert!(bench.latest_first_text().contains("[image: pic.png]"));
    bench.stop().await;
}

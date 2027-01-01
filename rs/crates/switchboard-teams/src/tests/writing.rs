//! What agents post: messages, pictures, new threads, and words to the admins.

use std::{
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use serde_json::json;
use switchboard_artifacts::testing::URL;
use switchboard_core::{
    agent::Agent,
    artifact::{Recipient, Right},
};

use super::support::{
    ADMIN, CHANNEL, OTHER_CHANNEL, USER, address,
    bench::{Bench, text_of},
    jane, png, team,
    world::{Outage, Post},
};
use crate::{
    platform::PlatformError,
    store::{
        posts::PostKind,
        threads::{Taken, ThreadKey},
    },
};

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_shows_text_mentions_and_pictures() {
    let mut bench = Bench::new(1).await;
    let (small, large) = (png(20, 10), png(3_000, 300));
    bench.sandbox.0.extend([
        ("chart.png".to_owned(), small.clone()),
        ("/work/large.png".to_owned(), large.clone()),
    ]);
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "How many?").await;
    let done = bench
        .call(
            &otto,
            "teams_reply",
            json!({
                "thread_id": thread.to_string(),
                "text": "**Seven**",
                "mentions": [{ "person": USER, "name": "Jane Doe" }],
                "pictures": ["chart.png", "/work/large.png"],
            }),
        )
        .await;
    let post = bench.world.own_posts(|_| true).pop().expect("a post");
    assert!(done.contains(&format!("as message {}", post.id)), "{done}");
    assert!(
        done.contains("Made smaller to fit into the message: large.png;"),
        "{done}"
    );
    assert_eq!(post.root_id, thread.root_id);
    assert_eq!(post.text, "**Seven**");
    assert_eq!(post.mentions[0].id, USER);
    assert_eq!(post.pictures.len(), 2);
    assert_eq!(post.pictures[0].data, small);
    assert!(post.pictures[1].data.len() < 1024 * 1024);
    assert!(!bench.is_waiting(&thread).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_posted_when_a_picture_cannot_be_shown() {
    let mut bench = Bench::new(1).await;
    let report = ("report.csv".to_owned(), b"a;b".to_vec());
    bench.sandbox.0.extend([report]);
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "How many?").await;
    for (path, reason) in [
        ("no.png", "no.png: the file was not found"),
        (
            "report.csv",
            "report.csv is no picture Teams can show; put the file into an artifact",
        ),
    ] {
        let input = json!({ "thread_id": thread.to_string(), "text": "See", "pictures": [path] });
        let why = bench.refused(&otto, "teams_reply", input).await;
        assert!(why.contains(reason), "{why}");
    }
    assert!(bench.world.own_posts(|_| true).is_empty());
    assert_eq!(bench.registered(&thread).await, None);
}

/// The Microsoft 365 group of the team.
const GROUP: &str = "cccccccc-0000-0000-0000-000000000003";

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_learns_who_cannot_open_what_it_links_to() {
    let bench = Bench::new(1).await;
    let mut team = team();
    team.group_id = Some(GROUP.to_owned());
    bench.store().remember_team(&team).await.expect("saved");
    let otto = bench.assigned_lead().await;
    let id = bench.shelf.put(&jane(), "Report", &[("a.html", b"<p>")]);
    let crew = Recipient::Crew {
        id: otto.crew_id.clone(),
    };
    bench.shelf.set_right(&id, crew, Some(Right::Edit));
    let thread = bench.write(None, "How many?").await;
    let address = format!("{URL}/a/{id}");
    let reply = |mentioned: &str| {
        json!({
            "thread_id": thread.to_string(),
            "text": format!("See {address}"),
            "mentions": [{ "person": mentioned, "name": "Somebody" }],
        })
    };
    let done = bench.call(&otto, "teams_reply", reply(ADMIN)).await;
    let expected = format!(
        "the artifact \"Report\" ({id}) is not shared with the channel's team as a whole, \"Somebody\"."
    );
    assert!(done.contains(&expected), "{done}");
    let done = bench.call(&otto, "teams_reply", reply(USER)).await;
    assert!(done.ends_with("the channel's team as a whole."), "{done}");

    let group = Recipient::Group {
        id: GROUP.to_owned(),
    };
    bench.shelf.set_right(&id, group, Some(Right::Read));
    let done = bench.call(&otto, "teams_reply", reply(USER)).await;
    assert!(!done.contains("Note"), "{done}");
    let card = json!({
        "type": "AdaptiveCard", "version": "1.5",
        "body": [{ "type": "TextBlock", "text": format!("{URL}/a/art_0000unknown") }],
    });
    let card = json!({ "thread_id": thread.to_string(), "card": card });
    let done = bench.call(&otto, "teams_post_card", card).await;
    assert!(done.contains("is no artifact your crew can open"), "{done}");

    let many: Vec<String> = (0..52).map(|n| format!("{URL}/a/art_{n:0>12}")).collect();
    let input = json!({ "thread_id": thread.to_string(), "text": many.join(" ") });
    let done = bench.call(&otto, "teams_reply", input).await;
    assert!(done.contains("for 2 more artifacts"), "{done}");

    // nobody can tell who is in a private or shared channel
    bench
        .sql("update teams_channels set is_listed = false")
        .await;
    let done = bench.call(&otto, "teams_reply", reply(USER)).await;
    assert!(done.contains("cannot be checked"), "{done}");

    // that is no reason not to post
    bench.shelf.is_down.store(true, Ordering::SeqCst);
    let open = json!({ "text": format!("News: {address}") });
    let done = bench.call(&otto, "teams_open_thread", open).await;
    assert!(done.contains("could not be found out"), "{done}");
    assert_eq!(bench.world.own_threads("News").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_text_becomes_several_messages() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Everything, please").await;
    let text = format!("{}\n\n{}\n\nEnd", "a".repeat(11_000), "b".repeat(11_000));
    let input = json!({ "thread_id": thread.to_string(), "text": text });
    bench.call(&otto, "teams_reply", input.clone()).await;
    let shown = bench.world.shown(&thread.root_id);
    assert_eq!(shown.len(), 2);
    assert!(shown[1].starts_with('b') && shown[1].ends_with("\n\nEnd"));

    bench.world.set_outage(Some(Outage {
        root_id: None,
        beginning: "b",
        error: PlatformError::failed("Teams: HTTP 502"),
    }));
    let why = bench.refused(&otto, "teams_reply", input).await;
    assert!(
        why.contains("Posted in") && why.contains("only the first 1 were posted: Teams: HTTP 502"),
        "{why}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_opens_a_thread_is_registered() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let done = bench
        .call(
            &otto,
            "teams_open_thread",
            json!({ "text": "# Nightly check\nAll good.", "title": "Checks", "tags": ["Night"] }),
        )
        .await;
    let post = bench
        .world
        .own_threads("# Nightly")
        .pop()
        .expect("a thread");
    let channel = bench.channel().await;
    let thread = ThreadKey::new(&channel.id, &post.id);
    assert_eq!(post.channel_id, CHANNEL);
    assert!(
        done.contains(&format!("Opened thread {thread}. You are registered")),
        "{done}"
    );
    let row = bench.store().thread(&thread).await.expect("read");
    let row = row.expect("a row");
    assert_eq!(
        (row.topic.as_str(), row.title.as_deref()),
        ("Nightly check", Some("Checks"))
    );
    assert_eq!(
        (row.tags, row.agent_id),
        (vec!["night".to_owned()], Some(otto.id.clone()))
    );
    assert_eq!(row.waiting_since, None);

    bench.write(Some(&post.id), "Thanks").await;
    let received = bench.received(&otto.id).await.pop().expect("a message");
    assert!(
        received.header.contains("thread=\"Checks\""),
        "{}",
        received.header
    );
    assert!(received.header.contains("registered=\"you\""));

    let nothing = bench.refused(&otto, "teams_open_thread", json!({})).await;
    assert!(nothing.contains("needs a text or pictures"), "{nothing}");
}

/// Someone else of the crew registers for the thread that is being opened.
fn taken_meanwhile(bench: &Bench, by: &Agent) {
    let (sb, world, agent_id) = (
        Arc::clone(bench.sb()),
        Arc::clone(&bench.world),
        by.id.clone(),
    );
    bench.world.meanwhile.set(async move {
        let root = world.own_posts(Post::is_root).pop().expect("a thread");
        let channel = sb.store.channel_at(&address(&root.channel_id)).await;
        let channel = channel.expect("read").expect("a channel");
        let thread = ThreadKey::new(&channel.id, root.id);
        let taken = sb.store.register(&thread, &agent_id).await;
        assert_eq!(taken.expect("asked"), Taken::Now);
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn whoever_loses_the_thread_it_opened_writes_no_more_there() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    taken_meanwhile(&bench, &ada);
    let text = format!("{}\n\n{}", "a".repeat(11_000), "b".repeat(11_000));
    let input = json!({ "text": text, "title": "Mine" });
    let why = bench.refused(&otto, "teams_open_thread", input).await;
    assert!(
        why.contains("Opened thread") && why.contains("You are not registered for it: \"Ada\""),
        "{why}"
    );
    assert!(why.contains("only the first one was posted"), "{why}");
    let posts = bench.world.own_posts(|_| true);
    assert_eq!(posts.len(), 1);
    let channel = bench.channel().await;
    let thread = ThreadKey::new(&channel.id, &posts[0].id);
    let row = bench.store().thread(&thread).await.expect("read");
    assert_eq!(row.expect("a row").title, None);

    taken_meanwhile(&bench, &ada);
    let input = json!({ "text": "It needs a permission." });
    let why = bench.refused(&otto, "teams_notify_admins", input).await;
    assert!(
        why.contains("The admins are told") && why.contains("You are not registered for it"),
        "{why}"
    );
}

/// The tables of the threads are not there for this time.
fn threads_are_away(bench: &Bench, time: Duration) -> impl Future<Output = ()> + 'static {
    let pool = bench.db.pool().clone();
    async move {
        let rename = async |statement: &'static str| {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("renamed");
        };
        rename("alter table teams_threads rename to taken_away").await;
        tokio::time::sleep(time).await;
        rename("alter table taken_away rename to teams_threads").await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_posted_message_is_never_reported_as_failed() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    for (time, is_registered) in [(200, true), (1_500, false)] {
        let away = threads_are_away(&bench, Duration::from_millis(time));
        // the database is away as soon as the thread shows, and comes back in the background
        let (gone, is_gone) = tokio::sync::oneshot::channel();
        bench.world.meanwhile.set(async move {
            tokio::spawn(away);
            tokio::time::sleep(Duration::from_millis(50)).await;
            gone.send(()).expect("the test waits");
        });
        let output = bench
            .call_on(0, &otto, "teams_open_thread", json!({ "text": "News" }))
            .await;
        is_gone.await.expect("it was away");
        let text = text_of(&output);
        assert!(text.contains("Opened thread"), "{text}");
        assert_eq!(!output.is_error, is_registered, "{text}");
        assert_eq!(text.contains("You are not registered"), !is_registered);
        tokio::time::sleep(Duration::from_millis(time)).await;
    }
    assert_eq!(bench.world.own_threads("News").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_answer_does_not_settle_a_newer_question() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "How many?").await;
    let newer = bench.message(Some(&thread.root_id), "And how long?", Vec::new());
    let (newer, sb) = (newer.await, Arc::clone(bench.sb()));
    bench.world.meanwhile.set(async move {
        sb.deliver(newer).await.expect("delivered");
    });
    let reply = json!({ "thread_id": thread.to_string(), "text": "Seven" });
    bench.call(&otto, "teams_reply", reply.clone()).await;
    assert!(bench.is_waiting(&thread).await);
    let followed = bench.store().followed(&otto.id).await.expect("read");
    assert_eq!(followed.len(), 1, "people still see it work");
    bench.call(&otto, "teams_reply", reply).await;
    assert!(!bench.is_waiting(&thread).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn every_call_for_the_admins_opens_a_thread_whichever_pod_asks() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    let input = json!({ "text": "The import needs a permission." });
    let (first, second) = tokio::join!(
        bench.call_on(0, &otto, "teams_notify_admins", input.clone()),
        bench.call_on(1, &otto, "teams_notify_admins", input.clone()),
    );
    assert!(!first.is_error && !second.is_error, "{first:?} {second:?}");
    let done = bench.call(&otto, "teams_notify_admins", input).await;
    assert!(done.contains("You are registered for it"), "{done}");
    let threads = bench.world.own_threads("🔔 **Otto needs an admin**");
    assert_eq!(threads.len(), 3, "no limit per channel and day");
    assert_eq!(bench.world.own_posts(|_| true).len(), 3);
    let channel = bench.channel().await;
    for post in &threads {
        assert_eq!(post.mentions[0].id, ADMIN);
        let thread = ThreadKey::new(&channel.id, &post.id);
        assert_eq!(bench.registered(&thread).await, Some(otto.id.clone()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_for_the_admins_can_answer_in_a_thread() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The import fails").await;
    let input = json!({ "thread_id": thread.to_string(), "text": "It needs a permission." });
    let done = bench.call(&otto, "teams_notify_admins", input).await;
    let posts = bench.world.own_posts(|_| true);
    assert_eq!(posts.len(), 1);
    let post = &posts[0];
    assert_eq!(post.root_id, thread.root_id);
    assert!(!post.is_root());
    assert_eq!(
        post.text,
        "🔔 **Otto needs an admin**\n\nIt needs a permission."
    );
    assert_eq!(post.mentions[0].id, ADMIN);
    assert!(
        done.contains(&format!("in thread {thread} as message {}.", post.id))
            && done.contains("You are registered for this thread now"),
        "{done}"
    );
    assert_eq!(bench.registered(&thread).await, Some(otto.id.clone()));
    assert!(!bench.is_waiting(&thread).await);
    // it is kept as a post of the agent, like every message it writes
    let kept = bench.store().posts(&thread).await.expect("read");
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].message_id, post.id);
    assert_eq!(kept[0].kind, PostKind::AdminNotice);
    assert_eq!(kept[0].agent_id, Some(otto.id.clone()));

    // again on the same day, with the thread's channel named
    let channel = bench.channel().await;
    let again =
        json!({ "channel_id": channel.id, "thread_id": thread.to_string(), "text": "Still." });
    let done = bench.call(&otto, "teams_notify_admins", again).await;
    assert!(!done.contains("registered"), "{done}");
    assert_eq!(bench.world.shown(&thread.root_id).len(), 2);
    assert!(bench.world.own_posts(Post::is_root).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_for_the_admins_answers_only_where_the_agent_may_write() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let channel = bench.channel().await;
    let other = bench.channel_named(OTHER_CHANNEL).await;
    let elsewhere = bench.show(OTHER_CHANNEL, None, "Elsewhere");
    let thread = bench.write(None, "The import fails").await;
    let notice = |channel_id: Option<&str>, thread_id: &str| {
        let mut input = json!({ "thread_id": thread_id, "text": "It needs a permission." });
        if let Some(channel_id) = channel_id {
            input["channel_id"] = channel_id.into();
        }
        bench.refused(&otto, "teams_notify_admins", input)
    };
    let in_other = format!("{}/{elsewhere}", other.id);

    // a channel of somebody else, a thread the channel does not have, and no thread at all
    let why = notice(None, &in_other).await;
    assert!(why.contains("your crew has no such channel"), "{why}");
    let why = notice(Some(&other.id), &thread.to_string()).await;
    assert!(why.contains("your crew has no such channel"), "{why}");
    let why = notice(None, &format!("{}/{elsewhere}", channel.id)).await;
    assert!(why.contains("there is no thread"), "{why}");
    let why = notice(None, "somewhere").await;
    assert!(why.contains("thread_id: use an ID"), "{why}");

    // the channel that is named is the thread's, also among the crew's own
    let (sb, by) = (bench.sb(), jane());
    let assigned = sb.assign_channel(&other.id, Some(&otto.id), &by).await;
    assigned.expect("assigned");
    let why = notice(Some(&other.id), &thread.to_string()).await;
    assert!(why.contains("not in the channel"), "{why}");
    let why = notice(Some(&channel.id), &in_other).await;
    assert!(why.contains("not in the channel"), "{why}");

    // only the registered agent writes in a thread
    let register = json!({ "thread_id": thread.to_string() });
    bench.call(&ada, "teams_register", register).await;
    let why = notice(None, &thread.to_string()).await;
    assert!(why.contains("\"Ada\"") && why.contains(&ada.id), "{why}");
    assert!(bench.world.own_posts(|_| true).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_of_two_pods_calls_the_admins_in_a_thread() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    for number in 0..5 {
        let thread = bench.write(None, &format!("Matter {number}")).await;
        let input = json!({ "thread_id": thread.to_string(), "text": "It needs a permission." });
        let (first, second) = tokio::join!(
            bench.call_on(0, &otto, "teams_notify_admins", input.clone()),
            bench.call_on(1, &ada, "teams_notify_admins", input),
        );
        assert_ne!(first.is_error, second.is_error, "{first:?} {second:?}");
        let winner = if first.is_error { &ada } else { &otto };
        assert_eq!(bench.registered(&thread).await, Some(winner.id.clone()));
        let shown = bench.world.shown(&thread.root_id);
        assert_eq!(shown.len(), 1, "{shown:?}");
        assert!(shown[0].contains(&format!("**{} needs", winner.name)));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_for_the_admins_that_cannot_be_made_takes_no_thread() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The import fails").await;
    let notice = |text: String| {
        let input = json!({ "thread_id": thread.to_string(), "text": text });
        bench.refused(&otto, "teams_notify_admins", input)
    };
    let nothing_happened = async || {
        assert_eq!(bench.registered(&thread).await, None);
        assert!(bench.world.own_posts(|_| true).is_empty());
    };
    for text in [String::new(), " \n".to_owned(), "a".repeat(2_001)] {
        let why = notice(text).await;
        assert!(why.contains("text: 1 to 2000 characters"), "{why}");
        nothing_happened().await;
    }

    // the team is of a tenant that has no admin
    let mut team = team();
    team.tenant_id = "00000000-0000-0000-0000-000000000000".to_owned();
    bench.store().remember_team(&team).await.expect("saved");
    let why = notice("It needs a permission.".to_owned()).await;
    assert!(why.contains("no admins are configured"), "{why}");
    nothing_happened().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_for_the_admins_keeps_a_thread_only_when_it_may_have_arrived() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The import fails").await;
    let outage = |error: PlatformError| Outage {
        root_id: None,
        beginning: "",
        error,
    };
    let notice = || {
        let input = json!({ "thread_id": thread.to_string(), "text": "It needs a permission." });
        bench.refused(&otto, "teams_notify_admins", input)
    };

    // what Teams rejects was not posted
    let rejected = PlatformError::Rejected("Teams: HTTP 400: bad mention".to_owned());
    bench.world.set_outage(Some(outage(rejected)));
    let why = notice().await;
    assert!(
        why.contains("bad mention") && !why.contains("registered"),
        "{why}"
    );
    assert_eq!(bench.registered(&thread).await, None);

    // nobody can tell whether Teams took it
    let failed = PlatformError::failed("Teams: HTTP 502");
    bench.world.set_outage(Some(outage(failed)));
    let why = notice().await;
    assert!(
        why.contains("Teams: HTTP 502") && why.contains("You are registered for this thread now"),
        "{why}"
    );
    assert_eq!(bench.registered(&thread).await, Some(otto.id.clone()));
    assert!(bench.world.own_posts(|_| true).is_empty());
    assert!(bench.is_waiting(&thread).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_call_for_the_admins_reaches_no_thread_of_another_crew() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The import fails").await;
    let stranger = bench.lead("Mallory").await;
    let input = json!({ "thread_id": thread.to_string(), "text": "It needs a permission." });
    let why = bench.refused(&stranger, "teams_notify_admins", input).await;
    assert!(why.contains("no channel"), "{why}");
    assert!(bench.world.own_posts(|_| true).is_empty());
    assert_eq!(bench.registered(&thread).await, None);
    drop(otto);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reaction_is_no_answer_and_registers_nobody() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "The shop hangs").await;
    let react = |reaction: &str, remove: bool| {
        json!({
            "thread_id": thread.to_string(), "message_id": thread.root_id,
            "reaction": reaction, "remove": remove,
        })
    };
    let reactions = || bench.world.reactions(&thread.root_id);
    bench
        .call(&otto, "teams_react", react("1f440_eyes", false))
        .await;
    bench.call(&otto, "teams_react", react("like", false)).await;
    assert_eq!(reactions(), ["1f440_eyes", "like"]);
    bench
        .call(&otto, "teams_react", react("1f440_eyes", true))
        .await;
    assert_eq!(reactions(), ["like"]);
    assert!(bench.is_waiting(&thread).await);
    assert_eq!(bench.registered(&thread).await, None);
    assert!(bench.world.shown(&thread.root_id).is_empty());

    for (field, value, why) in [
        ("reaction", "👀", "not the emoji itself"),
        ("reaction", "../like", "not the emoji itself"),
        ("message_id", "1/reactions/like", "message_id: use the ID"),
        ("message_id", "42", "there is no message 42"),
    ] {
        let mut input = react("like", false);
        input[field] = value.into();
        let refused = bench.refused(&otto, "teams_react", input).await;
        assert!(refused.contains(why), "{refused}");
    }

    // where another agent is registered, only that one reacts
    let ada = bench.helper(&otto, "Ada").await;
    let register = json!({ "thread_id": thread.to_string() });
    bench.call(&ada, "teams_register", register).await;
    let refused = bench
        .refused(&otto, "teams_react", react("heart", false))
        .await;
    assert!(refused.contains("Ada"), "{refused}");
    bench.call(&ada, "teams_react", react("heart", false)).await;
    assert_eq!(reactions(), ["like", "heart"]);
}

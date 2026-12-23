//! Who is registered for a thread: one agent, the first one, until it ends.

use serde_json::json;
use switchboard_db::agents::By;

use super::support::{bench::Bench, settle};
use crate::store::threads::{Taken, ThreadKey, index::Description};

#[tokio::test(flavor = "multi_thread")]
async fn the_first_of_two_pods_registers() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    for number in 0..5 {
        let thread = bench.write(None, &format!("Matter {number}")).await;
        let input = json!({ "thread_id": thread.to_string() });
        let (first, second) = tokio::join!(
            bench.call_on(0, &otto, "teams_register", input.clone()),
            bench.call_on(1, &ada, "teams_register", input),
        );
        assert_ne!(first.is_error, second.is_error, "{first:?} {second:?}");
        let winner = if first.is_error { &ada } else { &otto };
        assert_eq!(bench.registered(&thread).await, Some(winner.id.clone()));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn replying_registers_and_keeps_others_out() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "Is the import broken?").await;
    let reply = json!({ "thread_id": thread.to_string(), "text": "I look." });
    let done = bench.call(&ada, "teams_reply", reply.clone()).await;
    assert!(
        done.contains("You are registered for this thread now"),
        "{done}"
    );
    let again = bench.call(&ada, "teams_reply", reply.clone()).await;
    assert!(!again.contains("registered"), "{again}");

    let why = bench.refused(&otto, "teams_reply", reply).await;
    assert!(why.contains("\"Ada\"") && why.contains(&ada.id), "{why}");
    let card = json!({ "thread_id": thread.to_string(), "card": { "type": "AdaptiveCard", "version": "1.5" } });
    bench.refused(&otto, "teams_post_card", card).await;
    let title = json!({ "thread_id": thread.to_string(), "title": "Mine" });
    bench.refused(&otto, "teams_describe_thread", title).await;
    let release = json!({ "thread_id": thread.to_string() });
    bench.refused(&otto, "teams_release", release.clone()).await;
    assert_eq!(bench.world.shown(&thread.root_id), ["I look.", "I look."]);

    // the registered agent hears of what follows, until it releases the thread
    bench.write(Some(&thread.root_id), "And now?").await;
    assert!(
        bench
            .told(&ada, 1)
            .await
            .header
            .contains("registered=\"you\"")
    );
    let done = bench.call(&ada, "teams_release", release).await;
    assert!(done.contains(&otto.id), "{done}");
    bench.write(Some(&thread.root_id), "Anyone?").await;
    assert_eq!(bench.told(&otto, 3).await.text, "Anyone?");
    assert_eq!(bench.received(&ada.id).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn registering_shows_the_latest_messages() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let root_id = bench.show(super::support::CHANNEL, None, "An old matter");
    let channel = bench.channel().await;
    let thread = ThreadKey::new(&channel.id, &root_id);
    let input = json!({ "thread_id": thread.to_string() });
    let done = bench.call(&otto, "teams_register", input.clone()).await;
    assert!(
        done.contains("You are registered") && done.contains("An old matter"),
        "{done}"
    );
    let again = bench.call(&otto, "teams_register", input).await;
    assert!(again.contains("already"), "{again}");

    for wrong in [format!("{}/1", channel.id), "chan_x/1".to_owned(), root_id] {
        let input = json!({ "thread_id": wrong });
        bench.refused(&otto, "teams_register", input).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn other_crews_stay_outside() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Hello").await;
    let stranger = bench.lead("Mallory").await;
    for tool in ["teams_reply", "teams_read_thread", "teams_register"] {
        let input = json!({ "thread_id": thread.to_string() });
        let why = bench.refused(&stranger, tool, input).await;
        assert!(why.contains("no channel"), "{why}");
    }
    let taken = bench.store().register(&thread, &stranger.id).await;
    assert_eq!(taken.expect("asked"), Taken::NotAllowed);
    assert_eq!(bench.registered(&thread).await, None);
    drop(otto);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_registration_ends_with_its_agent() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "Hello").await;
    let reply = json!({ "thread_id": thread.to_string(), "text": "Hi" });
    bench.call(&ada, "teams_reply", reply).await;
    bench
        .db
        .delete_agent(&ada.id, By::Outside)
        .await
        .expect("deleted");
    assert_eq!(bench.registered(&thread).await, None);
    bench.write(Some(&thread.root_id), "Still there?").await;
    let received = bench.received(&otto.id).await;
    let last = received.last().expect("a message");
    assert_eq!(last.text, "Still there?");
    assert!(
        last.header.contains("registered=\"nobody\""),
        "{}",
        last.header
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crew_without_the_channel_has_no_registrations_there() {
    let bench = Bench::new(1).await;
    let otto = bench.lead("Otto").await;
    let ada = bench.helper(&otto, "Ada").await;
    bench.assign(Some(&ada)).await;
    let thread = bench.write(None, "Hello").await;
    let reply = json!({ "thread_id": thread.to_string(), "text": "Hi" });
    bench.call(&otto, "teams_reply", reply).await;

    // the channel is free with its agent, although nobody took it away
    bench
        .db
        .delete_agent(&ada.id, By::Outside)
        .await
        .expect("deleted");
    let before = bench.received(&otto.id).await.len();
    let (_, delivered) = bench
        .write_with(Some(&thread.root_id), "Anyone?", Vec::new())
        .await;
    assert_eq!(delivered, crate::threads::Delivered::ToNobody);
    settle().await;
    assert_eq!(bench.received(&otto.id).await.len(), before);
    bench.sb().sweep().await;
    assert_eq!(bench.registered(&thread).await, None);

    // another crew can take the thread before the sweep, too
    let eve = bench.lead("Eve").await;
    bench.assign(Some(&eve)).await;
    let taken = bench.store().register(&thread, &eve.id).await;
    assert_eq!(taken.expect("asked"), Taken::Now);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_deleted_in_teams_is_forgotten() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Hello").await;
    bench.world.delete_thread(&thread.root_id);
    let reply = json!({ "thread_id": thread.to_string(), "text": "Hi" });
    let why = bench.refused(&otto, "teams_reply", reply.clone()).await;
    assert!(why.contains("deleted in Teams"), "{why}");
    let why = bench.refused(&otto, "teams_reply", reply).await;
    assert!(why.contains("there is no thread"), "{why}");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_registered_agent_describes_a_thread() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "Hello").await;
    let register = json!({ "thread_id": thread.to_string() });
    bench.call(&ada, "teams_register", register).await;
    // whoever registers after a check of its own is not overwritten either
    let title = |title: &str| Description {
        title: Some(title.to_owned()),
        ..Description::default()
    };
    let (mine, ours) = (title("Mine"), title("Ours"));
    let store = bench.store();
    let described = store.describe(&thread, &otto.id, &mine, Some(1));
    assert!(!described.await.expect("asked"));
    assert!(bench.is_waiting(&thread).await);
    let described = store.describe(&thread, &ada.id, &ours, None);
    assert!(described.await.expect("asked"));
    let row = store.thread(&thread).await.expect("read").expect("a row");
    assert_eq!(row.title.as_deref(), Some("Ours"));
}

#[tokio::test(flavor = "multi_thread")]
async fn no_answer_needed_settles_only_what_was_known() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench.write(None, "Just so you know").await;
    let questions = async || {
        let row = bench.store().thread(&thread).await.expect("read");
        row.expect("a row").questions
    };
    let known = questions().await;
    bench
        .write(Some(&thread.root_id), "But what about this?")
        .await;
    let nothing = Description::default();
    for (settles, waits) in [(known, true), (questions().await, false)] {
        let store = bench.store();
        let described = store.describe(&thread, &otto.id, &nothing, Some(settles));
        assert!(described.await.expect("asked"));
        assert_eq!(bench.is_waiting(&thread).await, waits);
    }
}

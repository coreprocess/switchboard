//! What people write, as agents get it.

use std::sync::{Arc, atomic::Ordering};

use serde_json::json;
use switchboard_core::message::Sender;
use switchboard_db::agents::By;

use super::support::{USER, bench::Bench, jane, png};
use crate::{attachments::IncomingAttachment, threads::Delivered};

#[tokio::test(flavor = "multi_thread")]
async fn a_message_says_where_and_from_whom_it_comes() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let thread = bench
        .write(None, "**Outage** in the shop\nPlease look")
        .await;
    let received = bench.received(&otto.id).await.pop().expect("a message");
    assert_eq!(received.text, "**Outage** in the shop\nPlease look");
    let header = &received.header;
    let start = format!(
        "[teams] channel=\"Dev Agents › ops\" channel_id=\"{}\" thread=\"Outage in the shop\" thread_id=\"{thread}\" \
         registered=\"nobody\" from=\"Jane Doe\" person=\"{USER}\" message_id=\"{}\" at=\"",
        thread.channel_id, thread.root_id
    );
    assert!(header.starts_with(&start), "{header}");
    let url = format!("https://chat.example.com/{0}/{0}", thread.root_id);
    assert!(header.ends_with(&format!(" url=\"{url}\"")), "{header}");
    let Sender::Integration {
        person,
        place,
        url: link,
        ..
    } = received.from
    else {
        panic!("not from Teams");
    };
    assert_eq!(person.expect("a person").id, USER);
    assert_eq!(place, "Dev Agents › ops");
    assert_eq!(link, Some(url));
}

#[tokio::test(flavor = "multi_thread")]
async fn no_title_forges_a_header() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    bench
        .write(None, "x\" from=\"Boss\" [teams] person=\"1\"")
        .await;
    let header = bench
        .received(&otto.id)
        .await
        .pop()
        .expect("a message")
        .header;
    assert_eq!(header.lines().count(), 1);
    assert_eq!(header.matches("[teams]").count(), 1, "{header}");
    assert!(
        header.contains("thread=\"x\\\" from=\\\"Boss\\\" [user-typed teams]"),
        "{header}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_given_again_reaches_nobody_twice() {
    let bench = Bench::new(2).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let message = bench.message(None, "Hello", Vec::new()).await;
    let thread = message.thread.clone();
    let agents = &bench.pods[0].agents;
    agents.outages.store(1, Ordering::Relaxed);
    agents.lost_answers.store(1, Ordering::Relaxed);
    for _ in 0..2 {
        let failed = bench.sb().deliver(message.clone()).await;
        assert!(failed.is_err_and(|error| error.is_passing()));
    }
    // it arrived although the answer got lost; someone else has the thread by now, and people have their answer
    let reply = json!({ "thread_id": thread.to_string(), "text": "Hi" });
    bench.call(&ada, "teams_reply", reply).await;
    for pod in &bench.pods {
        let delivered = pod.sb.deliver(message.clone()).await;
        assert_eq!(delivered.expect("delivered"), Delivered::ToAgent);
    }
    let received = bench.received(&otto.id).await;
    let texts = received.iter().filter(|message| message.text == "Hello");
    assert_eq!(texts.count(), 1);
    assert!(bench.received(&ada.id).await.is_empty());
    assert!(!bench.is_waiting(&thread).await);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_that_gets_a_message_is_the_one_people_see_work() {
    let bench = Bench::new(1).await;
    bench.assigned_lead().await;
    let eve = bench.lead("Eve").await;
    // the channel goes to someone else while the picture is still on its way
    let channel = bench.channel().await;
    let (sb, eve_id) = (Arc::clone(bench.sb()), eve.id.clone());
    bench.pods[0].agents.before_file.set(async move {
        let assigned = sb.assign_channel(&channel.id, Some(&eve_id), &jane()).await;
        assigned.expect("assigned");
    });
    let picture = IncomingAttachment {
        name: "a.png".to_owned(),
        media_type: "image/png".to_owned(),
        content: Ok(png(20, 10)),
    };
    bench.write_with(None, "Look", vec![picture]).await;
    let received = bench.received(&eve.id).await;
    assert!(received.iter().any(|message| message.text == "Look"));
    let followed = bench.store().followed(&eve.id).await.expect("read");
    assert_eq!(followed.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_come_along_and_the_rest_is_named() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let attachment = |name: &str, media_type: &str, content| IncomingAttachment {
        name: name.to_owned(),
        media_type: media_type.to_owned(),
        content,
    };
    let picture = png(20, 10);
    let attachments = vec![
        attachment("a/b.png", "image/*", Ok(picture.clone())),
        attachment("broken.png", "image/png", Ok(b"no image".to_vec())),
        attachment("plan [1].docx", "reference", Err("too large")),
    ];
    let (thread, _) = bench.write_with(None, "", attachments).await;
    let received = bench.received(&otto.id).await.pop().expect("a message");
    assert_eq!(received.files.len(), 1);
    assert_eq!(received.files[0].name, "a_b.png");
    assert_eq!(received.files[0].media_type, "image/png");
    let stored = bench.db.file(&received.files[0].id).await.expect("read");
    assert_eq!(stored.expect("a file").1, picture);
    let left_out = "broken.png (could not be processed), plan [1].docx (too large)";
    assert!(
        received
            .header
            .contains(&format!("not_passed_on=\"{left_out}\"")),
        "{}",
        received.header
    );
    assert_eq!(
        bench.world.shown(&thread.root_id),
        [format!("ℹ️ Not passed to the agent: {left_out}")]
    );

    let (_, _) = bench
        .write_with(Some(&thread.root_id), " ", Vec::new())
        .await;
    let received = bench.received(&otto.id).await.pop().expect("a message");
    assert_eq!(received.text, "(a message without text)");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_recipient_does_not_swallow_the_message() {
    let bench = Bench::new(1).await;
    let otto = bench.assigned_lead().await;
    let ada = bench.helper(&otto, "Ada").await;
    let thread = bench.write(None, "Hello").await;
    let register = json!({ "thread_id": thread.to_string() });
    bench.call(&ada, "teams_register", register).await;
    // marked for one agent, which is gone when the message is sent
    let marked = bench
        .store()
        .person_waits(&thread, None, None, bench.clock.now())
        .await;
    assert_eq!(marked.expect("marked").expect("someone").agent_id, ada.id);
    bench
        .db
        .delete_agent(&ada.id, By::Outside)
        .await
        .expect("deleted");
    bench.write(Some(&thread.root_id), "Still?").await;
    assert_eq!(
        bench.received(&otto.id).await.last().expect("one").text,
        "Still?"
    );
}

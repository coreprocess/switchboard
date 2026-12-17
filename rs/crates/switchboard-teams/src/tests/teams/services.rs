//! The clients of the Bot Framework connector and Microsoft Graph, through the port `ChannelPlatform`.

use std::time::{Duration, Instant};

use serde_json::json;

use super::{
    bench::{TeamsBench, teams_bench},
    server::{GROUP, Planned},
};
use crate::{
    platform::{Author, Fetched, ImageRef, Mention, Outbound, PlatformError, PlatformResult},
    tests::support::{CHANNEL, TEAM, TENANT, channel, world::Reading},
};

/// The bench after Switchboard has seen the team once.
async fn known_team() -> TeamsBench {
    let bench = teams_bench(false).await;
    // unlike card clicks, messages name the team's group
    bench.deliver(&bench.message(None, "Hello")).await;
    bench.bind().await;
    bench
}

fn failed<T: std::fmt::Debug>(result: PlatformResult<T>) -> String {
    match result {
        Err(PlatformError::Failed(text)) => text,
        other => panic!("not failed: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_replies_and_changes_reach_teams() {
    let bench = known_team().await;
    let platform = bench.platform();
    let thread = platform
        .post_thread(&channel(), &Outbound::text("Hello **all**"))
        .await
        .expect("posted");
    let request = bench.server.created().pop().expect("a request");
    assert_eq!(request["isGroup"], true);
    assert_eq!(request["tenantId"], TENANT);
    assert_eq!(request["channelData"]["channel"]["id"], CHANNEL);
    assert_eq!(request["activity"]["textFormat"], "markdown");
    assert!(
        thread.url.contains(&format!("/{}?", thread.root_id)) && thread.url.contains(GROUP),
        "{}",
        thread.url
    );

    let mention = Outbound::Text {
        text: "Please look".to_owned(),
        mentions: vec![Mention {
            id: "29:user".to_owned(),
            name: "Jane Doe".to_owned(),
        }],
    };
    let reply = platform
        .reply(&channel(), &thread.root_id, &mention)
        .await
        .expect("posted");
    let card = json!({ "type": "AdaptiveCard" });
    let card = Outbound::Card(card.as_object().expect("a card").clone());
    platform
        .update(&channel(), &thread.root_id, &reply, &card)
        .await
        .expect("updated");
    assert_eq!(
        bench.world.shown(&thread.root_id),
        ["Hello **all**", r#"[card] {"type":"AdaptiveCard"}"#]
    );
    platform
        .delete(&channel(), &thread.root_id, &reply)
        .await
        .expect("deleted");
    assert_eq!(bench.world.shown(&thread.root_id).len(), 1);

    let gone = platform
        .update(&channel(), &thread.root_id, &reply, &card)
        .await;
    assert!(matches!(gone, Err(PlatformError::MessageGone)), "{gone:?}");
    let calls = bench.server.calls(|call| call.path.starts_with("/v3/"));
    assert!(calls.iter().all(|call| {
        call.authorization.as_deref()
            == Some("Bearer token for https://api.botframework.com/.default")
    }));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_throttled_posts_are_repeated() {
    let bench = known_team().await;
    let platform = bench.platform();
    let text = Outbound::text("x");
    let posts = || bench.server.calls(|call| call.method == "POST").len();

    bench
        .server
        .plan([Planned::status(429), Planned::status(412)]);
    let thread = platform.post_thread(&channel(), &text).await;
    let root_id = thread.expect("posted").root_id;
    assert_eq!(posts(), 3);

    // it may have been posted
    bench.server.plan([Planned::status(502)]);
    let error = failed(platform.reply(&channel(), &root_id, &text).await);
    assert_eq!(error, "Teams: HTTP 502");
    assert_eq!(posts(), 4);
    assert_eq!(bench.world.shown(&root_id).len(), 1);

    bench.server.plan(vec![Planned::status(429); 4]);
    let error = failed(platform.reply(&channel(), &root_id, &text).await);
    assert_eq!(error, "Teams: HTTP 429");
    assert_eq!(posts(), 8, "three retries");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_team_nobody_saw_cannot_be_reached() {
    let bench = teams_bench(false).await;
    let posted = bench
        .platform()
        .post_thread(&channel(), &Outbound::text("x"))
        .await;
    assert!(failed(posted).contains("has not seen this team yet"));
    assert!(bench.server.calls(|_| true).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_are_listed_page_by_page() {
    let bench = known_team().await;
    for number in 0..45 {
        let root = bench.message(None, &format!("Topic {number}"));
        bench.show(&root);
        bench.clock.advance(Duration::from_secs(1));
    }
    let newest = bench.world.threads(CHANNEL)[0][0].id.clone();
    let reply = bench.message(Some(&newest), "A reply");
    bench.show(&reply);

    let mut cursor = None;
    let mut texts = Vec::new();
    let mut pages = 0;
    loop {
        let page = bench
            .platform()
            .list_threads(&channel(), cursor.as_deref())
            .await
            .expect("listed");
        if pages == 0 {
            assert_eq!(page.threads[0].root_id, newest);
            assert_eq!(page.threads[0].reply_count, 1);
            assert!(page.threads[0].last_activity > page.threads[0].root.at);
        }
        texts.extend(page.threads.into_iter().map(|thread| thread.root.text));
        pages += 1;
        cursor = page.cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!((pages, texts.len()), (3, 46));
    assert_eq!(texts[0], "Topic 44");
    assert_eq!(texts[44], "Topic 0");
    assert_eq!(texts[45], "Hello");

    let foreign = bench
        .platform()
        .list_threads(&channel(), Some("aHR0cHM6Ly9leGFtcGxlLmNvbS8"))
        .await;
    assert!(
        matches!(foreign, Err(PlatformError::InvalidCursor)),
        "{foreign:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_long_thread_is_read_from_its_end() {
    let bench = known_team().await;
    let root = bench.message(None, "The root");
    bench.show(&root);
    let root_id = root["id"].as_str().expect("an ID");
    for number in 0..120 {
        bench.clock.advance(Duration::from_secs(1));
        bench.show(&bench.message(Some(root_id), &format!("<p>Reply {number}</p>")));
    }
    let platform = bench.platform();
    let read = platform
        .read_thread(&channel(), root_id, 10)
        .await
        .expect("read");
    assert!(read.truncated);
    let texts: Vec<&str> = read.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts.len(), 10);
    assert_eq!((texts[0], texts[9]), ("Reply 110", "Reply 119"));
    assert!(matches!(&read.messages[0].author, Author::Person { name, .. } if name == "Jane Doe"));

    let whole = platform
        .read_thread(&channel(), root_id, 500)
        .await
        .expect("read");
    assert!(!whole.truncated);
    assert_eq!(whole.messages.len(), 121);
    let summary = platform.thread(&channel(), root_id).await.expect("read");
    assert_eq!(summary.map(|thread| thread.reply_count), Some(120));
    for unknown in ["1", "..", "sesn_1"] {
        let found = platform.thread(&channel(), unknown).await.expect("read");
        assert!(found.is_none(), "{unknown}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn graph_is_asked_again_when_it_is_busy() {
    let bench = known_team().await;
    let platform = bench.platform();
    let reads = || {
        bench
            .server
            .calls(|call| call.path.contains("/graph/"))
            .len()
    };
    let asked = Planned {
        retry_after: Some("1"),
        ..Planned::status(429)
    };
    bench
        .server
        .plan([asked, Planned::status(503), Planned::status(500)]);
    let started = Instant::now();
    assert!(platform.can_read(&channel()).await.expect("read"));
    assert!(started.elapsed() >= Duration::from_secs(1), "as asked");
    assert_eq!(reads(), 4);

    bench.server.plan(vec![Planned::status(503); 4]);
    let error = failed(platform.can_read(&channel()).await);
    assert_eq!(error, "Graph: HTTP 503");
    assert_eq!(reads(), 8, "gives up after three retries");

    bench.world.set_reading(Reading::Denied);
    assert!(!platform.can_read(&channel()).await.expect("read"));
    assert_eq!(reads(), 9, "a refusal is final");
    let denied = platform.list_threads(&channel(), None).await;
    assert!(
        matches!(denied, Err(PlatformError::ReadDenied)),
        "{denied:?}"
    );
    let tokens = bench.server.calls(|call| call.path.contains("/graph/"));
    assert!(tokens.iter().all(|call| {
        call.authorization.as_deref()
            == Some("Bearer token for https://graph.microsoft.com/.default")
    }));
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_in_messages_come_from_the_channel_only() {
    let bench = known_team().await;
    let platform = bench.platform();
    let base = format!("{}graph/teams/{GROUP}/channels", bench.server.url);
    let image = format!("{base}/{CHANNEL}/messages/1/hostedContents/pic/$value");
    let fetched = Fetched {
        data: vec![7; 100],
        media_type: Some("image/png".to_owned()),
    };
    bench
        .world
        .images
        .lock()
        .expect("no poison")
        .insert("pic".to_owned(), fetched.clone());
    let root = bench.message(
        None,
        &format!(r#"<p>See</p><img src="{image}" alt="a.png">"#),
    );
    bench.show(&root);
    let read = platform
        .read_thread(&channel(), root["id"].as_str().expect("an ID"), 10)
        .await
        .expect("read");
    assert_eq!(read.messages[0].text, "See\n\n[image: a.png]");
    let reference = &read.messages[0].images[0];
    let whole = platform.fetch_image(&channel(), reference, 100).await;
    assert_eq!(whole.expect("fetched"), fetched);
    let large = platform.fetch_image(&channel(), reference, 99).await;
    assert!(matches!(large, Err(PlatformError::TooLarge)), "{large:?}");

    let before = bench.server.calls(|_| true).len();
    for outside in [
        format!("{base}/19:other@thread.tacv2/messages/1/hostedContents/pic/$value"),
        "https://example.com/pic.png".to_owned(),
        "no URL".to_owned(),
    ] {
        let image = ImageRef {
            reference: outside,
            name: "x".to_owned(),
        };
        failed(platform.fetch_image(&channel(), &image, 100).await);
    }
    assert_eq!(bench.server.calls(|_| true).len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_teams_group_is_looked_up_once() {
    let bench = teams_bench(false).await;
    // a card click names no group
    let click = bench.click("1", "switchboard.settings.save", json!({}));
    bench.deliver(&click).await;
    let platform = bench.platform();
    let lookups = || {
        bench
            .server
            .calls(|call| call.path.ends_with("thread.tacv2"))
    };
    for _ in 0..2 {
        assert!(platform.can_read(&channel()).await.expect("read"));
    }
    assert_eq!(lookups().len(), 1);
    let team = bench.sb().store.team(TEAM).await.expect("read");
    assert_eq!(team.and_then(|team| team.group_id).as_deref(), Some(GROUP));
}

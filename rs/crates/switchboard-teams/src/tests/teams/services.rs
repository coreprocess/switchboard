//! The clients of the Bot Framework connector and Microsoft Graph, through the port `ChannelPlatform`.

use std::time::{Duration, Instant};

use serde_json::json;

use super::{
    bench::{TeamsBench, id, teams_bench},
    server::{GROUP, Planned},
};
use crate::{
    platform::{
        Author, Fetched, ImageRef, Mention, Outbound, Picture, PlatformError, PlatformResult,
    },
    tests::support::{CHANNEL, TEAM, TENANT, address, world::Reading},
};

/// The bench after Switchboard has seen the team once.
async fn known_team() -> TeamsBench {
    let bench = teams_bench().await;
    bench.installed().await;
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
    let root_id = platform
        .post_thread(&address(CHANNEL), &Outbound::text("Hello **all**"))
        .await
        .expect("posted");
    let request = bench.server.created().pop().expect("a request");
    assert_eq!(request["isGroup"], true);
    assert_eq!(request["tenantId"], TENANT);
    assert_eq!(request["channelData"]["channel"]["id"], CHANNEL);
    assert_eq!(request["activity"]["textFormat"], "markdown");
    let ops = address(CHANNEL);
    let url = platform.message_url(&ops, &root_id, &root_id).await;
    let url = url.expect("a link");
    assert!(
        url.contains(&format!("/{root_id}?")) && url.contains(GROUP),
        "{url}"
    );

    let picture = Picture {
        name: "chart.png".to_owned(),
        media_type: "image/png",
        data: vec![1, 2, 3],
    };
    let mention = Outbound::Text {
        text: "Please look".to_owned(),
        mentions: vec![Mention {
            id: "29:user".to_owned(),
            name: "Jane Doe".to_owned(),
        }],
        pictures: vec![picture.clone()],
    };
    let reply = platform
        .reply(&address(CHANNEL), &root_id, &mention)
        .await
        .expect("posted");
    let post = bench.world.own_posts(|post| post.id == reply).remove(0);
    assert_eq!(post.pictures, [picture]);
    assert_eq!(post.mentions[0].id, "29:user");
    let card = json!({ "type": "AdaptiveCard" });
    let card = Outbound::Card(card.as_object().expect("a card").clone());
    platform
        .update(&address(CHANNEL), &root_id, &reply, &card)
        .await
        .expect("updated");
    assert_eq!(
        bench.world.shown(&root_id),
        ["Hello **all**", r#"[card] {"type":"AdaptiveCard"}"#]
    );
    for (remove, left) in [(false, &["1f440_eyes"][..]), (true, &[])] {
        platform
            .react(&address(CHANNEL), &root_id, &reply, "1f440_eyes", remove)
            .await
            .expect("reacted");
        assert_eq!(bench.world.reactions(&reply), left);
    }
    assert!(bench.world.delete(&reply));
    let gone = platform
        .react(&address(CHANNEL), &root_id, &reply, "like", false)
        .await;
    assert!(matches!(gone, Err(PlatformError::MessageGone)), "{gone:?}");
    let gone = platform
        .update(&address(CHANNEL), &root_id, &reply, &card)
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
    let thread = platform.post_thread(&address(CHANNEL), &text).await;
    let root_id = thread.expect("posted");
    assert_eq!(posts(), 3);

    // it may have been posted
    bench.server.plan([Planned::status(502)]);
    let error = failed(platform.reply(&address(CHANNEL), &root_id, &text).await);
    assert_eq!(error, "Teams: HTTP 502");
    assert_eq!(posts(), 4);
    assert_eq!(bench.world.shown(&root_id).len(), 1);

    bench.server.plan(vec![Planned::status(429); 4]);
    let error = failed(platform.reply(&address(CHANNEL), &root_id, &text).await);
    assert_eq!(error, "Teams: HTTP 429");
    assert_eq!(posts(), 8, "three retries");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_team_nobody_saw_cannot_be_reached() {
    let bench = teams_bench().await;
    let posted = bench
        .platform()
        .post_thread(&address(CHANNEL), &Outbound::text("x"))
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
            .list_threads(&address(CHANNEL), cursor.as_deref())
            .await
            .expect("listed");
        if pages == 0 {
            assert_eq!(page.threads[0].root_id, newest);
            assert!(page.threads[0].last_activity > page.threads[0].root.at);
        }
        texts.extend(page.threads.into_iter().map(|thread| thread.root.text));
        pages += 1;
        cursor = page.cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!((pages, texts.len()), (3, 45));
    assert_eq!(texts[0], "Topic 44");
    assert_eq!(texts[44], "Topic 0");

    let foreign = bench
        .platform()
        .list_threads(&address(CHANNEL), Some("aHR0cHM6Ly9leGFtcGxlLmNvbS8"))
        .await;
    assert_eq!(failed(foreign), "the cursor is not valid");

    bench.world.delete(&newest);
    let page = bench.platform().list_threads(&address(CHANNEL), None).await;
    let page = page.expect("listed");
    assert_eq!(page.gone, [newest]);
    assert_eq!(page.threads.len(), 19);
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
    let channel = address(CHANNEL);
    let read = async |before: Option<&str>, limit| {
        let read = bench
            .platform()
            .read_thread(&channel, root_id, before, limit);
        read.await.expect("read").expect("a thread")
    };
    let latest = read(None, 10).await;
    assert!(latest.has_earlier);
    let texts: Vec<&str> = latest.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts.len(), 10);
    assert_eq!((texts[0], texts[9]), ("Reply 110", "Reply 119"));
    assert!(
        matches!(&latest.messages[0].author, Author::Person { name, .. } if name == "Jane Doe")
    );
    let earlier = read(Some(&latest.messages[0].message_id), 109).await;
    assert!(earlier.has_earlier);
    assert_eq!(earlier.messages[0].text, "Reply 1");
    let earliest = read(Some(&earlier.messages[0].message_id), 10).await;
    assert!(!earliest.has_earlier);
    let texts: Vec<&str> = earliest.messages.iter().map(|m| m.text.as_str()).collect();
    assert_eq!(texts, ["The root", "Reply 0"]);

    let whole = read(None, 500).await;
    assert!(!whole.has_earlier);
    assert_eq!(whole.messages.len(), 121);
    for unknown in ["1", "..", "card_1"] {
        let found = bench
            .platform()
            .read_thread(&channel, unknown, None, 10)
            .await;
        assert!(found.expect("read").is_none(), "{unknown}");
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
    assert!(platform.can_read(&address(CHANNEL)).await.expect("read"));
    assert!(started.elapsed() >= Duration::from_secs(1), "as asked");
    assert_eq!(reads(), 4);

    bench.server.plan(vec![Planned::status(503); 4]);
    let error = failed(platform.can_read(&address(CHANNEL)).await);
    assert_eq!(error, "Graph: HTTP 503");
    assert_eq!(reads(), 8, "gives up after three retries");

    bench.world.set_reading(Reading::Denied);
    assert!(!platform.can_read(&address(CHANNEL)).await.expect("read"));
    assert_eq!(reads(), 9, "a refusal is final");
    let denied = platform.list_threads(&address(CHANNEL), None).await;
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
        .read_thread(&address(CHANNEL), id(&root), None, 10)
        .await
        .expect("read")
        .expect("a thread");
    assert_eq!(read.messages[0].text, "See\n\n[image: a.png]");
    let reference = &read.messages[0].images[0];
    let whole = platform
        .fetch_image(&address(CHANNEL), reference, 100)
        .await;
    assert_eq!(whole.expect("fetched"), fetched);
    let large = platform.fetch_image(&address(CHANNEL), reference, 99).await;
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
        failed(platform.fetch_image(&address(CHANNEL), &image, 100).await);
    }
    assert_eq!(bench.server.calls(|_| true).len(), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_teams_group_is_looked_up_once() {
    let bench = teams_bench().await;
    // a card click names no group
    bench.deliver(&bench.click("1", "x", json!({}))).await;
    let platform = bench.platform();
    let lookups = || {
        bench
            .server
            .calls(|call| call.path.ends_with("thread.tacv2"))
    };
    for _ in 0..2 {
        assert!(platform.can_read(&address(CHANNEL)).await.expect("read"));
    }
    assert_eq!(lookups().len(), 1);
    let team = bench.sb().store.team(TEAM).await.expect("read");
    assert_eq!(team.and_then(|team| team.group_id).as_deref(), Some(GROUP));
}

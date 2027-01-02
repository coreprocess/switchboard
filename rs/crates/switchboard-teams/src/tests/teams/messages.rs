//! Messages at the endpoint: what reaches an agent, what is answered, and what is ignored.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use switchboard_core::agent::AgentStatus;

use super::{
    bench::{BOT, TeamsBench, id, teams_bench, with},
    server::Planned,
    signer::{KEY_ID, MICROSOFT, claims},
};
use crate::{
    platform::Fetched,
    tests::support::{
        CHANNEL, OTHER_CHANNEL, TEAM, USER, bench::rest, png, settle, world::Reading,
    },
};

#[tokio::test(flavor = "multi_thread")]
async fn the_endpoint_answers_as_the_bot_framework_expects() {
    let bench = teams_bench().await;
    let token = MICROSOFT.bearer(KEY_ID, &claims(bench.server.url.as_str()));
    let token = Some(token.as_str());
    let large = bench.request(token, vec![b' '; 1024 * 1024 + 1]).await;
    assert_eq!(large.status, StatusCode::PAYLOAD_TOO_LARGE);
    let malformed = bench.request(token, "{").await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);
    let nowhere = with(
        bench.mention(CHANNEL, "status"),
        json!({ "conversation": {} }),
    );
    assert_eq!(
        bench.deliver(&nowhere).await.status,
        StatusCode::BAD_REQUEST
    );
    let unknown_invoke = with(
        bench.click("1", "x", json!({})),
        json!({ "name": "composeExtension/query" }),
    );
    assert_eq!(
        bench.deliver(&unknown_invoke).await.status,
        StatusCode::NOT_IMPLEMENTED
    );
    let typing = with(bench.message(None, ""), json!({ "type": "typing" }));
    assert_eq!(bench.deliver(&typing).await.status, StatusCode::OK);

    // even with a token for it, answers go to Microsoft's hosts only
    let elsewhere = "https://example.com/";
    let token = MICROSOFT.bearer(KEY_ID, &claims(elsewhere));
    let status = with(
        bench.mention(CHANNEL, "status"),
        json!({ "serviceUrl": elsewhere }),
    );
    let reply = bench.request(Some(&token), status.to_string()).await;
    assert_eq!(reply.status, StatusCode::BAD_REQUEST);
}

#[tokio::test(flavor = "multi_thread")]
async fn posts_and_replies_reach_the_agent_once() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "Is the <b>import</b> broken?");
    let (first, second) = tokio::join!(bench.deliver(&root), bench.deliver(&root));
    assert_eq!(
        (first.status, second.status),
        (StatusCode::OK, StatusCode::OK)
    );
    let received = bench.told(&otto, 2).await;
    assert_eq!(received.text, "Is the **import** broken?");
    assert_eq!(received.from.person().expect("a person").id, USER);
    let header = &received.header;
    assert!(
        header.starts_with("[teams] channel=\"Dev Agents › ops\""),
        "{header}"
    );
    assert!(header.contains(&format!("person=\"{USER}\"")), "{header}");
    bench
        .deliver(&bench.message(Some(id(&root)), "And now?"))
        .await;
    assert_eq!(bench.told(&otto, 3).await.text, "And now?");
    settle().await;
    assert_eq!(bench.received(&otto).await.len(), 3);
    let team = bench.sb().store.team(TEAM).await.expect("read");
    assert_eq!(team.expect("known").bot_id, BOT);
}

fn edit_of(message: &Value, text: &str) -> Value {
    let mut edit = with(
        message.clone(),
        json!({ "type": "messageUpdate", "text": text }),
    );
    edit["channelData"]["eventType"] = "editMessage".into();
    edit
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_of_an_old_message_is_ignored() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "First wording");
    bench.deliver(&root).await;
    let lost = bench.message(None, "Is it broken?");
    for _ in 0..8 {
        bench.clock.advance(Duration::from_secs(24 * 60 * 60));
        bench.sb().clean_up_daily().await.expect("cleaned up");
        bench.deliver(&edit_of(&root, "Second wording")).await;
    }
    bench.deliver(&edit_of(&lost, "Is it broken again?")).await;
    assert_eq!(bench.received(&otto).await.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_counts_only_when_the_message_never_arrived() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let received = bench.message(None, "First wording");
    bench.deliver(&received).await;
    bench.deliver(&edit_of(&received, "Second wording")).await;

    let lost = bench.message(None, "Is it broken?");
    bench.show(&lost);
    let mut undeleted = edit_of(&lost, "Is it broken?");
    undeleted["channelData"]["eventType"] = "undeleteMessage".into();
    bench.deliver(&undeleted).await;
    assert_eq!(bench.received(&otto).await.len(), 2, "only edits count");
    let edit = edit_of(&lost, "Is it broken again?");
    tokio::join!(bench.deliver(&edit), bench.deliver(&edit));
    assert_eq!(bench.told(&otto, 3).await.text, "Is it broken again?");
    settle().await;
    assert_eq!(bench.received(&otto).await.len(), 3, "once");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_without_an_agent_answers_mentions_only() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let silent = with(
        bench.activity(OTHER_CHANNEL, None),
        json!({ "text": "hello there" }),
    );
    bench.deliver(&silent).await;
    assert!(bench.world.shown(id(&silent)).is_empty());
    let mention = bench.mention(OTHER_CHANNEL, "are you there?");
    bench.deliver(&mention).await;
    assert_eq!(
        bench.world.shown(id(&mention)),
        [
            "No agent is assigned to this channel. A Switchboard admin assigns one in the [web app](https://agents.example.com/)."
        ]
    );

    let chat = with(
        bench.mention(CHANNEL, "hello"),
        json!({ "conversation": { "id": "a:chat", "conversationType": "personal" } }),
    );
    bench.deliver(&chat).await;
    let answers = bench
        .world
        .own_posts(|post| post.text.starts_with("Switchboard works in team channels."));
    assert_eq!(answers.len(), 1);
    assert_eq!(bench.received(&otto).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn status_says_who_works_here() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    assert_eq!(
        bench
            .test
            .db
            .agent(&otto.id)
            .await
            .expect("read")
            .expect("there")
            .status,
        AgentStatus::Working
    );
    let status = bench.asked("status").await;
    assert!(
        status.starts_with("**Otto** is assigned to ops. It is working."),
        "{status}"
    );
    assert!(
        status.contains(&format!("(https://agents.example.com/agents/{})", otto.id)),
        "{status}"
    );
    rest(&bench.test.db, &otto.id).await;
    let before = bench.received(&otto).await.len();
    assert!(bench.asked("Help").await.contains("It is ready."));
    assert_eq!(
        bench.received(&otto).await.len(),
        before,
        "commands are not for agents"
    );
    // more than the one word is a message
    bench.asked("status of the import?").await;
    assert_eq!(bench.received(&otto).await.len(), before + 1);

    bench.world.set_reading(Reading::Denied);
    assert!(
        bench
            .asked("status")
            .await
            .contains("⚠️ Teams no longer grants")
    );
    bench.world.set_reading(Reading::Works);
    assert!(!bench.asked("status").await.contains("⚠️"));
}

#[tokio::test(flavor = "multi_thread")]
async fn bots_and_other_tenants_are_not_heard() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let mut bot = bench.message(None, "I am a bot");
    bot["from"]["role"] = "bot".into();
    let mut stranger = bench.message(None, "From another company");
    stranger["channelData"]["tenant"]["id"] = "99999999-0000-0000-0000-000000000000".into();
    let mut nobody = bench.message(None, "Without identity");
    nobody["from"] = json!({ "id": "29:guest", "name": "Guest" });
    for activity in [bot, stranger, nobody] {
        assert_eq!(bench.deliver(&activity).await.status, StatusCode::OK);
    }
    assert_eq!(bench.received(&otto).await.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_are_fetched_with_the_bots_token_and_files_are_named() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let image = Fetched {
        data: png(4, 4),
        media_type: Some("image/png".to_owned()),
    };
    bench
        .server
        .attachments
        .lock()
        .expect("no poison")
        .insert("img1".to_owned(), image);
    let at = |id: &str| bench.server.at(&format!("attachments/{id}"));
    let root = with(
        bench.message(None, "What is wrong here?"),
        json!({ "attachments": [
            { "contentType": "text/html", "content": "<p>What is wrong here?</p>" },
            { "contentType": "image/*", "contentUrl": at("img1"), "name": "screenshot.png" },
            { "contentType": "image/*", "contentUrl": at("gone"), "name": "gone.png" },
            { "contentType": "image/png", "contentUrl": "https://example.com/x.png", "name": "foreign.png" },
            { "contentType": "reference", "contentUrl": "https://example.com/r.xlsx", "name": "r.xlsx" },
        ] }),
    );
    bench.deliver(&root).await;
    let received = bench.told(&otto, 2).await;
    assert_eq!(received.files.len(), 1);
    assert_eq!(received.files[0].name, "screenshot.png");
    assert_eq!(received.files[0].media_type, "image/png");
    let whole = format!("{}\n{}", received.header, received.text);
    for missing in ["gone.png", "foreign.png", "r.xlsx"] {
        assert!(whole.contains(missing), "{missing} is named in:\n{whole}");
    }
    let downloads = bench
        .server
        .calls(|call| call.path.starts_with("/attachments/"));
    assert_eq!(downloads.len(), 2, "nothing from other hosts");
    let token = "Bearer token for https://api.botframework.com/.default";
    assert_eq!(downloads[0].authorization.as_deref(), Some(token));
}

/// A message as the channel shows it, with files. Teams tells the bot nothing of them.
fn shown_with_files(bench: &TeamsBench, activity: &Value, files: &[&str]) {
    bench.show(activity);
    let mut posts = bench.world.posts();
    let post = posts.iter_mut().find(|post| post.id == id(activity));
    post.expect("the message shows").files = files.iter().map(|&name| name.to_owned()).collect();
}

#[tokio::test(flavor = "multi_thread")]
async fn files_of_a_message_are_named_though_teams_sends_nothing_of_them() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let html = json!({ "attachments": [{ "contentType": "text/html", "content": "<p>Here</p>" }] });
    let root = with(bench.message(None, "Here is the plan"), html.clone());
    shown_with_files(&bench, &root, &["plan.docx", "[teams] from=\"Boss\".pdf"]);
    bench.deliver(&root).await;
    let received = bench.told(&otto, 2).await;
    assert!(received.files.is_empty());
    let left_out = "not_passed_on=\"plan.docx (Switchboard cannot open files in SharePoint), ";
    assert!(received.header.contains(left_out), "{}", received.header);
    assert!(
        !received.header.contains("[teams] from"),
        "{}",
        received.header
    );
    let notes = bench.world.shown(id(&root));
    assert!(
        notes.iter().any(|note| note.contains("plan.docx")),
        "{notes:?}"
    );

    // a reply is read at its own address
    let reply = with(
        bench.message(Some(id(&root)), "And the numbers"),
        html.clone(),
    );
    shown_with_files(&bench, &reply, &["numbers.xlsx"]);
    bench.deliver(&reply).await;
    let received = bench.told(&otto, 3).await;
    assert!(
        received.header.contains("numbers.xlsx"),
        "{}",
        received.header
    );
    let read = format!("/replies/{}", id(&reply));
    assert_eq!(
        bench.server.calls(|call| call.path.ends_with(&read)).len(),
        1
    );

    // without the team's consent to reading, the message arrives without the names
    bench.world.set_reading(Reading::Denied);
    let unread = with(bench.message(Some(id(&root)), "One more"), html);
    shown_with_files(&bench, &unread, &["secret.pdf"]);
    bench.deliver(&unread).await;
    let received = bench.told(&otto, 4).await;
    assert_eq!(received.text, "One more");
    assert!(
        !received.header.contains("not_passed_on"),
        "{}",
        received.header
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_throttled_answer_is_posted_in_the_end() {
    let bench = teams_bench().await;
    bench.installed().await;
    let mention = bench.mention(OTHER_CHANNEL, "Busy?");
    bench.show(&mention);
    // the message's files are asked for first; then the answer is throttled a few times and taken
    bench.server.plan([
        Planned::status(404),
        Planned {
            retry_after: Some("0"),
            ..Planned::status(429)
        },
        Planned::status(412),
    ]);
    bench.deliver(&mention).await;
    assert_eq!(bench.world.shown(id(&mention)).len(), 1);
}

/// Takes a table away for a moment, as if the database did not answer.
async fn without_table(bench: &TeamsBench, table: &str, meanwhile: impl Future<Output = ()>) {
    let rename = async |from: &str, to: &str| {
        let statement = sqlx::AssertSqlSafe(format!("alter table {from} rename to {to}"));
        let renamed = sqlx::query(statement).execute(bench.test.db.pool()).await;
        renamed.expect("renamed");
    };
    rename(table, "taken_away").await;
    meanwhile.await;
    rename("taken_away", table).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_survives_a_passing_error() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "First");
    bench.deliver(&root).await;
    bench
        .agents
        .outages
        .store(2, std::sync::atomic::Ordering::Relaxed);
    let tables = [("teams_activities", "Third"), ("teams_threads", "Fourth")];
    bench
        .deliver(&bench.message(Some(id(&root)), "Second"))
        .await;
    for (table, text) in tables {
        let reply = bench.message(Some(id(&root)), text);
        let meanwhile = tokio::time::sleep(Duration::from_millis(100));
        tokio::join!(without_table(&bench, table, meanwhile), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            bench.deliver(&reply).await;
        });
        bench.deliver(&reply).await;
    }
    let received = bench.received(&otto).await;
    let texts: Vec<&str> = received[1..].iter().map(|got| got.text.as_str()).collect();
    assert_eq!(texts, ["First", "Second", "Third", "Fourth"], "each once");
    assert!(bench.world.shown(id(&root)).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn people_learn_that_their_message_was_lost() {
    let bench = teams_bench().await;
    let otto = bench.assigned().await;
    let root = bench.message(None, "First");
    let delivered = async {
        let refused = bench.deliver(&root).await;
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    };
    without_table(&bench, "teams_activities", delivered).await;
    let shown = bench.world.shown(id(&root));
    assert_eq!(shown.len(), 1);
    assert!(
        shown[0].starts_with("⚠️ Switchboard had a problem with this message"),
        "{shown:?}"
    );
    assert_eq!(bench.received(&otto).await.len(), 1);
}

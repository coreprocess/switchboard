//! Activities at the endpoint: what reaches an agent, what is answered, and what is ignored.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use switchboard_core::content::ContentBlock;

use super::{
    bench::{BOT, TeamsBench, ada, first_action_data, teams_bench, with},
    server::Planned,
    signer::{KEY_ID, MICROSOFT, claims},
};
use crate::{
    platform::Fetched,
    tests::{
        assert_matches,
        attachments::png,
        support::{CHANNEL, TEAM, USER, agent::Turn, eventually, settle},
    },
};

const ELSEWHERE: &str = "19:elsewhere@thread.tacv2";

fn id(activity: &Value) -> &str {
    activity["id"].as_str().expect("an ID")
}

async fn bound() -> TeamsBench {
    let bench = teams_bench(true).await;
    bench.bind().await;
    bench
}

fn first_text(bench: &TeamsBench) -> String {
    let session_id = bench.sessions.ids().pop().expect("a session");
    bench.sessions.inspect(&session_id, |stored| {
        let text = stored.created_with.first_message.first();
        let text = text.and_then(ContentBlock::as_text);
        text.unwrap_or_default().to_owned()
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_endpoint_answers_as_the_bot_framework_expects() {
    let bench = teams_bench(false).await;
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
async fn a_thread_is_a_conversation_with_an_agent() {
    let bench = bound().await;
    let root = bench.message(None, "Is the <b>import</b> broken?");
    assert_eq!(bench.deliver(&root).await.status, StatusCode::OK);
    bench
        .shows(id(&root), "Echo: Is the **import** broken?")
        .await;
    assert_matches(
        &first_text(&bench),
        &format!(r#"^\[teams\] from="Jane Doe" aad={USER} at=.*\nIs the \*\*import\*\* broken\?$"#),
    );
    let reply = bench.message(Some(id(&root)), "And now?");
    bench.deliver(&reply).await;
    bench.shows(id(&root), "Echo: And now?").await;
    assert_eq!(bench.sessions.count(), 1);
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_activity_delivered_twice_counts_once() {
    let bench = bound().await;
    let root = bench.message(None, "Once please");
    tokio::join!(bench.deliver(&root), bench.deliver(&root));
    bench.shows(id(&root), "Echo: Once please").await;
    settle().await;
    let session_id = bench.sessions.ids().pop().expect("a session");
    assert_eq!(bench.sessions.count(), 1);
    assert_eq!(bench.sessions.received(&session_id).len(), 1);
    bench.teams.stop().await;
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
    let bench = bound().await;
    let root = bench.message(None, "First wording");
    bench.deliver(&root).await;
    bench.shows(id(&root), "Echo: First wording").await;
    let lost = bench.message(None, "Is it broken?");
    for _ in 0..8 {
        bench.clock.advance(Duration::from_secs(24 * 60 * 60));
        bench.sb().clean_up().await;
        bench.deliver(&edit_of(&root, "Second wording")).await;
    }
    bench.deliver(&edit_of(&lost, "Is it broken again?")).await;
    settle().await;
    assert_eq!(bench.sessions.count(), 1);
    let session_id = bench.sessions.ids().remove(0);
    assert_eq!(bench.sessions.received(&session_id).len(), 1);
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_counts_only_when_the_message_never_arrived() {
    let bench = bound().await;
    let received = bench.message(None, "First wording");
    bench.deliver(&received).await;
    bench.shows(id(&received), "Echo: First wording").await;
    bench.deliver(&edit_of(&received, "Second wording")).await;

    let lost = bench.message(None, "Is it broken?");
    bench.show(&lost);
    let mut undeleted = edit_of(&lost, "Is it broken?");
    undeleted["channelData"]["eventType"] = "undeleteMessage".into();
    bench.deliver(&undeleted).await;
    assert_eq!(bench.sessions.count(), 1, "only edits count");
    let edit = edit_of(&lost, "Is it broken again?");
    tokio::join!(bench.deliver(&edit), bench.deliver(&edit));
    bench.shows(id(&lost), "Echo: Is it broken again?").await;
    settle().await;
    assert_eq!(bench.sessions.count(), 2, "one session for two deliveries");
    assert_matches(&first_text(&bench), r"\nIs it broken again\?$");
    let first = bench.sessions.ids().remove(0);
    assert_eq!(
        bench.sessions.received(&first).len(),
        1,
        "the session is not told about the edit"
    );
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_channel_that_is_not_set_up_gets_a_note_for_a_mention_only() {
    let bench = bound().await;
    let mut silent = bench.message(None, "hello there");
    silent["conversation"]["id"] = format!("{ELSEWHERE};messageid={}", id(&silent)).into();
    silent["channelData"]["channel"]["id"] = ELSEWHERE.into();
    bench.deliver(&silent).await;
    assert!(bench.world.shown(id(&silent)).is_empty());
    let mention = bench.mention(ELSEWHERE, "are you there?");
    bench.deliver(&mention).await;
    assert_matches(
        &bench.world.shown(id(&mention)).concat(),
        "not set up in this channel",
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
    assert_eq!(bench.sessions.count(), 0);
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn bots_and_other_tenants_are_not_heard() {
    let bench = bound().await;
    let mut bot = bench.message(None, "I am a bot");
    bot["from"]["role"] = "bot".into();
    let mut stranger = bench.message(None, "From another company");
    stranger["channelData"]["tenant"]["id"] = "99999999-0000-0000-0000-000000000000".into();
    let mut nobody = bench.message(None, "Without identity");
    nobody["from"] = json!({ "id": "29:guest", "name": "Guest" });
    for activity in [bot, stranger, nobody] {
        assert_eq!(bench.deliver(&activity).await.status, StatusCode::OK);
    }
    settle().await;
    assert_eq!(bench.sessions.count(), 0);
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pictures_are_fetched_with_the_bots_token_and_files_are_named() {
    let bench = bound().await;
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
    bench.shows(id(&root), "Echo:").await;
    let session_id = bench.sessions.ids().pop().expect("a session");
    let images = bench.sessions.inspect(&session_id, |stored| {
        let blocks = stored.created_with.first_message.iter();
        blocks
            .filter(|block| matches!(block, ContentBlock::Image { .. }))
            .count()
    });
    assert_eq!(images, 1);
    let first = first_text(&bench);
    assert_matches(
        &first,
        r"\[attachment not supported\] name=r\.xlsx type=file",
    );
    for missing in ["gone.png", "foreign.png"] {
        assert!(first.contains(missing), "{missing} is named in:\n{first}");
    }
    bench.shows(id(&root), "ℹ️ Not passed to the agent:").await;
    let downloads = bench
        .server
        .calls(|call| call.path.starts_with("/attachments/"));
    assert_eq!(downloads.len(), 2, "nothing from other hosts");
    let token = "Bearer token for https://api.botframework.com/.default";
    assert_eq!(downloads[0].authorization.as_deref(), Some(token));
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agents_card_takes_the_first_click() {
    let bench = bound().await;
    bench.sessions.script(|turn: Turn| async move {
        if turn.text().contains("[switchboard:card]") {
            return turn.say("Restarting.");
        }
        let card = json!({
            "type": "AdaptiveCard",
            "version": "1.5",
            "body": [{ "type": "TextBlock", "text": "Restart it?" }],
            "actions": [{ "type": "Action.Execute", "title": "Yes", "verb": "restart" }],
        });
        let answer = turn.call("show_card", json!({ "card": card })).await;
        assert!(!answer.is_error, "{answer:?}");
    });
    let root = bench.message(None, "Restart the service");
    bench.deliver(&root).await;
    bench.shows(id(&root), "Restart it?").await;
    let post = bench.world.own_posts(|post| post.card.is_some()).remove(0);
    let data = first_action_data(&post);

    let mut refresh = bench.click(id(&root), "restart", data.clone());
    refresh["value"]["trigger"] = "automatic".into();
    let refreshed = bench.deliver(&refresh).await;
    assert_eq!(refreshed.shown(), "Only a click counts.");
    let mut elsewhere = bench.click(id(&root), "restart", data.clone());
    elsewhere["conversation"]["id"] = format!("{ELSEWHERE};messageid={}", id(&root)).into();
    elsewhere["channelData"]["channel"]["id"] = ELSEWHERE.into();
    let refused = bench.deliver(&elsewhere).await;
    assert_eq!(
        refused.body["type"],
        "application/vnd.microsoft.activity.message"
    );

    let click = bench.click(id(&root), "restart", data.clone());
    let clicked = bench.deliver(&click).await;
    assert_eq!(clicked.status, StatusCode::OK);
    assert_eq!(clicked.body["statusCode"], 200);
    assert_eq!(
        clicked.body["type"],
        "application/vnd.microsoft.card.adaptive"
    );
    assert!(clicked.shown().contains("Jane Doe"), "{clicked:?}");
    bench.shows(id(&root), "Restarting.").await;

    let again = with(
        bench.click(id(&root), "restart", data),
        json!({ "from": ada() }),
    );
    let again = bench.deliver(&again).await;
    assert!(!again.shown().contains("Ada Admin"), "{again:?}");
    let session_id = bench.sessions.ids().pop().expect("a session");
    let clicks = bench.sessions.received(&session_id);
    let clicks = clicks
        .iter()
        .filter(|text| text.contains("[switchboard:card]"));
    assert_eq!(clicks.count(), 1);
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn people_confirm_a_tool_with_a_click() {
    let bench = bound().await;
    bench.sessions.script(|turn: Turn| async move {
        let decision = turn
            .confirm("bash", json!({ "command": "rm -rf /tmp/x" }))
            .await;
        turn.say(format!("{decision:?}"));
    });
    let root = bench.message(None, "Delete the temp files");
    bench.deliver(&root).await;
    bench.shows(id(&root), "The agent asks to use a tool").await;
    let post = bench.world.own_posts(|post| post.card.is_some()).remove(0);
    let data = first_action_data(&post);
    let allow = with(
        bench.click(id(&root), "switchboard.allow", data.clone()),
        json!({ "from": ada() }),
    );
    let allowed = bench.deliver(&allow).await;
    assert!(allowed.shown().contains("Approved by Ada Admin"));
    bench.shows(id(&root), "Allow").await;
    let late = bench
        .deliver(&bench.click(id(&root), "switchboard.deny", data))
        .await;
    assert!(
        late.shown().contains("Approved by Ada Admin"),
        "decided once: {late:?}"
    );
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clicks_of_another_shape_are_answered_politely() {
    let bench = bound().await;
    let cases = [
        (json!({ "action": { "data": {} } }), "Unknown action."),
        (json!("x"), "Unknown action."),
        (
            json!({ "action": { "verb": "go", "data": {} } }),
            "Unknown card (go).",
        ),
        (
            json!({ "action": { "verb": "go", "data": { "switchboard_card": "../x" } } }),
            "Unknown card (go).",
        ),
        (
            json!({ "action": { "verb": "switchboard.settings.save",
                "data": { "switchboard_settings": ELSEWHERE } } }),
            "This card belongs to another channel.",
        ),
    ];
    for (value, expected) in cases {
        let click = with(
            bench.click("1", "x", json!({})),
            json!({ "value": value.clone() }),
        );
        let reply = bench.deliver(&click).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.shown(), expected, "{value}");
    }
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_from_before_the_binding_is_read_from_teams() {
    let bench = teams_bench(true).await;
    let old = bench.message(None, "Old <i>question</i>");
    bench.show(&old);
    bench.bind().await;
    let reply = bench.message(Some(id(&old)), "The reply being delivered");
    bench.deliver(&reply).await;
    eventually("a session", async || bench.sessions.count() == 1).await;
    let first = first_text(&bench);
    assert_matches(
        &first,
        r"^\[switchboard:continuation\] previous_session=none reason=first_session at=",
    );
    assert_matches(
        &first,
        r#"person "Jane Doe" \(aad \S+\) wrote:\n {4}Old _question_"#,
    );
    assert_eq!(first.matches("The reply being delivered").count(), 1);
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_throttled_answer_is_posted_in_the_end() {
    let bench = bound().await;
    let root = bench.message(None, "Busy?");
    bench.show(&root);
    // throttled a few times, then taken
    bench.server.plan([
        Planned {
            retry_after: Some("0"),
            ..Planned::status(429)
        },
        Planned::status(412),
    ]);
    bench.deliver(&root).await;
    bench.shows(id(&root), "Echo: Busy?").await;
    let team = bench.sb().store.team(TEAM).await;
    let team = team.expect("read").expect("known");
    assert_eq!(team.bot_id, BOT);
    bench.teams.stop().await;
}

/// Takes a table away for a moment, as if the database did not answer.
async fn without_table(bench: &TeamsBench, table: &str, meanwhile: impl Future<Output = ()>) {
    let rename = async |from: &str, to: &str| {
        let statement = sqlx::AssertSqlSafe(format!("alter table {from} rename to {to}"));
        let renamed = sqlx::query(statement).execute(bench.sb().store.pool());
        renamed.await.expect("renamed");
    };
    rename(table, "taken_away").await;
    meanwhile.await;
    rename("taken_away", table).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_survives_a_passing_error() {
    let bench = bound().await;
    let root = bench.message(None, "First");
    bench.deliver(&root).await;
    bench.shows(id(&root), "Echo: First").await;
    let session_id = bench.sessions.ids().remove(0);

    bench.sessions.fail_sends(3);
    bench
        .deliver(&bench.message(Some(id(&root)), "Second"))
        .await;
    bench.shows(id(&root), "Echo: Second").await;

    for (table, text) in [("teams_seen", "Third"), ("teams_bindings", "Fourth")] {
        let reply = bench.message(Some(id(&root)), text);
        let meanwhile = tokio::time::sleep(Duration::from_millis(100));
        tokio::join!(without_table(&bench, table, meanwhile), async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            bench.deliver(&reply).await;
        });
        bench.deliver(&reply).await;
        bench.shows(id(&root), &format!("Echo: {text}")).await;
    }
    settle().await;
    assert_eq!(bench.sessions.received(&session_id).len(), 4, "each once");
    assert_eq!(bench.sessions.count(), 1);
    let shown = bench.world.shown(id(&root)).join("\n");
    assert!(!shown.contains("⚠️"), "{shown}");
    bench.teams.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn people_learn_that_their_message_was_lost() {
    const PROBLEM: &str = "⚠️ Switchboard had a problem with this message";
    let bench = bound().await;
    let root = bench.message(None, "First");
    bench.deliver(&root).await;
    bench.shows(id(&root), "Echo: First").await;
    let session_id = bench.sessions.ids().remove(0);
    let told = || {
        let shown = bench.world.shown(id(&root));
        shown
            .iter()
            .filter(|text| text.starts_with(PROBLEM))
            .count()
    };

    let reply = bench.message(Some(id(&root)), "Second");
    let delivered = async {
        assert_eq!(bench.deliver(&reply).await.status, StatusCode::OK);
    };
    without_table(&bench, "teams_seen", delivered).await;
    assert_eq!(told(), 1, "the database did not answer");

    bench.sessions.refuse(&session_id);
    bench
        .deliver(&bench.message(Some(id(&root)), "Third"))
        .await;
    assert_eq!(told(), 2, "the session took nothing");
    assert_eq!(bench.sessions.received(&session_id).len(), 1);
    bench.teams.stop().await;
}

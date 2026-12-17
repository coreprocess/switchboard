//! Archiving, retention, and what is left afterwards.

use std::time::Duration;

use switchboard_core::event::{EventBody, SessionError, SessionErrorKind};

use super::{
    assert_matches,
    support::{
        CHANNEL,
        agent::Turn,
        bench::{Bench, Options, Said, bench},
        eventually, settle,
    },
};
use crate::{attachments::IncomingAttachment, store::sessions::SessionState};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

/// Only sessions are followed: the cleanup runs when the test says so.
async fn manual() -> Bench {
    bench(Options {
        running: false,
        ..Options::default()
    })
    .await
}

async fn rows(bench: &Bench, table: &str) -> i64 {
    let query = format!("select count(*) from {table}");
    let (count,): (i64,) = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .fetch_one(bench.sb().store.pool())
        .await
        .expect("read");
    count
}

#[tokio::test(flavor = "multi_thread")]
async fn inactive_conversations_are_archived_and_then_forgotten() {
    let bench = manual().await;
    let root = bench
        .say_to(
            0,
            Said {
                attachments: vec![IncomingAttachment {
                    name: "pic.png".to_owned(),
                    media_type: "image/png".to_owned(),
                    content: Ok(super::attachments::png(2, 2)),
                }],
                ..Said::new("Remember this")
            },
        )
        .await;
    bench.shows(&root, "Echo: Remember this").await;
    bench.rests(&root).await;
    let session_id = bench.owner(&root).await;
    let shown = bench.world.shown(&root);

    bench.advance(31 * DAY);
    bench.sb().clean_up().await;
    let entry = bench
        .sb()
        .store
        .session_entry(&session_id)
        .await
        .expect("read");
    assert_eq!(entry.expect("there").state, SessionState::Archived);
    assert!(
        bench
            .sessions
            .inspect(&session_id, |stored| stored.session.archived_at.is_some())
    );
    settle().await;
    assert_eq!(bench.world.shown(&root), shown, "old threads stay quiet");

    bench.reply(&root, "Back again").await;
    bench.shows(&root, "Echo: Back again").await;
    bench.rests(&root).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        &format!(r"^\[switchboard:continuation\] previous_session={session_id} reason=archived"),
    );
    assert_matches(
        &first,
        &format!(r"agent \(session {session_id}\) answered:\n {{4}}Echo: Remember this"),
    );
    assert!(first.contains(&format!("session {session_id} ended: archived")));

    assert!(!bench.sessions.files().is_empty());
    bench.advance(91 * DAY);
    bench.sb().clean_up().await;
    for table in [
        "teams_conversations",
        "teams_sessions",
        "teams_posts",
        "teams_cards",
        "teams_files",
        "teams_tool_calls",
    ] {
        assert_eq!(rows(&bench, table).await, 0, "{table}");
    }
    assert_eq!(bench.sessions.deleted().len(), 2);
    assert!(bench.sessions.files().is_empty());

    bench.reply(&root, "Hello after a long time").await;
    bench.created(3).await;
    let first = bench.latest_first_text();
    assert_matches(
        &first,
        r"^\[switchboard:continuation\] previous_session=none reason=first_session",
    );
    // without the augmentation, Switchboard's answers are plain app messages
    assert_matches(
        &first,
        r#"app "Switchboard" wrote:\n {4}Echo: Remember this"#,
    );
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_session_is_stopped_before_it_is_deleted() {
    let bench = manual().await;
    bench
        .sessions
        .script(async |_: Turn| std::future::pending::<()>().await);
    let root = bench.say("never ends").await;
    let session_id = bench.owner(&root).await;
    bench.advance(91 * DAY);
    bench.sb().clean_up().await;
    eventually("interrupted and archived", async || {
        bench
            .sessions
            .inspect(&session_id, |stored| stored.session.archived_at.is_some())
    })
    .await;
    assert!(
        bench
            .sb()
            .store
            .session_entry(&session_id)
            .await
            .expect("read")
            .is_some()
    );
    eventually("its end is recorded", async || {
        bench.owner(&root).await.is_empty()
    })
    .await;
    bench.sb().clean_up().await;
    assert_eq!(rows(&bench, "teams_sessions").await, 0);
    assert!(bench.conversation(&root).await.is_none());
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_cleanup_runs_once_a_day() {
    let bench = bench(Options {
        pods: 2,
        running: false,
        ..Options::default()
    })
    .await;
    for pod in &bench.pods {
        pod.clean_up_daily().await.expect("cleaned up");
    }
    let today = rows(&bench, "teams_seen").await;
    assert_eq!(today, 1);
    bench.advance(DAY);
    bench.sb().clean_up_daily().await.expect("cleaned up");
    assert_eq!(rows(&bench, "teams_seen").await, 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_credential_that_needs_attention_is_told_once_a_day() {
    let bench = bench(Options::default()).await;
    bench.sessions.script(async |turn: Turn| {
        turn.sessions.emit(
            &turn.session_id,
            EventBody::Error {
                error: SessionError {
                    kind: SessionErrorKind::McpAuthenticationFailed,
                    message: "the token could not be refreshed".to_owned(),
                    retrying: false,
                },
            },
        );
        turn.say("I could not reach it.");
    });
    for text in ["first", "second"] {
        let root = bench.say(text).await;
        bench.shows(&root, "I could not reach it.").await;
    }
    let notices = bench.world.own_threads("⚠️ A credential");
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].channel_id, CHANNEL);
    assert_eq!(
        notices[0].text,
        "⚠️ A credential in vault `vlt_00000001` could not be refreshed. Agent sessions of this channel may fail \
         to reach the service it signs in to until the credential is renewed in Switchboard’s web interface."
    );
    bench.stop().await;
}

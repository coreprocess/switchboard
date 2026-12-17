//! Read access and messages to the admins: at most one a day.

use std::time::Duration;

use serde_json::{Value, json};

use super::support::{
    ADMIN, CHANNEL,
    agent::Caller,
    bench::{Bench, Options, at, bench},
    channel, settle,
    world::{Post, Reading},
};
use crate::{access::ReadAccess, platform::Mention, store::access::ChannelAccess};

const WARNING: &str = "⚠️ **Switchboard cannot read this channel**";
const RESTORED: &str = "✅ Switchboard can read this channel again.";
const NOTICE: &str = "📣 **Message for the Switchboard admins**";
const QUARTER: Duration = Duration::from_secs(15 * 60);

fn admin() -> Vec<Mention> {
    vec![Mention {
        id: ADMIN.to_owned(),
        name: "Admin".to_owned(),
    }]
}

async fn quiet(pods: usize) -> Bench {
    let bench = bench(Options {
        pods,
        running: false,
        ..Options::default()
    })
    .await;
    bench.clock.start_at(at("2026-11-01T08:00:00Z"));
    bench
}

async fn access(bench: &Bench) -> ChannelAccess {
    let access = bench.sb().store.access(&channel()).await.expect("read");
    access.expect("checked")
}

fn restored(bench: &Bench) -> Vec<Post> {
    bench.world.own_posts(|post| post.text == RESTORED)
}

#[tokio::test]
async fn a_channel_is_checked_once_per_interval() {
    let bench = quiet(2).await;
    for _ in 0..2 {
        for pod in &bench.pods {
            pod.check_all_access().await.expect("checked");
        }
    }
    assert_eq!(bench.world.reads(), 1);
    assert!(access(&bench).await.readable);
    bench.advance(QUARTER);
    bench.sb().check_all_access().await.expect("checked");
    assert_eq!(bench.world.reads(), 2);
    assert!(bench.world.own_threads("").is_empty());
}

#[tokio::test]
async fn a_lost_permission_is_told_once_a_day_and_its_return_once() {
    let bench = quiet(2).await;
    let check = async || {
        bench.advance(QUARTER);
        let binding = bench.binding();
        let (a, b) = tokio::join!(
            bench.pods[0].check_access(&binding),
            bench.pods[1].check_access(&binding)
        );
        b.expect("checked");
        a.expect("checked")
    };
    assert_eq!(check().await, ReadAccess::Readable);
    bench.world.set_reading(Reading::Denied);
    assert_eq!(check().await, ReadAccess::Denied);
    assert_eq!(check().await, ReadAccess::Denied);
    let warnings = bench.world.own_threads(WARNING);
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].mentions, admin());
    assert!(
        warnings[0]
            .text
            .contains("Grant the permission to read again.")
    );
    let denied = access(&bench).await;
    assert!(!denied.readable);
    assert_eq!(denied.warning_root_id.as_ref(), Some(&warnings[0].id));

    bench.advance(Duration::from_secs(24 * 60 * 60));
    check().await;
    let warnings = bench.world.own_threads(WARNING);
    assert_eq!(warnings.len(), 2, "again the next day");

    // an outage changes nothing
    bench.world.set_reading(Reading::Down);
    assert_eq!(check().await, ReadAccess::Unknown);
    assert!(!access(&bench).await.readable);

    bench.world.set_reading(Reading::Works);
    assert_eq!(check().await, ReadAccess::Readable);
    check().await;
    let notes = restored(&bench);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].root_id, warnings[1].id, "in the latest warning");
    assert_eq!(access(&bench).await.denied_since, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_is_refused_triggers_the_warning() {
    let bench = bench(Options::default()).await;
    settle().await;
    let caller = Caller::default();
    caller.install(&bench.sessions);
    bench.world.set_reading(Reading::Denied);
    let (_, answer) = caller.call(&bench, "list_conversations", json!({})).await;
    assert!(answer.is_error);
    assert!(
        answer
            .text
            .contains("not allowed to read this channel’s messages")
    );
    assert!(answer.text.contains("no need to report it"));
    assert_eq!(bench.world.own_threads(WARNING).len(), 1);
    bench.stop().await;
}

async fn notify(bench: &Bench, caller: &Caller, message: &str) -> Value {
    let input = json!({ "message": message });
    caller.call(bench, "notify_admins", input).await.1.json()
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_notify_the_admins_once_a_day() {
    let bench = bench(Options::default()).await;
    bench.clock.start_at(at("2026-11-02T08:00:00Z"));
    let caller = Caller::default();
    caller.install(&bench.sessions);
    let first = notify(&bench, &caller, "The token has expired.").await;
    assert_eq!(first["posted"], true);
    assert_eq!(first["admins_notified"], 1);
    let notices = bench.world.own_threads(NOTICE);
    assert_eq!(notices.len(), 1);
    assert_eq!(first["conversation_id"], notices[0].id.as_str());
    assert_eq!(
        notices[0].text,
        format!("{NOTICE}\n\nThe token has expired.")
    );
    assert_eq!(notices[0].mentions, admin());

    bench.advance(Duration::from_secs(6 * 60 * 60));
    let second = notify(&bench, &caller, "Another problem.").await;
    assert_eq!(second["posted"], false);
    assert!(
        second["reason"]
            .as_str()
            .is_some_and(|text| text.contains("already notified today"))
    );
    assert_eq!(second["conversation_id"], notices[0].id.as_str());
    assert!(
        second["url"]
            .as_str()
            .is_some_and(|url| url.starts_with("https://"))
    );

    bench.advance(Duration::from_secs(24 * 60 * 60));
    assert_eq!(
        notify(&bench, &caller, "Still expired.").await["posted"],
        true
    );
    assert_eq!(bench.world.own_threads(NOTICE).len(), 2);

    let input = json!({ "message": "x".repeat(2_001) });
    let (_, refused) = caller.call(&bench, "notify_admins", input).await;
    assert!(refused.is_error && refused.text.contains("invalid input"));
    bench.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_sessions_on_two_pods_post_one_notice() {
    let bench = bench(Options {
        pods: 2,
        ..Options::default()
    })
    .await;
    let mut calls = Vec::new();
    for text in ["one", "two"] {
        let root = bench.answered(text).await;
        let session_id = bench.owner(&root).await;
        let input = json!({ "message": format!("From {text}") });
        let call = bench
            .sessions
            .emit_call(&session_id, "notify_admins", input.clone(), async |_| {})
            .await;
        calls.push((session_id, call, input));
    }
    let answer = async |pod: usize| {
        let (session_id, call_id, input) = &calls[pod];
        bench.pods[pod]
            .answer_call(session_id, call_id, "notify_admins", input)
            .await
            .expect("answered");
    };
    tokio::join!(answer(0), answer(1));
    settle().await;
    assert_eq!(bench.world.own_threads(NOTICE).len(), 1);
    assert_eq!(bench.world.own_threads(NOTICE)[0].channel_id, CHANNEL);
    bench.stop().await;
}

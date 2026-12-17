//! What the tables promise when two pods do the same at once.

use std::time::Duration;

use sqlx::{AssertSqlSafe, Executor};

use super::support::{
    CHANNEL, TEAM,
    bench::{Options, bench},
    database::{OWN_MIGRATION, TestDatabase},
};
use crate::store::{
    seen::Once,
    sessions::{Renewal, SessionEntry, SessionKind, SessionState},
};

fn quiet() -> Options<'static> {
    Options {
        running: false,
        ..Options::default()
    }
}

#[tokio::test]
async fn the_migration_needs_no_other() {
    let database = TestDatabase::empty().await;
    let migration = std::fs::read_to_string(OWN_MIGRATION).expect("the migration");
    database
        .pool
        .execute(AssertSqlSafe(migration))
        .await
        .expect("it runs alone");
}

#[tokio::test]
async fn an_activity_is_new_once() {
    let bench = bench(quiet()).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    let (a, b) = tokio::join!(
        store.first_time(Once::Activity, "x", now),
        store.first_time(Once::Activity, "x", now)
    );
    assert_ne!(a.expect("stored"), b.expect("stored"));
    assert!(
        store
            .first_time(Once::AccessCheck, "x", now)
            .await
            .expect("stored"),
        "each kind for itself"
    );
    store
        .forget_seen(Once::Activity, "x")
        .await
        .expect("forgotten");
    assert!(
        store
            .first_time(Once::Activity, "x", now)
            .await
            .expect("stored")
    );
}

#[tokio::test]
async fn a_thread_is_claimed_once_until_the_claim_expires() {
    let bench = bench(quiet()).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    let until = now + Duration::from_secs(90);
    store
        .ensure_conversation(TEAM, CHANNEL, "1", now)
        .await
        .expect("stored");
    let claim = async |name: &str, at| {
        store
            .claim_conversation(CHANNEL, "1", name, at, at + Duration::from_secs(90))
            .await
            .expect("claimed")
            .is_some()
    };
    let (a, b) = tokio::join!(claim("a", now), claim("b", now));
    assert_ne!(a, b, "one of two");
    assert!(!claim("c", now).await);
    assert!(claim("d", until + Duration::from_secs(1)).await, "expired");
    let attach = async |name: &str, session: &str| {
        store
            .attach_session(CHANNEL, "1", name, session)
            .await
            .expect("attached")
    };
    assert!(
        !attach("a", "sesn_a").await,
        "a lost claim attaches nothing"
    );
    assert!(attach("d", "sesn_d").await);
    assert!(
        !claim("e", until + Duration::from_secs(600)).await,
        "the thread has a session"
    );
}

#[tokio::test]
async fn a_lease_has_one_holder() {
    let bench = bench(quiet()).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    let entry = SessionEntry {
        session_id: "sesn_1".to_owned(),
        team_id: TEAM.to_owned(),
        channel_id: CHANNEL.to_owned(),
        kind: SessionKind::Conversation,
        root_id: Some("1".to_owned()),
        job_id: None,
        run_key: None,
        deployment_id: "depl_1".to_owned(),
        ordinal: 1,
        state: SessionState::Active,
        end_reason: None,
        ended_at: None,
        watermark: 0,
        lease_owner: None,
        lease_until: None,
        working_message_id: None,
        stopping: None,
        created_at: now,
        last_activity: now,
    };
    store.insert_session(&entry).await.expect("stored");
    let until = now + Duration::from_secs(60);
    let acquire = async |pod: &str, at| {
        store
            .acquire_lease("sesn_1", pod, at, at + Duration::from_secs(60))
            .await
            .expect("asked")
            .is_some()
    };
    let (a, b) = tokio::join!(acquire("a", now), acquire("b", now));
    assert_ne!(a, b, "one of two");
    let (holder, other) = if a { ("a", "b") } else { ("b", "a") };
    let renew = async |pod: &str| {
        store
            .renew_lease("sesn_1", pod, until)
            .await
            .expect("asked")
    };
    assert_eq!(renew(other).await, Renewal::Lost);
    assert_eq!(renew(holder).await, Renewal::Renewed);
    store
        .advance_watermark("sesn_1", other, 9)
        .await
        .expect("asked");
    store
        .advance_watermark("sesn_1", holder, 7)
        .await
        .expect("asked");
    store
        .advance_watermark("sesn_1", holder, 3)
        .await
        .expect("asked");
    let stored = store.session_entry("sesn_1").await.expect("read");
    assert_eq!(
        stored.expect("there").watermark,
        7,
        "only its holder moves the mark, and only forward"
    );
    assert!(
        acquire(other, until + Duration::from_secs(1)).await,
        "expired"
    );
    assert_eq!(renew(holder).await, Renewal::Lost);
    let end = async || {
        store
            .end_session_entry("sesn_1", SessionState::Ended, "terminated", now)
            .await
            .expect("ended")
            .is_some()
    };
    assert!(end().await);
    assert!(!end().await, "ends once");
    assert_eq!(renew(other).await, Renewal::Ended);
    assert!(!acquire("c", until + Duration::from_secs(600)).await);
}

#[tokio::test]
async fn a_job_tick_is_claimed_once() {
    let bench = bench(quiet()).await;
    let job = bench.add_job("0 3 * * *", true).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    let (a, b) = tokio::join!(
        store.claim_run(&job, "tick", now),
        store.claim_run(&job, "tick", now)
    );
    assert_ne!(a.expect("asked"), b.expect("asked"));
    let (a, b) = tokio::join!(
        store.activate_run(&job.job_id, None, "one"),
        store.activate_run(&job.job_id, None, "two")
    );
    assert_ne!(a.expect("asked"), b.expect("asked"), "one active run");
}

#[tokio::test]
async fn a_call_is_started_once() {
    let bench = bench(quiet()).await;
    let store = &bench.sb().store;
    let now = bench.clock.now();
    let (a, b) = tokio::join!(
        store.start_call("sesn_1", "sevt_1", "send_update", now),
        store.start_call("sesn_1", "sevt_1", "send_update", now)
    );
    assert_ne!(a.expect("asked"), b.expect("asked"));
}

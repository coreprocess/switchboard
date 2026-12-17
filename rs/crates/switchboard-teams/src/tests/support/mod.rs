//! In-memory stand-ins for everything around Switchboard, and the bench that puts pods between them.

pub mod agent;
pub mod bench;
pub mod database;
pub mod platform;
mod service;
pub mod sessions;
pub mod world;

use std::{
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use time::OffsetDateTime;

use crate::{
    config::TeamsConfig,
    moment::system_now,
    platform::ChannelRef,
    switchboard::{Clock, Timing},
    text::Person,
};

pub const APP_ID: &str = "00000000-0000-0000-0000-0000000000bb";
pub const TENANT: &str = "11111111-2222-3333-4444-555555555555";
pub const ADMIN: &str = "aaaaaaaa-0000-0000-0000-000000000001";
pub const USER: &str = "bbbbbbbb-0000-0000-0000-000000000002";
pub const TEAM: &str = "19:team-general@thread.tacv2";
pub const CHANNEL: &str = "19:ops-channel@thread.tacv2";
pub const OTHER_CHANNEL: &str = "19:other-channel@thread.tacv2";

pub const AGENT: &str = "agent_00000001";
pub const CONVERSATION_DEPLOYMENT: &str = "depl_00000001";
pub const JOB_DEPLOYMENT: &str = "depl_00000002";

pub const FAST: Timing = Timing {
    lease: Duration::from_millis(1_500),
    renew: Duration::from_millis(300),
    drain: Duration::from_millis(250),
    sweep: Duration::from_millis(400),
    scheduler: Duration::from_millis(150),
    claim: Duration::from_secs(4),
    claim_wait: Duration::from_secs(8),
    claim_poll: Duration::from_millis(50),
    repeat: Duration::from_millis(20),
    wait_tick: Duration::from_millis(100),
    access_check: Duration::from_secs(15 * 60),
};

pub fn channel() -> ChannelRef {
    ChannelRef {
        team_id: TEAM.to_owned(),
        channel_id: CHANNEL.to_owned(),
    }
}

pub fn jane() -> Person {
    Person {
        name: Some("Jane Doe".to_owned()),
        aad_object_id: USER.to_owned(),
    }
}

/// Polls until the check holds; fails after some seconds.
#[track_caller]
pub fn eventually<F>(what: &str, mut check: impl FnMut() -> F) -> impl Future<Output = ()>
where
    F: Future<Output = bool>,
{
    let caller = std::panic::Location::caller();
    async move {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        while !check().await {
            assert!(
                tokio::time::Instant::now() < deadline,
                "{caller}: timed out waiting for: {what}"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

/// Long enough for something that should not happen to happen.
pub async fn settle() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

/// The pods' clock: it runs, and tests move it.
#[derive(Clone, Default)]
pub struct MovedClock(Arc<AtomicI64>);

impl MovedClock {
    pub fn advance(&self, by: Duration) {
        let millis = i64::try_from(by.as_millis()).expect("not that long");
        self.0.fetch_add(millis, Ordering::Relaxed);
    }

    pub fn now(&self) -> OffsetDateTime {
        system_now() + time::Duration::milliseconds(self.0.load(Ordering::Relaxed))
    }

    /// Starts at the given moment instead of now.
    pub fn start_at(&self, moment: OffsetDateTime) {
        let offset = (moment - system_now()).whole_milliseconds();
        self.0.store(
            i64::try_from(offset).expect("not that long"),
            Ordering::Relaxed,
        );
    }

    pub fn as_clock(&self) -> Clock {
        let this = self.clone();
        Arc::new(move || this.now())
    }
}

/// A configuration with one admin; `extra` are further variables.
pub fn config(extra: &[(&str, &str)]) -> TeamsConfig {
    let tenants = format!("[\"{TENANT}\"]");
    let admins =
        format!("[{{\"tenant\":\"{TENANT}\",\"object_id\":\"{ADMIN}\",\"label\":\"Admin\"}}]");
    TeamsConfig::from_lookup(|name| {
        let given = extra.iter().find(|(known, _)| *known == name);
        let value = given.map(|(_, value)| *value).or(match name {
            "TEAMS_APP_ID" => Some(APP_ID),
            "SWITCHBOARD_TENANTS" => Some(&tenants),
            "SWITCHBOARD_ADMINS" => Some(&admins),
            _ => None,
        });
        value.map(str::to_owned)
    })
    .expect("a valid configuration")
    .expect("Teams is on")
}

/// Logs to the test's output with `TEST_LOG=debug`.
pub fn init_log() {
    if let Ok(filter) = std::env::var("TEST_LOG") {
        let level: tracing::Level = filter.parse().unwrap_or(tracing::Level::INFO);
        let _ = tracing_subscriber::fmt()
            .with_max_level(level)
            .with_test_writer()
            .try_init();
    }
}

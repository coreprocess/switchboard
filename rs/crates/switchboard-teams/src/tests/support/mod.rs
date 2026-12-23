//! In-memory stand-ins for everything around Switchboard, and the bench that puts pods between them.

pub mod agents;
pub mod bench;
pub mod cards;
mod platform;
pub mod world;

use std::{
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, Ordering},
    },
    time::Duration,
};

use switchboard_core::space::Person;
use time::OffsetDateTime;

use crate::{
    config::TeamsConfig,
    moment::system_now,
    platform::ChannelRef,
    store::teams::Team,
    switchboard::{Clock, Timing},
};

pub const APP_ID: &str = "00000000-0000-0000-0000-0000000000bb";
pub const TENANT: &str = "11111111-2222-3333-4444-555555555555";
pub const ADMIN: &str = "aaaaaaaa-0000-0000-0000-000000000001";
pub const USER: &str = "bbbbbbbb-0000-0000-0000-000000000002";
pub const TEAM: &str = "19:team-general@thread.tacv2";
pub const CHANNEL: &str = "19:ops-channel@thread.tacv2";
pub const OTHER_CHANNEL: &str = "19:other-channel@thread.tacv2";

pub const FAST: Timing = Timing {
    sweep: Duration::from_millis(400),
    activity: Duration::from_millis(4_000),
    repeat: Duration::from_millis(20),
    channel_check: Duration::from_secs(15 * 60),
};

pub fn address(channel_id: &str) -> ChannelRef {
    ChannelRef {
        team_id: TEAM.to_owned(),
        channel_id: channel_id.to_owned(),
    }
}

pub fn team() -> Team {
    Team {
        team_id: TEAM.to_owned(),
        tenant_id: TENANT.to_owned(),
        service_url: "https://smba.trafficmanager.net/emea/".to_owned(),
        bot_id: "28:switchboard-bot".to_owned(),
        group_id: None,
        name: Some("Dev Agents".to_owned()),
    }
}

pub fn jane() -> Person {
    Person {
        id: USER.to_owned(),
        name: "Jane Doe".to_owned(),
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

type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Something that happens once, exactly when Switchboard comes by.
#[derive(Default)]
pub struct Meanwhile(Mutex<Option<Work>>);

impl Meanwhile {
    pub fn set(&self, work: impl Future<Output = ()> + Send + 'static) {
        *self.0.lock().expect("no poison") = Some(Box::pin(work));
    }

    pub async fn happen(&self) {
        let work = self.0.lock().expect("no poison").take();
        if let Some(work) = work {
            work.await;
        }
    }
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
            "PUBLIC_URL" => Some("https://agents.example.com"),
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

/// A picture of this size.
pub fn png(width: u32, height: u32) -> Vec<u8> {
    let mut data = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut data, image::ImageFormat::Png)
        .expect("encodes");
    data.into_inner()
}

//! One pod's part of Switchboard in a chat platform: the shared parts every module works with, and the loops in
//! the background. Pods share nothing but the database and the sessions.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};

use switchboard_core::{id::random_token, service::SessionService};
use time::OffsetDateTime;
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{
    config::TeamsConfig, error::Result, moment::system_now, platform::ChannelPlatform,
    relay::Followers, store::Store,
};

/// How often a step is repeated that should not be lost.
const REPEATS: u32 = 5;
/// How long a pod works on after it was told to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How long a session lease lasts without being renewed, and how often it is renewed.
    pub lease: Duration,
    pub renew: Duration,
    /// How often a followed session is looked at although nothing was reported.
    pub drain: Duration,
    /// How often sessions nobody follows are looked at.
    pub sweep: Duration,
    pub scheduler: Duration,
    /// How long a delivery may take to create a session, and how long others wait for it.
    pub claim: Duration,
    pub claim_wait: Duration,
    pub claim_poll: Duration,
    /// The pause before a step of a delivery is repeated; it doubles every time.
    pub repeat: Duration,
    pub wait_tick: Duration,
    /// How often one pod checks that the bound channels can be read.
    pub access_check: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            lease: Duration::from_secs(60),
            renew: Duration::from_secs(20),
            drain: Duration::from_secs(15),
            sweep: Duration::from_secs(60),
            scheduler: Duration::from_secs(15),
            claim: Duration::from_secs(90),
            claim_wait: Duration::from_secs(30),
            claim_poll: Duration::from_millis(500),
            repeat: Duration::from_secs(1),
            wait_tick: Duration::from_secs(10),
            access_check: Duration::from_secs(15 * 60),
        }
    }
}

pub type Clock = Arc<dyn Fn() -> OffsetDateTime + Send + Sync>;

/// What a pod is made of; the clock, the timing and the pod's name are only set by tests.
pub struct Parts {
    pub config: Arc<TeamsConfig>,
    pub store: Store,
    pub sessions: Arc<dyn SessionService>,
    pub platform: Arc<dyn ChannelPlatform>,
    pub clock: Clock,
    pub timing: Timing,
    pub pod_id: String,
}

impl Parts {
    pub fn new(
        config: Arc<TeamsConfig>,
        store: Store,
        sessions: Arc<dyn SessionService>,
        platform: Arc<dyn ChannelPlatform>,
    ) -> Self {
        Self {
            config,
            store,
            sessions,
            platform,
            clock: Arc::new(system_now),
            timing: Timing::default(),
            pod_id: format!("pod-{}", random_token(16)),
        }
    }
}

/// The services are `impl` blocks of this type in their own modules, since they need each other.
pub struct Switchboard {
    pub config: Arc<TeamsConfig>,
    pub store: Store,
    pub sessions: Arc<dyn SessionService>,
    /// Reads go through `read`, so a refused one is noticed.
    pub platform: Arc<dyn ChannelPlatform>,
    pub timing: Timing,
    /// Names this pod in leases and claims.
    pub pod_id: String,
    pub followers: Followers,
    /// When this pod last looked at each job.
    pub job_checks: Mutex<HashMap<String, OffsetDateTime>>,
    /// Asks everything in the background to finish.
    pub stopping: CancellationToken,
    pub tasks: TaskTracker,
    clock: Clock,
    /// For work that goes on after its caller.
    this: Weak<Self>,
}

impl Switchboard {
    pub fn new(parts: Parts) -> Arc<Self> {
        Arc::new_cyclic(|this| Self {
            config: parts.config,
            store: parts.store,
            sessions: parts.sessions,
            platform: parts.platform,
            timing: parts.timing,
            pod_id: parts.pod_id,
            followers: Followers::default(),
            job_checks: Mutex::default(),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
            clock: parts.clock,
            this: Weak::clone(this),
        })
    }

    pub fn now(&self) -> OffsetDateTime {
        (self.clock)()
    }

    /// Starts following sessions, the sweep (with the daily cleanup and the check of read access), the scheduler
    /// of jobs and the timer of waits.
    pub fn start(&self) {
        self.spawn(Self::watch_sessions);
        self.spawn(Self::sweep_loop);
        self.spawn(Self::job_loop);
        self.spawn(Self::wait_loop);
    }

    /// Runs work in the background; `stop` waits for it.
    pub fn spawn<F>(&self, work: impl FnOnce(Arc<Self>) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        if let Some(this) = self.this.upgrade() {
            self.tasks.spawn(work(this));
        }
    }

    /// Stops the background work and releases this pod's leases, so another pod takes over at once. Steps that
    /// have begun are finished, within limits.
    pub async fn stop(&self) {
        self.stopping.cancel();
        self.tasks.close();
        if tokio::time::timeout(STOP_TIMEOUT, self.tasks.wait())
            .await
            .is_err()
        {
            tracing::warn!("background work did not finish in time");
        }
        self.release_followed().await;
    }

    /// Repeats a step that fails for a passing reason, for about half a minute. A step that fails must not have had
    /// its effect.
    pub async fn persistently<T, F>(&self, step: impl Fn() -> F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        let mut pause = self.timing.repeat;
        for _ in 0..REPEATS {
            match step().await {
                Err(error) if error.is_passing() => {
                    tracing::warn!(%error, "a step of a delivery failed; it is repeated");
                }
                done => return done,
            }
            if !self.pause(pause).await {
                break;
            }
            pause *= 2;
        }
        step().await
    }

    /// Waits; `false` when the pod stops meanwhile.
    pub async fn pause(&self, duration: Duration) -> bool {
        tokio::select! {
            () = self.stopping.cancelled() => false,
            () = tokio::time::sleep(duration) => true,
        }
    }
}

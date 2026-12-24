//! One pod's part of Switchboard in a chat platform: the shared parts every module works with, and the loops in
//! the background. Pods share nothing but the database.

use std::{
    sync::{Arc, Weak},
    time::Duration,
};

use switchboard_core::{artifact::Artifacts, service::AgentService};
use time::OffsetDateTime;
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use url::Url;

use crate::{
    config::TeamsConfig, error::Result, followers::Followers, moment::system_now,
    platform::ChannelPlatform, store::Store,
};

/// How often a step is repeated that should not be lost.
const REPEATS: u32 = 5;
/// How long a pod works on after it was told to stop.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// How often agents with waiting people are looked at although nothing was signalled, and what was left behind is
    /// tidied.
    pub sweep: Duration,
    /// How long one attempt to handle an activity may take.
    pub activity: Duration,
    /// The pause before a step is repeated; it doubles every time.
    pub repeat: Duration,
    /// How often one pod looks at all teams and channels.
    pub channel_check: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            sweep: Duration::from_secs(60),
            activity: Duration::from_secs(2 * 60),
            repeat: Duration::from_secs(1),
            channel_check: Duration::from_secs(15 * 60),
        }
    }
}

pub type Clock = Arc<dyn Fn() -> OffsetDateTime + Send + Sync>;

/// What a pod is made of; the clock and the timing are only set by tests.
pub struct Parts {
    pub config: Arc<TeamsConfig>,
    pub store: Store,
    pub agents: Arc<dyn AgentService>,
    pub platform: Arc<dyn ChannelPlatform>,
    /// Where agents keep files for others, when there is such a service.
    pub artifacts: Option<Arc<dyn Artifacts>>,
    pub clock: Clock,
    pub timing: Timing,
}

impl Parts {
    pub fn new(
        config: Arc<TeamsConfig>,
        store: Store,
        agents: Arc<dyn AgentService>,
        platform: Arc<dyn ChannelPlatform>,
    ) -> Self {
        Self {
            config,
            store,
            agents,
            platform,
            artifacts: None,
            clock: Arc::new(system_now),
            timing: Timing::default(),
        }
    }
}

/// The services are `impl` blocks of this type in their own modules, since they need each other.
pub struct Switchboard {
    pub config: Arc<TeamsConfig>,
    pub store: Store,
    pub agents: Arc<dyn AgentService>,
    pub platform: Arc<dyn ChannelPlatform>,
    pub artifacts: Option<Arc<dyn Artifacts>>,
    pub timing: Timing,
    pub followers: Followers,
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
            agents: parts.agents,
            platform: parts.platform,
            artifacts: parts.artifacts,
            timing: parts.timing,
            followers: Followers::default(),
            stopping: CancellationToken::new(),
            tasks: TaskTracker::new(),
            clock: parts.clock,
            this: Weak::clone(this),
        })
    }

    pub fn now(&self) -> OffsetDateTime {
        (self.clock)()
    }

    /// An address people open.
    pub fn public_url(&self, path: &[&str]) -> Url {
        let mut url = self.config.public_url.clone();
        if let Ok(mut segments) = url.path_segments_mut() {
            segments.pop_if_empty().extend(path);
        }
        url
    }

    /// Starts following agents and the sweep.
    pub fn start(&self) {
        self.spawn(Self::watch_agents);
        self.spawn(Self::sweep_loop);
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

    /// Stops the background work. Steps that have begun are finished, within limits.
    pub async fn stop(&self) {
        self.stopping.cancel();
        self.tasks.close();
        if tokio::time::timeout(STOP_TIMEOUT, self.tasks.wait())
            .await
            .is_err()
        {
            tracing::warn!("background work did not finish in time");
        }
    }

    /// Repeats a step that fails for a passing reason, for about half a minute. The step has to be one that may be done
    /// twice: after an error nobody knows whether it had its effect.
    pub async fn persistently<T, F>(&self, step: impl Fn() -> F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        let mut pause = self.timing.repeat;
        for _ in 0..REPEATS {
            match step().await {
                Err(error) if error.is_passing() => {
                    tracing::warn!(%error, "a step failed; it is repeated");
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

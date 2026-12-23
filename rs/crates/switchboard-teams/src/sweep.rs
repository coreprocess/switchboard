//! Makes up for what was missed, on every pod at start and then regularly: agents nobody signalled,
//! registrations that were left behind, the look at teams and channels, and the daily cleanup.

use std::{sync::Arc, time::Duration};

use crate::{error::Result, moment::utc_day, store::seen::Once, switchboard::Switchboard};

/// Longer than edits of messages count (`teams::bot`), which look at what arrived.
const SEEN_KEPT_FOR: Duration = Duration::from_secs(8 * 24 * 60 * 60);
/// Links to files agents posted work this long.
pub const FILES_KEPT_FOR_DAYS: i32 = 90;

/// Pods that started together do not sweep together.
pub fn jittered(base: Duration) -> Duration {
    let spread = switchboard_core::id::random_token(2)
        .bytes()
        .map(u32::from)
        .sum::<u32>()
        % 51;
    base * (75 + spread) / 100
}

fn note(what: &str, done: Result<()>) {
    if let Err(error) = done {
        tracing::warn!(%error, what, "a part of the sweep failed");
    }
}

impl Switchboard {
    pub async fn sweep_loop(self: Arc<Self>) {
        loop {
            self.sweep().await;
            if !self.pause(jittered(self.timing.sweep)).await {
                return;
            }
        }
    }

    pub async fn sweep(&self) {
        note("registrations", self.end_stray_registrations().await);
        self.follow_everyone().await;
        note("channels", self.check_channels().await);
        note("cleanup", self.clean_up_daily().await);
    }

    async fn end_stray_registrations(&self) -> Result<()> {
        let ended = self.store.end_stray_registrations().await?;
        if ended > 0 {
            tracing::info!(ended, "registrations of crews without the channel ended");
        }
        Ok(())
    }

    pub async fn clean_up_daily(&self) -> Result<()> {
        let now = self.now();
        if !self
            .store
            .first_time(Once::Cleanup, &utc_day(now), now)
            .await?
        {
            return Ok(());
        }
        self.store.prune_seen(now - SEEN_KEPT_FOR).await?;
        self.store.prune_activities(now - SEEN_KEPT_FOR).await?;
        Ok(self.store.prune_files(FILES_KEPT_FOR_DAYS).await?)
    }
}

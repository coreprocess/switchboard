//! Catches up on what reports missed. Runs on every pod, at start and then regularly: active sessions with recent
//! activity that nobody follows are followed again when they have something to relay, ends that went unnoticed are
//! handled, and decisions on confirmations that did not reach their session are sent. It also triggers the daily
//! cleanup and the check of read access.

use std::{sync::Arc, time::Duration};

use switchboard_core::session::SessionStatus;

use crate::{error::Result, store::sessions::SessionEntry, switchboard::Switchboard};

/// Sessions with activity in this window are looked at.
const WINDOW: Duration = Duration::from_secs(24 * 60 * 60);

/// Pods that started together do not sweep together.
fn jittered(base: Duration) -> Duration {
    let spread = switchboard_core::id::random_token(2)
        .bytes()
        .map(u32::from)
        .sum::<u32>()
        % 51;
    base * (75 + spread) / 100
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
        if let Err(error) = self.sweep_sessions().await {
            tracing::warn!(%error, "sweep failed");
        }
        if let Err(error) = self.send_undelivered_decisions().await {
            tracing::warn!(%error, "undelivered decisions not read");
        }
        if let Err(error) = self.clean_up_daily().await {
            tracing::warn!(%error, "daily cleanup failed");
        }
        if let Err(error) = self.check_all_access().await {
            tracing::warn!(%error, "read access check failed");
        }
    }

    async fn sweep_sessions(&self) -> Result<()> {
        let now = self.now();
        for entry in self.store.unfollowed_sessions(now - WINDOW, now).await? {
            if self.stopping.is_cancelled() {
                return Ok(());
            }
            if let Err(error) = self.sweep_session(&entry).await {
                tracing::warn!(%error, session_id = entry.session_id, "session not swept");
            }
        }
        Ok(())
    }

    async fn sweep_session(&self, entry: &SessionEntry) -> Result<()> {
        let session_id = &entry.session_id;
        let Some(session) = self.sessions.session(session_id).await? else {
            return self.end_session(session_id, "deleted").await;
        };
        let working = session.status != SessionStatus::Idle;
        if working || self.latest_event(session_id).await? > entry.watermark {
            self.wake(session_id);
            return Ok(());
        }
        if session.archived_at.is_some() {
            self.end_session(session_id, entry.unnoticed_end()).await?;
        }
        Ok(())
    }
}

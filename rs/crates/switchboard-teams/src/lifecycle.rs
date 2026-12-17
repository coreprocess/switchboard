//! The daily cleanup. Sessions are kept until they are deleted, so Switchboard archives the sessions of inactive
//! conversations and, after the retention period, deletes the sessions, the files it stored and its augmentation
//! of the thread. The thread itself stays in Teams; a later reply is handled like any other. Exactly one pod runs
//! it per day.

use std::time::Duration;

use switchboard_core::session::SessionStatus;
use time::OffsetDateTime;

use crate::{
    error::Result,
    jobs::KEPT_RUNS,
    moment::{days, utc_day},
    store::{conversations::Conversation, jobs::RunStatus, seen::Once, sessions::SessionEntry},
    switchboard::Switchboard,
};

/// IDs used for deduplication, and results of tool calls, are kept this long: a day longer than edits of messages
/// count (`EDITS_COUNT_FOR`), which are new only when the message's ID is unknown.
const SHORT_LIVED: Duration = Duration::from_secs(8 * 24 * 60 * 60);
/// A run that ended just now may still be moving its session into a thread.
const SETTLING: Duration = Duration::from_secs(60 * 60);

impl Switchboard {
    /// Runs the cleanup if no pod has run it today.
    pub async fn clean_up_daily(&self) -> Result<()> {
        let now = self.now();
        let day = utc_day(now);
        if !self.store.first_time(Once::Cleanup, &day, now).await? {
            return Ok(());
        }
        tracing::info!(day, "daily cleanup");
        self.clean_up().await;
        Ok(())
    }

    /// Every step runs, whatever becomes of the others.
    pub async fn clean_up(&self) {
        log_failure("archive", self.archive_inactive().await);
        log_failure("delete", self.delete_expired().await);
        log_failure(
            "background sessions",
            self.clean_background_sessions().await,
        );
        log_failure(
            "job runs",
            self.store.prune_runs(KEPT_RUNS).await.map_err(Into::into),
        );
        log_failure("short-lived", self.prune_short_lived().await);
    }

    /// Conversations without activity for `SESSION_ARCHIVE_AFTER_DAYS`: their idle owning session is archived.
    async fn archive_inactive(&self) -> Result<()> {
        let cutoff = self.now() - days(self.config.session_archive_after_days);
        for conversation in self.store.inactive_conversations(cutoff).await? {
            if let Some(owner) = &conversation.owning_session {
                log_failure("archive", self.archive_inactive_session(owner).await);
            }
        }
        Ok(())
    }

    async fn archive_inactive_session(&self, session_id: &str) -> Result<()> {
        let entry = self.store.session_entry(session_id).await?;
        let Some(entry) = entry.filter(SessionEntry::is_active) else {
            return Ok(());
        };
        match self.sessions.session(session_id).await? {
            None => self.end_session(session_id, "deleted").await,
            Some(session) if session.status == SessionStatus::Idle => {
                self.archive_session(&entry, "inactive").await?;
                tracing::info!(session_id, "inactive session archived");
                Ok(())
            }
            Some(_) => Ok(()),
        }
    }

    /// Conversations without activity for `CONVERSATION_RETENTION_DAYS`: everything about them is deleted.
    async fn delete_expired(&self) -> Result<()> {
        let cutoff = self.now() - days(self.config.conversation_retention_days);
        for conversation in self.store.inactive_conversations(cutoff).await? {
            log_failure(
                "delete",
                self.delete_conversation(&conversation, cutoff).await,
            );
        }
        Ok(())
    }

    async fn delete_conversation(
        &self,
        conversation: &Conversation,
        cutoff: OffsetDateTime,
    ) -> Result<()> {
        let Conversation {
            channel_id,
            root_id,
            owning_session,
            ..
        } = conversation;
        let sessions = self.store.thread_sessions(channel_id, root_id).await?;
        let mut remaining = false;
        for session in &sessions {
            if session.is_active() && !self.archive_session(session, "retention").await? {
                // running: it is interrupted now and archived when idle; deleted on the next day
                remaining = true;
                continue;
            }
            self.delete_session(&session.session_id).await?;
        }
        // the augmentation goes only once all its sessions are gone, so nothing about the thread stays behind
        if remaining {
            return Ok(());
        }
        if let Some(owner) = owning_session {
            // normally its end did this
            self.store
                .detach_session(channel_id, root_id, owner, "retention")
                .await?;
        }
        for file_id in self.store.file_ids(channel_id, root_id).await? {
            match self.sessions.delete_file(&file_id).await {
                Ok(()) | Err(switchboard_core::Error::NotFound(_)) => {}
                Err(error) => return Err(error.into()),
            }
            self.store.delete_file_record(&file_id).await?;
        }
        if self
            .store
            .delete_conversation(channel_id, root_id, cutoff)
            .await?
        {
            tracing::info!(
                channel_id,
                root_id,
                sessions = sessions.len(),
                "conversation deleted"
            );
        }
        Ok(())
    }

    async fn delete_session(&self, session_id: &str) -> Result<()> {
        self.sessions.delete_session(session_id).await?;
        Ok(self.store.delete_session_entry(session_id).await?)
    }

    /// Sessions without a thread, mostly of jobs: archived once their run ended (normally at once), deleted
    /// `CONVERSATION_RETENTION_DAYS` after the run.
    async fn clean_background_sessions(&self) -> Result<()> {
        let cutoff = self.now() - days(self.config.conversation_retention_days);
        for session in self.store.background_sessions().await? {
            log_failure(
                "background sessions",
                self.clean_background_session(&session, cutoff).await,
            );
        }
        Ok(())
    }

    async fn clean_background_session(
        &self,
        session: &SessionEntry,
        cutoff: OffsetDateTime,
    ) -> Result<()> {
        let run = match session.run() {
            Some(run) => self.store.run(&run.job_id, &run.run_key).await?,
            None => None,
        };
        if run
            .as_ref()
            .is_some_and(|run| run.status == RunStatus::Running)
        {
            return Ok(());
        }
        let ended_at = run
            .and_then(|run| run.ended_at)
            .unwrap_or(session.last_activity);
        if session.is_active() {
            if ended_at + SETTLING <= self.now() {
                self.archive_session(session, "job_done").await?;
            }
            return Ok(());
        }
        if ended_at >= cutoff {
            return Ok(());
        }
        self.delete_session(&session.session_id).await?;
        tracing::info!(session_id = session.session_id, "job session deleted");
        Ok(())
    }

    async fn prune_short_lived(&self) -> Result<()> {
        let cutoff = self.now() - SHORT_LIVED;
        self.store.prune_seen(cutoff).await?;
        Ok(self.store.prune_calls(cutoff).await?)
    }
}

/// A failed step or item does not keep the others from being cleaned up.
fn log_failure(step: &str, result: Result<()>) {
    if let Err(error) = result {
        tracing::warn!(%error, step, "cleanup step failed");
    }
}

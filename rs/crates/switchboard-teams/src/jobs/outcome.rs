//! How runs end: they succeed silently in the background; a failed one gets a thread in the channel, where people
//! can follow up.

use std::time::Duration;

use switchboard_core::content::ContentBlock;

use crate::{
    conversations::NewThread,
    error::Result,
    moment::local,
    store::{
        bindings::Binding,
        conversations::Origin,
        jobs::{JobRun, RunEnd, RunStatus},
        sessions::{RunRef, SessionEntry},
    },
    switchboard::Switchboard,
    text::{clip_bytes, job_failed_header},
};

const FINAL_MESSAGE_BYTES: usize = 2048;
const STUCK: &str = "stuck";
const NEEDS_CONFIRMATION: &str = "needs_confirmation";

/// Why a run failed, as people read it.
fn explain(reason: &str) -> &str {
    match reason {
        STUCK => "it got stuck: it ran longer than the run-time limit and was stopped",
        "budget_reached" => "it reached its budget",
        "terminated" => "its session was terminated",
        "deleted" => "its session was deleted",
        "retries_exhausted" => "its turn failed after several retries",
        "refusal" => "the agent declined to continue",
        NEEDS_CONFIRMATION => "it needs a confirmation",
        other => other,
    }
}

impl Switchboard {
    /// Ends a run and frees its job; `false` when it had ended before.
    pub(super) async fn finish_run(
        &self,
        run: &RunRef,
        status: RunStatus,
        reason: Option<&str>,
        final_message: Option<&str>,
    ) -> Result<bool> {
        let clipped = final_message
            .filter(|text| !text.is_empty())
            .map(|text| clip_bytes(text, FINAL_MESSAGE_BYTES));
        let end = RunEnd {
            status,
            reason,
            final_message: clipped.as_deref(),
        };
        Ok(self
            .store
            .finish_run(&run.job_id, &run.run_key, end, self.now())
            .await?)
    }

    /// The session ended its turn: its run succeeded; a background session is archived at once.
    pub async fn job_turn_ended(&self, entry: &SessionEntry, final_text: &str) -> Result<()> {
        let Some(run) = entry.run() else {
            return Ok(());
        };
        let finished = self
            .finish_run(&run, RunStatus::Succeeded, None, Some(final_text))
            .await?;
        if !finished || entry.root_id.is_some() {
            return Ok(());
        }
        tracing::info!(
            session_id = entry.session_id,
            job_id = run.job_id,
            "job run succeeded"
        );
        if let Err(error) = self.archive_session(entry, "job_done").await {
            tracing::warn!(%error, session_id = entry.session_id, "job session not archived");
        }
        Ok(())
    }

    /// The session's turn failed: its run failed; the session moves to a thread and learns why.
    pub async fn job_turn_failed(&self, entry: &SessionEntry, reason: &str) -> Result<()> {
        let Some(run) = entry.run() else {
            return Ok(());
        };
        if self
            .finish_run(&run, RunStatus::Failed, Some(reason), None)
            .await?
        {
            self.move_to_thread_and_tell(entry, reason).await?;
        }
        Ok(())
    }

    /// The session ended: its run failed; the channel gets a thread with the note, without an owner.
    pub async fn job_session_ended(&self, entry: &SessionEntry, reason: &str) -> Result<()> {
        let Some(run) = entry.run() else {
            return Ok(());
        };
        let finished = self
            .finish_run(&run, RunStatus::Failed, Some(reason), None)
            .await?;
        if finished && entry.root_id.is_none() {
            self.move_to_thread(entry, reason).await?;
        }
        Ok(())
    }

    /// Opens a thread with a failure note for a background session and returns the session as it is then. One that
    /// can still take messages becomes the thread's owner; after one that ended, the next reply starts a
    /// continuation, and the result is `None`.
    pub async fn move_to_thread(
        &self,
        entry: &SessionEntry,
        reason: &str,
    ) -> Result<Option<SessionEntry>> {
        if entry.root_id.is_some() {
            return Ok(Some(entry.clone()));
        }
        let Some(binding) = self.store.binding(&entry.channel()).await? else {
            return Ok(None);
        };
        let session_id = entry.session_id.as_str();
        let note = self.failure_note(&binding, entry, reason).await?;
        let usable = entry.is_active();
        let opened = self
            .open_thread(NewThread {
                owning_session: usable.then_some(session_id),
                previous: (!usable).then_some((session_id, reason)),
                ..NewThread::new(&binding, note, Origin::JobFailure)
            })
            .await?;
        if !usable {
            return Ok(None);
        }
        Ok(self
            .store
            .set_session_thread(session_id, Some(&opened.root_id))
            .await?)
    }

    async fn move_to_thread_and_tell(&self, entry: &SessionEntry, reason: &str) -> Result<()> {
        if entry.root_id.is_some() {
            return Ok(());
        }
        let Some(moved) = self.move_to_thread(entry, reason).await? else {
            return Ok(());
        };
        let text = format!(
            "{}\nYou are now in a conversation in the channel; your final answer will be posted there.",
            job_failed_header(reason, self.now())
        );
        let told = self
            .send_message(&moved, vec![ContentBlock::text(text)])
            .await;
        if let Err(error) = told {
            tracing::warn!(%error, session_id = entry.session_id, "job failure message not sent");
        }
        Ok(())
    }

    async fn failure_note(
        &self,
        binding: &Binding,
        entry: &SessionEntry,
        reason: &str,
    ) -> Result<String> {
        let run = match entry.run() {
            Some(run) => self.store.run(&run.job_id, &run.run_key).await?,
            None => None,
        };
        let started = run.map_or_else(
            || "unknown".to_owned(),
            |run| local(run.started_at, &self.config.default_timezone),
        );
        let what = if reason == NEEDS_CONFIRMATION {
            "A job run needs a confirmation"
        } else {
            "A job run failed"
        };
        Ok(format!(
            "⚠️ **{what}** in {}: started {started}, {}. Session `{}`. Reply in this thread to follow up.",
            binding.channel_name,
            explain(reason),
            entry.session_id
        ))
    }

    /// Runs longer than `JOB_MAX_RUNTIME_HOURS` got stuck: the session is interrupted and the run fails like any
    /// other. The job is free for its next tick.
    pub(super) async fn stop_stuck_runs(&self) -> Result<()> {
        let limit = Duration::from_secs(u64::from(self.config.job_max_runtime_hours) * 60 * 60);
        for run in self.store.running_since(self.now() - limit).await? {
            let key = RunRef {
                job_id: run.job_id.clone(),
                run_key: run.run_key.clone(),
            };
            if !self
                .finish_run(&key, RunStatus::Failed, Some(STUCK), None)
                .await?
            {
                continue;
            }
            tracing::warn!(
                session_id = run.session_id,
                job_id = run.job_id,
                "job run stuck"
            );
            if let Err(error) = self.stop_stuck_session(&run).await {
                tracing::warn!(%error, job_id = run.job_id, "stuck run not reported");
            }
        }
        Ok(())
    }

    async fn stop_stuck_session(&self, run: &JobRun) -> Result<()> {
        let Some(session_id) = &run.session_id else {
            return Ok(());
        };
        let Some(entry) = self.store.session_entry(session_id).await? else {
            return Ok(());
        };
        if entry.is_active() {
            self.interrupt_session(&entry, STUCK).await?;
        }
        match &entry.root_id {
            // in a thread already (it waits for a confirmation): the note goes there
            Some(root_id) => {
                if let Some(binding) = self.store.binding(&entry.channel()).await? {
                    let note = self.failure_note(&binding, &entry, STUCK).await?;
                    self.note(&entry.channel(), root_id, &note).await;
                }
            }
            None if entry.is_active() => self.move_to_thread_and_tell(&entry, STUCK).await?,
            None => {
                self.move_to_thread(&entry, STUCK).await?;
            }
        }
        // it is a conversation now; a later end gets its notice as usual
        Ok(self.store.clear_stopping(session_id, STUCK).await?)
    }
}

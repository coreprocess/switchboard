//! How runs end: they succeed silently in the background; a failed one gets a thread in the channel, where people
//! can follow up. A failure stays noted with its run until the channel was told, so a thread that cannot be posted
//! now is posted later, by whichever pod claims it.

use std::time::Duration;

use switchboard_core::content::ContentBlock;

use crate::{
    conversations::NewThread,
    error::Result,
    moment::local,
    relay::GIVE_UP_AFTER,
    schedule::time_zone,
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
/// How the reason of a run begins whose session could not be created.
pub(super) const NOT_CREATED: &str = "session not created: ";
/// How long telling the channel of a failure may take before another pod does it.
const TELLING: Duration = Duration::from_secs(5 * 60);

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
        self.run_failed(&run, reason).await
    }

    /// The session ended: its run failed; the channel gets a thread with the note, without an owner.
    pub async fn job_session_ended(&self, entry: &SessionEntry, reason: &str) -> Result<()> {
        let Some(run) = entry.run() else {
            return Ok(());
        };
        self.run_failed(&run, reason).await
    }

    /// Ends a run as failed, unless it had ended before, and tells the channel.
    pub(super) async fn run_failed(&self, run: &RunRef, reason: &str) -> Result<()> {
        self.finish_run(run, RunStatus::Failed, Some(reason), None)
            .await?;
        self.tell_failure(run).await
    }

    /// Tells the channel of failures it has not heard of yet.
    pub(super) async fn tell_failures(&self) -> Result<()> {
        for run in self.store.untold_runs(self.now()).await? {
            let key = run.key();
            if let Err(error) = self.tell_failure(&key).await {
                tracing::warn!(%error, job_id = key.job_id, "failed run not reported");
            }
        }
        Ok(())
    }

    /// Tells the channel that a run failed, if nobody has yet. When that does not work, a later look at the jobs
    /// tries again.
    async fn tell_failure(&self, key: &RunRef) -> Result<()> {
        let now = self.now();
        let Some(run) = self.store.claim_telling(key, now, now + TELLING).await? else {
            return Ok(());
        };
        let Err(error) = self.report_failure(&run).await else {
            return Ok(self.store.set_told(key).await?);
        };
        let ended_at = run.ended_at.unwrap_or(run.started_at);
        if error.is_passing() && now < ended_at + GIVE_UP_AFTER {
            tracing::warn!(%error, job_id = run.job_id, run_key = run.run_key, "failed run not reported yet");
            let next = self.now() + self.timing.claim;
            return Ok(self.store.put_off_telling(key, next).await?);
        }
        tracing::error!(%error, job_id = run.job_id, run_key = run.run_key, "failed run never reported");
        Ok(self.store.set_told(key).await?)
    }

    /// The thread with the failure note. A session that is in a thread already tells there how it went on; only
    /// the stuck one needs a note.
    async fn report_failure(&self, run: &JobRun) -> Result<()> {
        let reason = run.reason.as_deref().unwrap_or("unknown");
        let is_stuck = reason == STUCK;
        let Some(entry) = self.store.run_session(&run.key()).await? else {
            return if is_stuck {
                Ok(())
            } else {
                self.report_failed_start(run, reason).await
            };
        };
        if is_stuck && entry.is_active() {
            self.interrupt_session(&entry, STUCK).await?;
        }
        match &entry.root_id {
            None => self.move_to_thread_and_tell(&entry, reason).await?,
            // in a thread already (it waits for a confirmation): the note goes there
            Some(root_id) if is_stuck => {
                if let Some(binding) = self.store.binding(&entry.channel()).await? {
                    let note = self.failure_note(&binding, &entry, STUCK).await?;
                    self.note(&entry.channel(), root_id, &note).await;
                }
            }
            Some(_) => {}
        }
        if is_stuck {
            // it is a conversation now; a later end gets its notice as usual
            self.store.clear_stopping(&entry.session_id, STUCK).await?;
        }
        Ok(())
    }

    /// No session could be created: the notice is a thread of its own.
    async fn report_failed_start(&self, run: &JobRun, reason: &str) -> Result<()> {
        let Some(binding) = self.store.binding(&run.channel()).await? else {
            return Ok(());
        };
        let job = self.store.channel_job(&run.channel_id).await?;
        let zone = job
            .and_then(|job| time_zone(&job.timezone))
            .unwrap_or_else(|| self.config.default_timezone.clone());
        let text = format!(
            "⚠️ A job run could not start ({}): {}",
            local(run.started_at, &zone),
            reason.strip_prefix(NOT_CREATED).unwrap_or(reason)
        );
        self.channel_notice(&binding, &text).await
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
            tracing::warn!(
                session_id = run.session_id,
                job_id = run.job_id,
                "job run stuck"
            );
            self.run_failed(&run.key(), STUCK).await?;
        }
        Ok(())
    }
}

//! Jobs: every pod runs the timer; each tick is claimed by inserting its run, so exactly one pod starts it. One
//! run per job is active at a time. Ticks missed while no pod ran are not caught up. The deployment's budget
//! limits a run's cost and work; `JOB_MAX_RUNTIME_HOURS` only frees a job whose run got stuck.

mod outcome;

use std::{
    sync::{Arc, PoisonError},
    time::Duration,
};

use time::OffsetDateTime;

use crate::{
    error::{Error, Result},
    moment::{iso, local},
    schedule::{Schedule, time_zone},
    sessions::CreateSession,
    store::{
        jobs::{Job, RunEnd, RunStatus},
        sessions::{RunRef, SessionKind},
    },
    switchboard::Switchboard,
};

/// Kept per job; older runs are deleted by the daily cleanup.
pub const KEPT_RUNS: i64 = 200;
/// A run without a session for longer than this was cut off while it started.
const START_LIMIT: Duration = Duration::from_secs(5 * 60);

/// What came of starting a run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Started {
    /// The run works in this session.
    Running(String),
    /// The previous run is still active.
    Skipped,
    Failed(String),
    /// Another pod, or another command at the same moment, started this run.
    Claimed,
}

impl Switchboard {
    pub async fn job_loop(self: Arc<Self>) {
        loop {
            self.run_due_jobs().await;
            if !self.pause(self.timing.scheduler).await {
                return;
            }
        }
    }

    /// Starts the runs of ticks since this pod's last look, and stops runs that got stuck.
    pub async fn run_due_jobs(&self) {
        if let Err(error) = self.run_ticks().await {
            tracing::warn!(%error, "job tick failed");
        }
        if let Err(error) = self.stop_stuck_runs().await {
            tracing::warn!(%error, "stuck runs not stopped");
        }
    }

    async fn run_ticks(&self) -> Result<()> {
        let now = self.now();
        for job in self.store.jobs().await? {
            let last = self
                .job_checks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(job.job_id.clone(), now);
            let Some(last) = last.filter(|_| job.enabled) else {
                continue;
            };
            let Some(schedule) = Schedule::parse(&job.cron, &job.timezone) else {
                tracing::warn!(job_id = job.job_id, "job has no valid schedule");
                continue;
            };
            let mut due = schedule.next_after(last);
            while let Some(tick) = due.filter(|tick| *tick <= now) {
                self.start_run(&job, &iso(tick)).await?;
                due = schedule.next_after(tick);
            }
        }
        Ok(())
    }

    /// The `run` command: a run now, under the same one-at-a-time rule.
    pub async fn run_now(&self, job: &Job) -> Result<Started> {
        self.start_run(job, &format!("manual-{}", iso(self.now())))
            .await
    }

    async fn start_run(&self, job: &Job, run_key: &str) -> Result<Started> {
        let now = self.now();
        if !self.store.claim_run(job, run_key, now).await? {
            return Ok(Started::Claimed);
        }
        if !self.activate_run(job, run_key).await? {
            let skipped = RunEnd {
                status: RunStatus::Skipped,
                reason: Some("previous run active"),
                final_message: None,
            };
            self.store
                .finish_run(&job.job_id, run_key, skipped, now)
                .await?;
            tracing::info!(
                job_id = job.job_id,
                run_key,
                "run skipped: previous run active"
            );
            return Ok(Started::Skipped);
        }
        tracing::info!(job_id = job.job_id, run_key, "job run starting");
        match self.create_job_session(job, run_key, now).await {
            Ok(session_id) => Ok(Started::Running(session_id)),
            Err(error) => {
                tracing::warn!(%error, job_id = job.job_id, run_key, "job session not created");
                let reason = error.reason();
                self.report_failed_start(job, run_key, &reason).await?;
                Ok(Started::Failed(reason))
            }
        }
    }

    async fn create_job_session(
        &self,
        job: &Job,
        run_key: &str,
        now: OffsetDateTime,
    ) -> Result<String> {
        let binding = self
            .store
            .binding(&job.channel())
            .await?
            .ok_or_else(|| Error::refused("the channel is not connected"))?;
        let entry = self
            .create_session(CreateSession {
                binding: &binding,
                kind: SessionKind::Job,
                deployment_id: &job.deployment_id,
                root_id: None,
                run: Some(RunRef {
                    job_id: job.job_id.clone(),
                    run_key: run_key.to_owned(),
                }),
                ordinal: 1,
                title_time: now,
                first_message: Vec::new(),
                resources: Vec::new(),
            })
            .await?;
        self.store
            .set_run_session(&job.job_id, run_key, &entry.session_id)
            .await?;
        Ok(entry.session_id)
    }

    async fn report_failed_start(&self, job: &Job, run_key: &str, reason: &str) -> Result<()> {
        let detail = format!("session not created: {reason}");
        self.finish_run(
            &RunRef {
                job_id: job.job_id.clone(),
                run_key: run_key.to_owned(),
            },
            RunStatus::Failed,
            Some(&detail),
            None,
        )
        .await?;
        let Some(binding) = self.store.binding(&job.channel()).await? else {
            return Ok(());
        };
        let zone = time_zone(&job.timezone).unwrap_or_else(|| self.config.default_timezone.clone());
        let text = format!(
            "⚠️ A job run could not start ({}): {reason}",
            local(self.now(), &zone)
        );
        if let Err(error) = self.channel_notice(&binding, &text).await {
            tracing::warn!(%error, channel_id = job.channel_id, "notice not posted");
        }
        Ok(())
    }

    /// Makes the run the job's active one, unless another run is still active (a stale one is replaced).
    async fn activate_run(&self, job: &Job, run_key: &str) -> Result<bool> {
        let Some(current) = self.store.channel_job(&job.channel_id).await? else {
            return Ok(false);
        };
        if let Some(active) = &current.active_run
            && self.still_active(&job.job_id, active).await?
        {
            return Ok(false);
        }
        // whoever changed it meanwhile has just started a run
        Ok(self
            .store
            .activate_run(&job.job_id, current.active_run.as_deref(), run_key)
            .await?)
    }

    async fn still_active(&self, job_id: &str, run_key: &str) -> Result<bool> {
        let run = self.store.run(job_id, run_key).await?;
        let Some(run) = run.filter(|run| run.status == RunStatus::Running) else {
            return Ok(false);
        };
        let Some(session_id) = &run.session_id else {
            return Ok(run.started_at + START_LIMIT > self.now());
        };
        let session = self.store.session_entry(session_id).await?;
        Ok(session.is_some_and(|session| session.is_active()))
    }

    /// Disconnect: the active run is cancelled and its session interrupted; the job is deleted.
    pub async fn remove_job(&self, channel_id: &str) -> Result<()> {
        let Some(job) = self.store.channel_job(channel_id).await? else {
            return Ok(());
        };
        if let Some(run_key) = &job.active_run {
            let run = self.store.run(&job.job_id, run_key).await?;
            self.finish_run(
                &RunRef {
                    job_id: job.job_id.clone(),
                    run_key: run_key.clone(),
                },
                RunStatus::Cancelled,
                Some("disconnected"),
                None,
            )
            .await?;
            if let Some(session_id) = run.and_then(|run| run.session_id)
                && let Some(entry) = self.store.session_entry(&session_id).await?
                && entry.is_active()
                && let Err(error) = self.archive_session(&entry, "disconnected").await
            {
                tracing::warn!(%error, session_id, "job session not archived");
            }
        }
        Ok(self.store.delete_job(&job.job_id).await?)
    }
}

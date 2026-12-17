//! Jobs and their runs. Inserting a run claims its tick; a job has one active run at a time.

use time::OffsetDateTime;

use super::{Store, sessions::RunRef, text_enum};
use crate::platform::ChannelRef;

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct Job {
    pub job_id: String,
    pub team_id: String,
    pub channel_id: String,
    pub deployment_id: String,
    pub cron: String,
    pub timezone: String,
    pub enabled: bool,
    /// The key of the run that is active.
    pub active_run: Option<String>,
    pub updated_by: String,
    pub updated_at: OffsetDateTime,
}

impl Job {
    pub fn channel(&self) -> ChannelRef {
        ChannelRef {
            team_id: self.team_id.clone(),
            channel_id: self.channel_id.clone(),
        }
    }
}

text_enum! {
    RunStatus {
        Running = "running",
        Succeeded = "succeeded",
        Failed = "failed",
        Skipped = "skipped",
        Cancelled = "cancelled",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct JobRun {
    pub job_id: String,
    /// The scheduled time, or `manual-<time>`.
    pub run_key: String,
    pub team_id: String,
    pub channel_id: String,
    #[sqlx(try_from = "String")]
    pub status: RunStatus,
    pub reason: Option<String>,
    pub session_id: Option<String>,
    pub started_at: OffsetDateTime,
    pub ended_at: Option<OffsetDateTime>,
    /// The start of the run's final answer.
    pub final_message: Option<String>,
}

impl JobRun {
    pub fn key(&self) -> RunRef {
        RunRef {
            job_id: self.job_id.clone(),
            run_key: self.run_key.clone(),
        }
    }

    pub fn channel(&self) -> ChannelRef {
        ChannelRef {
            team_id: self.team_id.clone(),
            channel_id: self.channel_id.clone(),
        }
    }
}

/// How a run ended.
#[derive(Debug, Clone, Copy)]
pub struct RunEnd<'a> {
    pub status: RunStatus,
    pub reason: Option<&'a str>,
    pub final_message: Option<&'a str>,
}

impl Store {
    pub async fn jobs(&self) -> sqlx::Result<Vec<Job>> {
        sqlx::query_as("select * from teams_jobs order by job_id")
            .fetch_all(&self.pool)
            .await
    }

    pub async fn channel_job(&self, channel_id: &str) -> sqlx::Result<Option<Job>> {
        sqlx::query_as("select * from teams_jobs where channel_id = $1")
            .bind(channel_id)
            .fetch_optional(&self.pool)
            .await
    }

    /// Creates or changes the channel's job; an existing job keeps its ID and its active run.
    pub async fn save_job(&self, job: &Job) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_jobs
                 (job_id, team_id, channel_id, deployment_id, cron, timezone, enabled, updated_by, updated_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)
             on conflict (channel_id) do update set
                 deployment_id = excluded.deployment_id,
                 cron = excluded.cron,
                 timezone = excluded.timezone,
                 enabled = excluded.enabled,
                 updated_by = excluded.updated_by,
                 updated_at = excluded.updated_at",
        )
        .bind(&job.job_id)
        .bind(&job.team_id)
        .bind(&job.channel_id)
        .bind(&job.deployment_id)
        .bind(&job.cron)
        .bind(&job.timezone)
        .bind(job.enabled)
        .bind(&job.updated_by)
        .bind(job.updated_at)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn enable_job(
        &self,
        job_id: &str,
        enabled: bool,
        by: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_jobs set enabled = $2, updated_by = $3, updated_at = $4 where job_id = $1",
        )
        .bind(job_id)
        .bind(enabled)
        .bind(by)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn delete_job(&self, job_id: &str) -> sqlx::Result<()> {
        sqlx::query("delete from teams_jobs where job_id = $1")
            .bind(job_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Makes a run the job's active one if `seen` still is; `false` when another pod was faster.
    pub async fn activate_run(
        &self,
        job_id: &str,
        seen: Option<&str>,
        run_key: &str,
    ) -> sqlx::Result<bool> {
        let activated = sqlx::query(
            "update teams_jobs set active_run = $3
             where job_id = $1 and active_run is not distinct from $2",
        )
        .bind(job_id)
        .bind(seen)
        .bind(run_key)
        .execute(&self.pool)
        .await?;
        Ok(activated.rows_affected() == 1)
    }

    /// Claims a run; `false` when it is known already: another pod starts it.
    pub async fn claim_run(
        &self,
        job: &Job,
        run_key: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<bool> {
        let claimed = sqlx::query(
            "insert into teams_job_runs (job_id, run_key, team_id, channel_id, status, started_at)
             values ($1, $2, $3, $4, 'running', $5) on conflict do nothing",
        )
        .bind(&job.job_id)
        .bind(run_key)
        .bind(&job.team_id)
        .bind(&job.channel_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(claimed.rows_affected() == 1)
    }

    pub async fn run(&self, job_id: &str, run_key: &str) -> sqlx::Result<Option<JobRun>> {
        sqlx::query_as("select * from teams_job_runs where job_id = $1 and run_key = $2")
            .bind(job_id)
            .bind(run_key)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn latest_run(&self, job_id: &str) -> sqlx::Result<Option<JobRun>> {
        sqlx::query_as(
            "select * from teams_job_runs where job_id = $1 order by started_at desc limit 1",
        )
        .bind(job_id)
        .fetch_optional(&self.pool)
        .await
    }

    /// Runs that started before a moment and have not ended.
    pub async fn running_since(&self, before: OffsetDateTime) -> sqlx::Result<Vec<JobRun>> {
        sqlx::query_as("select * from teams_job_runs where status = 'running' and started_at <= $1")
            .bind(before)
            .fetch_all(&self.pool)
            .await
    }

    pub async fn set_run_session(
        &self,
        job_id: &str,
        run_key: &str,
        session_id: &str,
    ) -> sqlx::Result<()> {
        sqlx::query("update teams_job_runs set session_id = $3 where job_id = $1 and run_key = $2")
            .bind(job_id)
            .bind(run_key)
            .bind(session_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Ends a run and frees its job; `false` when the run had ended before, so one caller handles the end. That a
    /// run failed is still to be told.
    pub async fn finish_run(
        &self,
        job_id: &str,
        run_key: &str,
        end: RunEnd<'_>,
        now: OffsetDateTime,
    ) -> sqlx::Result<bool> {
        let mut transaction = self.pool.begin().await?;
        let finished = sqlx::query(
            "update teams_job_runs set
                 status = $3, reason = $4, final_message = $5, ended_at = $6, untold = $3 = 'failed'
             where job_id = $1 and run_key = $2 and status = 'running'",
        )
        .bind(job_id)
        .bind(run_key)
        .bind(end.status.as_str())
        .bind(end.reason)
        .bind(end.final_message)
        .bind(now)
        .execute(&mut *transaction)
        .await?;
        sqlx::query(
            "update teams_jobs set active_run = null where job_id = $1 and active_run = $2",
        )
        .bind(job_id)
        .bind(run_key)
        .execute(&mut *transaction)
        .await?;
        transaction.commit().await?;
        Ok(finished.rows_affected() == 1)
    }

    /// Failed runs the channel has not heard of, unless a pod is telling it.
    pub async fn untold_runs(&self, now: OffsetDateTime) -> sqlx::Result<Vec<JobRun>> {
        sqlx::query_as(
            "select * from teams_job_runs
             where untold and (telling_until is null or telling_until <= $1) order by ended_at",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await
    }

    /// Takes the right to tell the channel that the run failed; `None` when that was done or another pod does it.
    pub async fn claim_telling(
        &self,
        run: &RunRef,
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> sqlx::Result<Option<JobRun>> {
        sqlx::query_as(
            "update teams_job_runs set telling_until = $4
             where job_id = $1 and run_key = $2 and untold and (telling_until is null or telling_until <= $3)
             returning *",
        )
        .bind(&run.job_id)
        .bind(&run.run_key)
        .bind(now)
        .bind(until)
        .fetch_optional(&self.pool)
        .await
    }

    /// Telling the channel did not work; the next attempt comes at `next`.
    pub async fn put_off_telling(&self, run: &RunRef, next: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_job_runs set telling_until = $3 where job_id = $1 and run_key = $2",
        )
        .bind(&run.job_id)
        .bind(&run.run_key)
        .bind(next)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The channel knows that the run failed.
    pub async fn set_told(&self, run: &RunRef) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_job_runs set untold = false, telling_until = null
             where job_id = $1 and run_key = $2",
        )
        .bind(&run.job_id)
        .bind(&run.run_key)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Keeps the latest runs of every job.
    pub async fn prune_runs(&self, kept: i64) -> sqlx::Result<()> {
        sqlx::query(
            "delete from teams_job_runs as run using (
                 select job_id, run_key, row_number() over (partition by job_id order by started_at desc) as place
                 from teams_job_runs
             ) as ranked
             where run.job_id = ranked.job_id and run.run_key = ranked.run_key and ranked.place > $1
               and run.status <> 'running'",
        )
        .bind(kept)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

//! Sessions started for Teams: where they belong, how far they are relayed, and which pod follows them.

use time::OffsetDateTime;

use super::{Store, text_enum};
use crate::platform::ChannelRef;

text_enum! {
    SessionKind {
        Conversation = "conversation",
        Job = "job",
    }
}

text_enum! {
    SessionState {
        Active = "active",
        Ended = "ended",
        /// Ended by Switchboard, without a notice in the thread.
        Archived = "archived",
    }
}

/// The run a job session carries out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRef {
    pub job_id: String,
    pub run_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct SessionEntry {
    pub session_id: String,
    pub team_id: String,
    pub channel_id: String,
    #[sqlx(try_from = "String")]
    pub kind: SessionKind,
    /// The thread the session owns; absent for background sessions.
    pub root_id: Option<String>,
    pub job_id: Option<String>,
    pub run_key: Option<String>,
    pub deployment_id: String,
    /// 1, 2, … among the sessions of its thread.
    pub ordinal: i32,
    #[sqlx(try_from = "String")]
    pub state: SessionState,
    pub end_reason: Option<String>,
    pub ended_at: Option<OffsetDateTime>,
    /// `seq` of the last event that needs no second look.
    pub watermark: i64,
    pub lease_owner: Option<String>,
    pub lease_until: Option<OffsetDateTime>,
    pub working_message_id: Option<String>,
    /// Why Switchboard itself is stopping the session.
    pub stopping: Option<String>,
    pub created_at: OffsetDateTime,
    pub last_activity: OffsetDateTime,
}

impl SessionEntry {
    pub fn channel(&self) -> ChannelRef {
        ChannelRef {
            team_id: self.team_id.clone(),
            channel_id: self.channel_id.clone(),
        }
    }

    pub fn run(&self) -> Option<RunRef> {
        Some(RunRef {
            job_id: self.job_id.clone()?,
            run_key: self.run_key.clone()?,
        })
    }

    pub fn is_active(&self) -> bool {
        self.state == SessionState::Active
    }
}

/// What became of a lease that should go on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewal {
    Renewed,
    /// The session is over; nobody else follows it.
    Ended,
    /// Another pod follows the session now.
    Lost,
}

impl Store {
    /// Records a new session; `entry` names the pod that follows it from the start.
    pub async fn insert_session(&self, entry: &SessionEntry) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_sessions
                 (session_id, team_id, channel_id, kind, root_id, job_id, run_key, deployment_id, ordinal, state,
                  watermark, lease_owner, lease_until, created_at, last_activity)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15)",
        )
        .bind(&entry.session_id)
        .bind(&entry.team_id)
        .bind(&entry.channel_id)
        .bind(entry.kind.as_str())
        .bind(&entry.root_id)
        .bind(&entry.job_id)
        .bind(&entry.run_key)
        .bind(&entry.deployment_id)
        .bind(entry.ordinal)
        .bind(entry.state.as_str())
        .bind(entry.watermark)
        .bind(&entry.lease_owner)
        .bind(entry.lease_until)
        .bind(entry.created_at)
        .bind(entry.last_activity)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn session_entry(&self, session_id: &str) -> sqlx::Result<Option<SessionEntry>> {
        sqlx::query_as("select * from teams_sessions where session_id = $1")
            .bind(session_id)
            .fetch_optional(&self.pool)
            .await
    }

    /// The session that carries out a run.
    pub async fn run_session(&self, run: &RunRef) -> sqlx::Result<Option<SessionEntry>> {
        sqlx::query_as("select * from teams_sessions where job_id = $1 and run_key = $2")
            .bind(&run.job_id)
            .bind(&run.run_key)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn thread_sessions(
        &self,
        channel_id: &str,
        root_id: &str,
    ) -> sqlx::Result<Vec<SessionEntry>> {
        sqlx::query_as(
            "select * from teams_sessions where channel_id = $1 and root_id = $2 order by created_at",
        )
        .bind(channel_id)
        .bind(root_id)
        .fetch_all(&self.pool)
        .await
    }

    pub async fn active_sessions_of(&self, channel_id: &str) -> sqlx::Result<Vec<SessionEntry>> {
        sqlx::query_as("select * from teams_sessions where channel_id = $1 and state = 'active'")
            .bind(channel_id)
            .fetch_all(&self.pool)
            .await
    }

    /// Sessions nobody follows although something may have happened in them.
    pub async fn unfollowed_sessions(
        &self,
        active_since: OffsetDateTime,
        now: OffsetDateTime,
    ) -> sqlx::Result<Vec<SessionEntry>> {
        sqlx::query_as(
            "select * from teams_sessions
             where state = 'active' and last_activity >= $1 and (lease_owner is null or lease_until <= $2)
             order by last_activity",
        )
        .bind(active_since)
        .bind(now)
        .fetch_all(&self.pool)
        .await
    }

    /// Sessions without a thread: job sessions that never became conversations, and superfluous ones.
    pub async fn background_sessions(&self) -> sqlx::Result<Vec<SessionEntry>> {
        sqlx::query_as("select * from teams_sessions where root_id is null")
            .fetch_all(&self.pool)
            .await
    }

    pub async fn touch_session(&self, session_id: &str, now: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_sessions set last_activity = greatest(last_activity, $2) where session_id = $1",
        )
        .bind(session_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Moves the session into a thread, or (`None`) out of it.
    pub async fn set_session_thread(
        &self,
        session_id: &str,
        root_id: Option<&str>,
    ) -> sqlx::Result<Option<SessionEntry>> {
        sqlx::query_as("update teams_sessions set root_id = $2 where session_id = $1 returning *")
            .bind(session_id)
            .bind(root_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn set_stopping(&self, session_id: &str, why: &str) -> sqlx::Result<()> {
        sqlx::query("update teams_sessions set stopping = $2 where session_id = $1")
            .bind(session_id)
            .bind(why)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The session goes on after all, if this is still why it was to stop.
    pub async fn clear_stopping(&self, session_id: &str, why: &str) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_sessions set stopping = null where session_id = $1 and stopping = $2",
        )
        .bind(session_id)
        .bind(why)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Ends an active session; `None` when it had ended already, so one caller handles the end.
    pub async fn end_session_entry(
        &self,
        session_id: &str,
        state: SessionState,
        reason: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<Option<SessionEntry>> {
        sqlx::query_as(
            "update teams_sessions set
                 state = $2, end_reason = $3, ended_at = $4, lease_owner = null, lease_until = null
             where session_id = $1 and state = 'active'
             returning *",
        )
        .bind(session_id)
        .bind(state.as_str())
        .bind(reason)
        .bind(now)
        .fetch_optional(&self.pool)
        .await
    }

    /// Records the "working…" message; `false` when one is shown already or the session ended.
    pub async fn set_working_message(
        &self,
        session_id: &str,
        message_id: &str,
    ) -> sqlx::Result<bool> {
        let set = sqlx::query(
            "update teams_sessions set working_message_id = $2
             where session_id = $1 and working_message_id is null and state = 'active'",
        )
        .bind(session_id)
        .bind(message_id)
        .execute(&self.pool)
        .await?;
        Ok(set.rows_affected() == 1)
    }

    /// Takes the "working…" message away; exactly one caller gets it.
    pub async fn take_working_message(&self, session_id: &str) -> sqlx::Result<Option<String>> {
        sqlx::query_scalar(
            "update teams_sessions as session set working_message_id = null
             from (select session_id, working_message_id from teams_sessions
                   where session_id = $1 and working_message_id is not null for update) as shown
             where session.session_id = shown.session_id
             returning shown.working_message_id",
        )
        .bind(session_id)
        .fetch_optional(&self.pool)
        .await
    }

    /// How many messages of the answer to this turn's end are posted.
    pub async fn posted_parts(&self, session_id: &str, seq: i64) -> sqlx::Result<usize> {
        let parts: Option<i32> = sqlx::query_scalar(
            "select answer_parts from teams_sessions where session_id = $1 and answer_seq = $2",
        )
        .bind(session_id)
        .bind(seq)
        .fetch_optional(&self.pool)
        .await?;
        Ok(parts.map_or(0, |parts| usize::try_from(parts).unwrap_or(0)))
    }

    /// One more message of the answer is posted.
    pub async fn count_posted_part(&self, session_id: &str, seq: i64) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_sessions set
                 answer_parts = case when answer_seq = $2 then answer_parts else 0 end + 1,
                 answer_seq = $2
             where session_id = $1",
        )
        .bind(session_id)
        .bind(seq)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Takes or keeps the lease of an active session; `None` when another pod holds it.
    pub async fn acquire_lease(
        &self,
        session_id: &str,
        pod: &str,
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> sqlx::Result<Option<SessionEntry>> {
        sqlx::query_as(
            "update teams_sessions set lease_owner = $2, lease_until = $4
             where session_id = $1 and state = 'active'
               and (lease_owner is null or lease_owner = $2 or lease_until <= $3)
             returning *",
        )
        .bind(session_id)
        .bind(pod)
        .bind(now)
        .bind(until)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn renew_lease(
        &self,
        session_id: &str,
        pod: &str,
        until: OffsetDateTime,
    ) -> sqlx::Result<Renewal> {
        let renewed = sqlx::query(
            "update teams_sessions set lease_until = $3
             where session_id = $1 and lease_owner = $2 and state = 'active'",
        )
        .bind(session_id)
        .bind(pod)
        .bind(until)
        .execute(&self.pool)
        .await?;
        if renewed.rows_affected() == 1 {
            return Ok(Renewal::Renewed);
        }
        let active = self
            .session_entry(session_id)
            .await?
            .is_some_and(|entry| entry.is_active());
        Ok(if active {
            Renewal::Lost
        } else {
            Renewal::Ended
        })
    }

    pub async fn release_lease(&self, session_id: &str, pod: &str) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_sessions set lease_owner = null, lease_until = null
             where session_id = $1 and lease_owner = $2",
        )
        .bind(session_id)
        .bind(pod)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Events up to `seq` need no second look; only the pod that follows the session may say so.
    pub async fn advance_watermark(
        &self,
        session_id: &str,
        pod: &str,
        seq: i64,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_sessions set watermark = $3
             where session_id = $1 and lease_owner = $2 and watermark < $3",
        )
        .bind(session_id)
        .bind(pod)
        .bind(seq)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Deletes the record of a session, with its tool calls.
    pub async fn delete_session_entry(&self, session_id: &str) -> sqlx::Result<()> {
        let mut transaction = self.pool.begin().await?;
        for table in ["teams_tool_calls", "teams_sessions"] {
            let statement = format!("delete from {table} where session_id = $1");
            sqlx::query(sqlx::AssertSqlSafe(statement))
                .bind(session_id)
                .execute(&mut *transaction)
                .await?;
        }
        transaction.commit().await
    }
}

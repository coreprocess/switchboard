//! Calls of Switchboard's tools. Inserting the row is the right to carry the call out, so it happens once.

use time::OffsetDateTime;

use super::{Store, text_enum};

text_enum! {
    CallStatus {
        Started = "started",
        /// A `wait` call; it is answered when the wait ends.
        Waiting = "waiting",
        Done = "done",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct ToolCall {
    pub session_id: String,
    pub event_id: String,
    pub tool: String,
    #[sqlx(try_from = "String")]
    pub status: CallStatus,
    pub result: Option<String>,
    pub is_error: bool,
    /// When the result reached the session.
    pub answered_at: Option<OffsetDateTime>,
    pub started_at: OffsetDateTime,
}

/// A thread a `wait` call watches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    pub channel_id: String,
    pub root_id: String,
}

/// Which `wait` calls to end.
#[derive(Debug, Clone, Copy)]
pub enum Waiting<'a> {
    Due(OffsetDateTime),
    Watching(&'a Watched),
    Session(&'a str),
}

const COLUMNS: &str =
    "session_id, event_id, tool, status, result, is_error, answered_at, started_at";

impl Store {
    /// Whether the caller may carry the call out: nobody has started it before.
    pub async fn start_call(
        &self,
        session_id: &str,
        event_id: &str,
        tool: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<bool> {
        let inserted = sqlx::query(
            "insert into teams_tool_calls (session_id, event_id, tool, status, started_at)
             values ($1, $2, $3, 'started', $4) on conflict do nothing",
        )
        .bind(session_id)
        .bind(event_id)
        .bind(tool)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(inserted.rows_affected() == 1)
    }

    pub async fn call(&self, session_id: &str, event_id: &str) -> sqlx::Result<Option<ToolCall>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {COLUMNS} from teams_tool_calls where session_id = $1 and event_id = $2"
        )))
        .bind(session_id)
        .bind(event_id)
        .fetch_optional(&self.pool)
        .await
    }

    /// Stores a started call's result; `None` when someone else finished it.
    pub async fn finish_call(
        &self,
        session_id: &str,
        event_id: &str,
        result: &str,
        is_error: bool,
    ) -> sqlx::Result<Option<ToolCall>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "update teams_tool_calls set status = 'done', result = $3, is_error = $4
             where session_id = $1 and event_id = $2 and status = 'started'
             returning {COLUMNS}"
        )))
        .bind(session_id)
        .bind(event_id)
        .bind(result)
        .bind(is_error)
        .fetch_optional(&self.pool)
        .await
    }

    pub async fn start_wait(
        &self,
        session_id: &str,
        event_id: &str,
        until: OffsetDateTime,
        watched: Option<&Watched>,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_tool_calls set
                 status = 'waiting', wait_until = $3, wait_channel_id = $4, wait_root_id = $5
             where session_id = $1 and event_id = $2 and status = 'started'",
        )
        .bind(session_id)
        .bind(event_id)
        .bind(until)
        .bind(watched.map(|thread| &thread.channel_id))
        .bind(watched.map(|thread| &thread.root_id))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Ends waits with a result; every wait is ended by one caller only, who gets it back.
    pub async fn end_waits(
        &self,
        waiting: Waiting<'_>,
        result: &str,
    ) -> sqlx::Result<Vec<ToolCall>> {
        let condition = match waiting {
            Waiting::Due(_) => "wait_until <= $2",
            Waiting::Watching(_) => "wait_channel_id = $2 and wait_root_id = $3",
            Waiting::Session(_) => "session_id = $2",
        };
        let query = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "update teams_tool_calls set status = 'done', result = $1
             where status = 'waiting' and {condition}
             returning {COLUMNS}"
        )))
        .bind(result);
        let query = match waiting {
            Waiting::Due(now) => query.bind(now),
            Waiting::Watching(thread) => query.bind(&thread.channel_id).bind(&thread.root_id),
            Waiting::Session(session_id) => query.bind(session_id),
        };
        query.fetch_all(&self.pool).await
    }

    pub async fn set_answered(
        &self,
        session_id: &str,
        event_id: &str,
        now: OffsetDateTime,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_tool_calls set answered_at = $3
             where session_id = $1 and event_id = $2 and answered_at is null",
        )
        .bind(session_id)
        .bind(event_id)
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Ended waits whose result has not reached its session yet (sending it failed, or its pod died).
    pub async fn unanswered_waits(&self) -> sqlx::Result<Vec<ToolCall>> {
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select {COLUMNS} from teams_tool_calls as call
             where status = 'done' and answered_at is null and wait_until is not null
               and exists (select from teams_sessions as session
                           where session.session_id = call.session_id and session.state = 'active')"
        )))
        .fetch_all(&self.pool)
        .await
    }

    pub async fn prune_calls(&self, before: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query("delete from teams_tool_calls where started_at < $1")
            .bind(before)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

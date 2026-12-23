//! Loops: messages agents set to come back to themselves. Every pod looks for ticks that are due; the locks decide
//! which one hands a tick over.

use std::collections::BTreeSet;

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    id::{Kind, new_id},
    message::{NewMessage, Sender},
    repeat::{Loop, MAX_LOOP_MESSAGE_CHARS, Rhythm, earliest_after},
};
use time::OffsetDateTime;

use crate::{
    Db,
    agents::{By, lock, lock_by},
    commit,
    events::EventLog,
    messages::{deliver, tell},
};

#[derive(FromRow)]
struct Row {
    id: String,
    agent_id: String,
    message: String,
    rhythm: Json<Rhythm>,
    next_at: OffsetDateTime,
    last_at: Option<OffsetDateTime>,
    created_at: OffsetDateTime,
}

impl From<Row> for Loop {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            agent_id: row.agent_id,
            message: row.message,
            rhythm: row.rhythm.0,
            next_at: row.next_at.into(),
            last_at: row.last_at.map(Into::into),
            created_at: row.created_at.into(),
        }
    }
}

const SELECT: &str =
    "select id, agent_id, message, rhythm, next_at, last_at, created_at from loops";

/// What became of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    /// The agent has the message.
    Delivered,
    /// The agent still works, cannot work or was stopped, or the last tick is too recent: this one is left out.
    Skipped,
    /// Another pod was faster, or the loop ended.
    Gone,
}

fn check_message(message: &str) -> Result<()> {
    let chars = message.trim().chars().count();
    if (1..=MAX_LOOP_MESSAGE_CHARS).contains(&chars) {
        return Ok(());
    }
    Err(Error::invalid(format!(
        "message: 1 to {MAX_LOOP_MESSAGE_CHARS} characters"
    )))
}

impl Db {
    /// Loops of these agents, the next tick first.
    pub async fn loops(&self, agent_ids: &[String]) -> Result<Vec<Loop>> {
        let query = format!("{SELECT} where agent_id = any($1) order by next_at, id");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(agent_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Loop::from).collect())
    }

    /// Sets a new loop. How often it may come back is checked by the caller (`Rhythm::validate`).
    pub async fn create_loop(
        &self,
        agent_id: &str,
        message: &str,
        rhythm: &Rhythm,
        by: By<'_>,
    ) -> Result<Loop> {
        check_message(message)?;
        let next = rhythm.next_after(Timestamp::now())?;
        let mut tx = self.begin().await?;
        lock_by(&mut tx, &BTreeSet::from([agent_id.to_owned()]), by).await?;
        let row: Row = sqlx::query_as(
            "insert into loops (id, agent_id, message, rhythm, next_at) values ($1, $2, $3, $4, $5)
             returning id, agent_id, message, rhythm, next_at, last_at, created_at",
        )
        .bind(new_id(Kind::Loop))
        .bind(agent_id)
        .bind(message.trim())
        .bind(Json(rhythm))
        .bind(OffsetDateTime::from(next))
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::internal)?;
        commit(tx).await?;
        Ok(row.into())
    }

    /// Changes a loop of the agent; its next tick follows from now.
    pub async fn update_loop(
        &self,
        agent_id: &str,
        id: &str,
        message: &str,
        rhythm: &Rhythm,
        by: By<'_>,
    ) -> Result<Loop> {
        check_message(message)?;
        let next = rhythm.next_after(Timestamp::now())?;
        let mut tx = self.begin().await?;
        lock_by(&mut tx, &BTreeSet::from([agent_id.to_owned()]), by).await?;
        let row: Option<Row> = sqlx::query_as(
            "update loops set message = $3, rhythm = $4, next_at = $5 where id = $1 and agent_id = $2
             returning id, agent_id, message, rhythm, next_at, last_at, created_at",
        )
        .bind(id)
        .bind(agent_id)
        .bind(message.trim())
        .bind(Json(rhythm))
        .bind(OffsetDateTime::from(next))
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        commit(tx).await?;
        row.map(Loop::from)
            .ok_or_else(|| Error::not_found("the loop"))
    }

    /// Ends a loop of the agent; says whether there was one.
    pub async fn end_loop(&self, agent_id: &str, id: &str, by: By<'_>) -> Result<bool> {
        let mut tx = self.begin().await?;
        lock_by(&mut tx, &BTreeSet::from([agent_id.to_owned()]), by).await?;
        let done = sqlx::query("delete from loops where id = $1 and agent_id = $2")
            .bind(id)
            .bind(agent_id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        commit(tx).await?;
        Ok(done.rows_affected() == 1)
    }

    /// Loops with a tick that is due: their agents and IDs.
    pub async fn due_loops(&self, limit: i64) -> Result<Vec<(String, String)>> {
        sqlx::query_as(
            "select agent_id, id from loops where next_at <= now() order by next_at limit $1",
        )
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Hands the tick over, or leaves it out. Ticks that were missed count as one, and less than `min_minutes` after the
    /// last one none is due, whatever held when the loop was set. A loop whose time never comes again ends, and the
    /// agent is told.
    pub async fn tick_loop(&self, agent_id: &str, id: &str, min_minutes: u32) -> Result<Tick> {
        let mut tx = self.begin().await?;
        let agent = match lock(&mut tx, agent_id).await {
            Err(Error::NotFound(_)) => return Ok(Tick::Gone),
            agent => agent?,
        };
        let query = format!("{SELECT} where id = $1 and next_at <= now() for update");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let Some(row) = row else {
            return Ok(Tick::Gone);
        };
        // the clock that also says when a tick is due, and that `last_at` comes from
        let now: OffsetDateTime = sqlx::query_scalar("select now()")
            .fetch_one(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let now = Timestamp::from(now);
        let last = row.last_at.map(Timestamp::from);
        let is_due = last.is_none_or(|last| earliest_after(last, min_minutes) <= now);
        let is_free = is_due && agent.can_be_woken();
        let last = if is_free { Some(now) } else { last };
        let next = row.rhythm.next_tick(now, last, min_minutes).ok();
        if let Some(next) = next {
            sqlx::query(
                "update loops set next_at = $2, last_at = case when $3 then now() else last_at end where id = $1",
            )
            .bind(id)
            .bind(OffsetDateTime::from(next))
            .bind(is_free)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        } else {
            sqlx::query("delete from loops where id = $1")
                .bind(id)
                .execute(&mut *tx)
                .await
                .map_err(Error::internal)?;
        }
        let mut log = EventLog::of(&agent);
        if is_free {
            let from = Sender::Loop {
                loop_id: id.to_owned(),
            };
            let message = NewMessage::text(from, row.message.as_str());
            deliver(&mut tx, &mut log, &agent, &message).await?;
        }
        if next.is_none() {
            let from = Sender::Switchboard {
                notice: "loop-ended".to_owned(),
            };
            let text = format!(
                "Your loop {id} ended, since its time never comes again. Its message was:\n{}",
                row.message
            );
            tell(&mut tx, &mut log, &agent, &NewMessage::text(from, text)).await?;
        }
        log.close(&mut tx).await?;
        commit(tx).await?;
        Ok(if is_free {
            Tick::Delivered
        } else {
            Tick::Skipped
        })
    }

    /// Makes the loop's tick due now, as if the last one was long ago.
    #[cfg(feature = "testing")]
    pub async fn hurry_loop(&self, id: &str) -> Result<()> {
        sqlx::query(
            "update loops set next_at = now() - interval '1 second', last_at = null where id = $1",
        )
        .bind(id)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }
}

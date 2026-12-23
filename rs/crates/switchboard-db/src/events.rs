//! Reading and appending the events of agents.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    event::{Event, EventBody},
    id::{Kind, new_id},
    service::{EventQuery, Order, Signal},
};
use time::OffsetDateTime;

use crate::{Db, agents::Locked, wake::notify};

const MAX_EVENTS: i64 = 1_000;

#[derive(FromRow)]
pub(crate) struct EventRow {
    id: String,
    agent_id: String,
    seq: i64,
    body: Json<EventBody>,
    created_at: OffsetDateTime,
    read_at: Option<OffsetDateTime>,
}

impl From<EventRow> for Event {
    fn from(row: EventRow) -> Self {
        Self {
            id: row.id,
            agent_id: row.agent_id,
            seq: row.seq,
            created_at: row.created_at.into(),
            read_at: row.read_at.map(Into::into),
            body: row.body.0,
        }
    }
}

impl Db {
    pub async fn events(&self, agent_id: &str, query: &EventQuery) -> Result<Vec<Event>> {
        let order = match query.order {
            Order::OldestFirst => "asc",
            Order::NewestFirst => "desc",
        };
        let limit = if query.limit <= 0 {
            MAX_EVENTS
        } else {
            query.limit.min(MAX_EVENTS)
        };
        let sql = format!(
            "select id, agent_id, seq, body, created_at, read_at from events
             where agent_id = $1 and seq > coalesce($2, 0) and ($3::bigint is null or seq < $3)
               and (cardinality($4::text[]) = 0 or type = any($4))
             order by seq {order} limit $5"
        );
        let rows: Vec<EventRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(agent_id)
            .bind(query.after_seq)
            .bind(query.before_seq)
            .bind(&query.types)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Event::from).collect())
    }

    /// The number of the latest of these events of the agent, by their IDs. A call that turned out to need a person
    /// after it was shown counts from then.
    pub async fn last_seq_of(&self, agent_id: &str, event_ids: &[String]) -> Result<Option<i64>> {
        sqlx::query_scalar(
            "select max(seq) from events where agent_id = $1
                and (id = any($2) or (type = 'call.approval_needed' and body->>'call_id' = any($2)))",
        )
        .bind(agent_id)
        .bind(event_ids)
        .fetch_one(&self.pool)
        .await
        .map_err(Error::internal)
    }
}

/// Appends events to an agent whose row the transaction has locked: the numbers stay free of gaps and appear in the
/// order of the commits.
pub(crate) struct EventLog {
    signal: Signal,
    seq: i64,
    first: i64,
    /// Someone has to look although there is no new event.
    touched: bool,
}

impl EventLog {
    pub(crate) fn of(agent: &Locked) -> Self {
        Self::new(&agent.crew_id, &agent.id, agent.last_seq)
    }

    pub(crate) fn new(crew_id: &str, agent_id: &str, last_seq: i64) -> Self {
        Self {
            signal: Signal {
                crew_id: crew_id.to_owned(),
                agent_id: agent_id.to_owned(),
            },
            seq: last_seq,
            first: last_seq,
            touched: false,
        }
    }

    pub(crate) async fn append(
        &mut self,
        tx: &mut sqlx::PgTransaction<'_>,
        body: &EventBody,
    ) -> Result<String> {
        let id = new_id(Kind::Event);
        self.append_as(tx, &id, body).await?;
        Ok(id)
    }

    /// The same with an ID that is known already.
    pub(crate) async fn append_as(
        &mut self,
        tx: &mut sqlx::PgTransaction<'_>,
        id: &str,
        body: &EventBody,
    ) -> Result<()> {
        self.seq += 1;
        sqlx::query(
            "insert into events (agent_id, seq, id, type, body, created_at) values ($1, $2, $3, $4, $5, $6)",
        )
        .bind(&self.signal.agent_id)
        .bind(self.seq)
        .bind(id)
        .bind(body.type_name())
        .bind(Json(body))
        // the clock of the statement, not of the transaction: a turn's events keep their distances
        .bind(OffsetDateTime::from(Timestamp::now()))
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Wakes everyone who follows the agent, also without a new event.
    pub(crate) const fn touch(&mut self) {
        self.touched = true;
    }

    /// Writes the last number back and wakes everyone who follows the agent; call it right before the commit.
    pub(crate) async fn close(self, tx: &mut sqlx::PgTransaction<'_>) -> Result<()> {
        if self.seq > self.first {
            sqlx::query("update agents set last_seq = $2 where id = $1")
                .bind(&self.signal.agent_id)
                .bind(self.seq)
                .execute(&mut **tx)
                .await
                .map_err(Error::internal)?;
        } else if !self.touched {
            return Ok(());
        }
        notify(tx, &self.signal).await
    }
}

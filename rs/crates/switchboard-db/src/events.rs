//! Reading and appending a session's events.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    event::{EventBody, SessionEvent},
    service::{EventQuery, Order},
    space::Person,
};
use time::OffsetDateTime;

use crate::{Db, wake::notify_events};

const MAX_EVENTS: i64 = 1_000;

#[derive(FromRow)]
pub(crate) struct EventRow {
    id: String,
    seq: i64,
    thread_id: Option<String>,
    body: Json<EventBody>,
    created_at: OffsetDateTime,
    processed_at: Option<OffsetDateTime>,
    sent_by: Option<Json<Person>>,
}

impl From<EventRow> for SessionEvent {
    fn from(row: EventRow) -> Self {
        Self {
            id: row.id,
            seq: row.seq,
            session_thread_id: row.thread_id,
            created_at: row.created_at.into(),
            processed_at: row.processed_at.map(Into::into),
            sent_by: row.sent_by.map(|person| person.0),
            body: row.body.0,
        }
    }
}

impl Db {
    pub async fn events(&self, session_id: &str, query: &EventQuery) -> Result<Vec<SessionEvent>> {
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
            "select id, seq, thread_id, body, created_at, processed_at, sent_by from events
             where session_id = $1 and seq > coalesce($2, 0) and ($3::bigint is null or seq < $3)
               and (cardinality($4::text[]) = 0 or type = any($4))
             order by seq {order} limit $5"
        );
        let rows: Vec<EventRow> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(session_id)
            .bind(query.after_seq)
            .bind(query.before_seq)
            .bind(&query.types)
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(SessionEvent::from).collect())
    }
}

/// Appends events to a session whose row the transaction has locked: the numbers stay free of gaps and appear in
/// the order of the commits.
pub(crate) struct EventLog {
    session_id: String,
    seq: i64,
    first: i64,
}

impl EventLog {
    pub(crate) const fn new(session_id: String, last_seq: i64) -> Self {
        Self {
            session_id,
            seq: last_seq,
            first: last_seq,
        }
    }

    pub(crate) async fn append(
        &mut self,
        tx: &mut sqlx::PgTransaction<'_>,
        id: &str,
        thread_id: Option<&str>,
        body: &EventBody,
        processed: bool,
    ) -> Result<()> {
        self.append_from(tx, id, thread_id, body, processed, None)
            .await
    }

    /// The same for an event a person sent.
    pub(crate) async fn append_from(
        &mut self,
        tx: &mut sqlx::PgTransaction<'_>,
        id: &str,
        thread_id: Option<&str>,
        body: &EventBody,
        processed: bool,
        sender: Option<&Person>,
    ) -> Result<()> {
        self.seq += 1;
        sqlx::query(
            "insert into events (session_id, seq, id, thread_id, type, body, created_at, processed_at, sent_by)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(&self.session_id)
        .bind(self.seq)
        .bind(id)
        .bind(thread_id)
        .bind(body.type_name())
        .bind(Json(body))
        // the clock of the statement, not of the transaction: a turn's events keep their distances
        .bind(OffsetDateTime::from(Timestamp::now()))
        .bind(processed.then(|| OffsetDateTime::from(Timestamp::now())))
        .bind(sender.map(Json))
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Writes the last number back and wakes everyone who follows the session; call it right before the commit.
    pub(crate) async fn close(self, tx: &mut sqlx::PgTransaction<'_>) -> Result<()> {
        if self.seq == self.first {
            return Ok(());
        }
        sqlx::query("update sessions set last_seq = $2, updated_at = now() where id = $1")
            .bind(&self.session_id)
            .bind(self.seq)
            .execute(&mut **tx)
            .await
            .map_err(Error::internal)?;
        notify_events(tx, &self.session_id).await
    }
}

//! Sessions as callers see them: creating, reading, messaging, archiving, deleting.

use std::collections::BTreeMap;

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    content::ContentBlock,
    environment::EnvironmentConfig,
    event::{Confirmation, EventBody, IncomingEvent, StopReason},
    id::{Kind, new_id},
    money::Usd,
    session::{Budget, Resource, Session, SessionAgent, SessionStatus, Usage},
    space::Person,
};
use time::OffsetDateTime;

use crate::{Db, events::EventLog, files::give_uploads};

/// A session with every reference resolved.
pub struct SessionRecord {
    /// A new one when absent.
    pub id: Option<String>,
    /// The workspace of the deployment it starts from.
    pub space_id: String,
    pub title: Option<String>,
    pub agent: SessionAgent,
    pub deployment_id: Option<String>,
    pub environment_id: String,
    pub environment: EnvironmentConfig,
    pub vault_ids: Vec<String>,
    pub resources: Vec<Resource>,
    pub budget: Option<Budget>,
    pub metadata: BTreeMap<String, String>,
    /// The session starts idle without one.
    pub first_message: Vec<ContentBlock>,
    /// Uploads for its sandbox.
    pub uploads: Vec<String>,
    /// Who sends the first message, when it is a person.
    pub sender: Option<Person>,
}

/// The sessions a person may see: all of the workspaces they read, and their own where they run agents.
#[derive(Debug, Clone, Default)]
pub struct Visible {
    pub person_id: String,
    pub read_all: Vec<String>,
    pub run: Vec<String>,
}

/// Which sessions a list shows.
#[derive(Debug, Clone, Default)]
pub struct SessionFilter {
    pub space_id: Option<String>,
    /// Everything when absent.
    pub visible: Option<Visible>,
    pub agent_id: Option<String>,
    pub deployment_id: Option<String>,
    /// Only sessions of these deployments.
    pub deployment_ids: Option<Vec<String>>,
    pub status: Option<SessionStatus>,
    pub with_archived: bool,
    /// Only sessions this person started (`metadata.created_by_id`).
    pub created_by_id: Option<String>,
    /// Only sessions created before this one (its time and ID): the next page.
    pub before: Option<(Timestamp, String)>,
    pub limit: i64,
}

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    title: Option<String>,
    status: String,
    stop_reason: Option<Json<StopReason>>,
    agent: Json<SessionAgent>,
    deployment_id: Option<String>,
    environment_id: String,
    environment: Json<EnvironmentConfig>,
    vault_ids: Vec<String>,
    resources: Json<Vec<Resource>>,
    budget_micros: Option<i64>,
    metadata: Json<BTreeMap<String, String>>,
    input_tokens: i64,
    cache_read_input_tokens: i64,
    cache_creation_input_tokens: i64,
    output_tokens: i64,
    list_cost_micros: i64,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    archived_at: Option<OffsetDateTime>,
}

impl TryFrom<Row> for Session {
    type Error = Error;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            status: SessionStatus::parse(&row.status).ok_or_else(|| {
                Error::internal(format!("unknown session status '{}'", row.status))
            })?,
            id: row.id,
            space_id: row.space_id,
            title: row.title,
            stop_reason: row.stop_reason.map(|reason| reason.0),
            agent: row.agent.0,
            deployment_id: row.deployment_id,
            environment_id: row.environment_id,
            environment: row.environment.0,
            vault_ids: row.vault_ids,
            resources: row.resources.0,
            budget: row.budget_micros.map(|micros| Budget {
                max_list_cost_usd: Usd::from_micros(micros),
            }),
            usage: Usage {
                input_tokens: row.input_tokens,
                cache_read_input_tokens: row.cache_read_input_tokens,
                cache_creation_input_tokens: row.cache_creation_input_tokens,
                output_tokens: row.output_tokens,
                list_cost_usd: Usd::from_micros(row.list_cost_micros),
            },
            metadata: row.metadata.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
            archived_at: row.archived_at.map(Into::into),
        })
    }
}

#[derive(FromRow)]
struct Locked {
    status: String,
    stop_reason: Option<Json<StopReason>>,
    archived_at: Option<OffsetDateTime>,
    last_seq: i64,
}

impl Db {
    pub async fn session(&self, id: &str) -> Result<Option<Session>> {
        let row: Option<Row> = sqlx::query_as("select * from sessions where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        row.map(Session::try_from).transpose()
    }

    /// Sessions, newest first.
    pub async fn sessions(&self, filter: &SessionFilter) -> Result<Vec<Session>> {
        let (before_time, before_id) = filter
            .before
            .as_ref()
            .map(|(time, id)| (OffsetDateTime::from(*time), id.as_str()))
            .unzip();
        let visible = filter.visible.as_ref();
        let rows: Vec<Row> = sqlx::query_as(
            "select * from sessions
             where ($1::text is null or agent_id = $1) and ($2::text is null or deployment_id = $2)
               and ($3::text is null or status = $3) and ($4 or archived_at is null)
               and ($5::timestamptz is null or (created_at, id) < ($5, $6))
               and ($7::text is null or metadata ->> 'created_by_id' = $7)
               and ($9::text is null or space_id = $9)
               and ($10::text is null or space_id = any($11)
                    or (space_id = any($12) and metadata ->> 'created_by_id' = $10))
               and ($13::text[] is null or deployment_id = any($13))
             order by created_at desc, id desc limit $8",
        )
        .bind(&filter.agent_id)
        .bind(&filter.deployment_id)
        .bind(filter.status.map(SessionStatus::as_str))
        .bind(filter.with_archived)
        .bind(before_time)
        .bind(before_id)
        .bind(&filter.created_by_id)
        .bind(filter.limit.clamp(1, 200))
        .bind(&filter.space_id)
        .bind(visible.map(|visible| &visible.person_id))
        .bind(visible.map(|visible| &visible.read_all))
        .bind(visible.map(|visible| &visible.run))
        .bind(&filter.deployment_ids)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        rows.into_iter().map(Session::try_from).collect()
    }

    pub async fn create_session(&self, record: &SessionRecord) -> Result<Session> {
        let id = record.id.clone().unwrap_or_else(|| new_id(Kind::Session));
        let starts = !record.first_message.is_empty();
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        sqlx::query(
            "insert into sessions (id, title, status, agent_id, agent, deployment_id, environment_id, environment,
                                   vault_ids, resources, budget_micros, metadata, space_id)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
        )
        .bind(&id)
        .bind(&record.title)
        .bind(if starts { "running" } else { "idle" })
        .bind(&record.agent.id)
        .bind(Json(&record.agent))
        .bind(&record.deployment_id)
        .bind(&record.environment_id)
        .bind(Json(&record.environment))
        .bind(&record.vault_ids)
        .bind(Json(&record.resources))
        .bind(record.budget.as_ref().map(|budget| budget.max_list_cost_usd.micros()))
        .bind(Json(&record.metadata))
        .bind(&record.space_id)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        sqlx::query(
            "insert into threads (id, session_id, agent, status) values ($1, $2, $3, 'idle')",
        )
        .bind(new_id(Kind::Thread))
        .bind(&id)
        .bind(Json(&record.agent))
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        give_uploads(&mut tx, &id, &record.uploads).await?;
        if starts {
            let mut log = EventLog::new(id.clone(), 0);
            let message = EventBody::UserMessage {
                content: record.first_message.clone(),
            };
            let sender = record.sender.as_ref();
            log.append_from(&mut tx, &new_id(Kind::Event), None, &message, false, sender)
                .await?;
            log.append(
                &mut tx,
                &new_id(Kind::Event),
                None,
                &EventBody::StatusRunning {},
                true,
            )
            .await?;
            log.close(&mut tx).await?;
        }
        tx.commit().await.map_err(Error::internal)?;
        self.session(&id)
            .await?
            .ok_or_else(|| Error::not_found("the session"))
    }

    /// See `SessionService::send`.
    pub async fn send(&self, session_id: &str, events: Vec<IncomingEvent>) -> Result<Vec<String>> {
        self.send_from(session_id, None, events, &[]).await
    }

    /// The same for events a person sends, with uploads for the session's sandbox.
    pub async fn send_from(
        &self,
        session_id: &str,
        sender: Option<&Person>,
        events: Vec<IncomingEvent>,
        uploads: &[String],
    ) -> Result<Vec<String>> {
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let session = lock(&mut tx, session_id).await?;
        if session.archived_at.is_some() || session.status == "terminated" {
            return Err(Error::conflict("the session has ended"));
        }
        give_uploads(&mut tx, session_id, uploads).await?;
        let mut log = EventLog::new(session_id.to_owned(), session.last_seq);
        let mut ids = Vec::with_capacity(events.len());
        let mut wanted = Wanted::default();
        for event in events {
            let id = new_id(Kind::Event);
            let waits = match &event {
                IncomingEvent::Message { content } => {
                    if content.is_empty() {
                        return Err(Error::invalid("a message needs content"));
                    }
                    wanted.message = true;
                    true
                }
                IncomingEvent::Interrupt {} => {
                    wanted.interrupt = true;
                    true
                }
                IncomingEvent::ToolConfirmation {
                    tool_use_id,
                    result,
                    deny_message,
                } => {
                    confirm(
                        &mut tx,
                        session_id,
                        tool_use_id,
                        *result,
                        deny_message.as_deref(),
                    )
                    .await?;
                    wanted.confirmation = true;
                    false
                }
                IncomingEvent::CustomToolResult {
                    custom_tool_use_id,
                    content,
                    is_error,
                } => {
                    answer(&mut tx, session_id, custom_tool_use_id, content, *is_error).await?;
                    wanted.result = true;
                    false
                }
            };
            log.append_from(&mut tx, &id, None, &event.into(), !waits, sender)
                .await?;
            ids.push(id);
        }
        if session.status == "idle" {
            let paused = matches!(
                session.stop_reason.as_deref(),
                Some(StopReason::RequiresAction { .. })
            );
            if wanted.interrupt && !paused {
                // nothing runs that could be interrupted; a message of the same request must not be stopped by it
                sqlx::query(
                    "update events set processed_at = now()
                     where session_id = $1 and type = 'user.interrupt' and processed_at is null",
                )
                .bind(session_id)
                .execute(&mut *tx)
                .await
                .map_err(Error::internal)?;
            }
            if wanted.starts(&mut tx, session_id, paused).await? {
                sqlx::query(
                    "update sessions set status = 'running', stop_reason = null where id = $1",
                )
                .bind(session_id)
                .execute(&mut *tx)
                .await
                .map_err(Error::internal)?;
                log.append(
                    &mut tx,
                    &new_id(Kind::Event),
                    None,
                    &EventBody::StatusRunning {},
                    true,
                )
                .await?;
            }
        }
        log.close(&mut tx).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(ids)
    }

    /// Ends an idle session for good and returns its sandbox, which the caller deletes.
    pub async fn archive_session(&self, id: &str) -> Result<Option<String>> {
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let session = lock(&mut tx, id).await?;
        if session.status == "running" {
            return Err(Error::conflict(
                "the session is running; interrupt it first",
            ));
        }
        if session.archived_at.is_none() {
            sqlx::query(
                "update sessions set status = 'terminated', archived_at = now() where id = $1",
            )
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
            let mut log = EventLog::new(id.to_owned(), session.last_seq);
            log.append(
                &mut tx,
                &new_id(Kind::Event),
                None,
                &EventBody::StatusTerminated {},
                true,
            )
            .await?;
            log.close(&mut tx).await?;
        }
        let sandbox = take_sandbox(&mut tx, id).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(sandbox)
    }

    /// Removes the session with everything it stored and returns its sandbox, which the caller deletes.
    pub async fn delete_session(&self, id: &str) -> Result<Option<String>> {
        let row: Option<(Option<String>, Json<Vec<Resource>>)> =
            sqlx::query_as("delete from sessions where id = $1 returning sandbox_id, resources")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(row.and_then(|(sandbox, _)| sandbox))
    }
}

/// What the events of one `send` ask for.
#[derive(Default)]
struct Wanted {
    message: bool,
    interrupt: bool,
    confirmation: bool,
    result: bool,
}

impl Wanted {
    /// Whether an idle session has something to do now. A paused session goes on when a person decided about a
    /// call, or when the last missing result arrived; messages wait until then.
    async fn starts(
        &self,
        tx: &mut sqlx::PgTransaction<'_>,
        session_id: &str,
        paused: bool,
    ) -> Result<bool> {
        if !paused {
            return Ok(self.message);
        }
        if self.confirmation || self.interrupt {
            return Ok(true);
        }
        if !self.result {
            return Ok(false);
        }
        let (missing,): (bool,) = sqlx::query_as(
            "select exists (select 1 from tool_calls
             where session_id = $1 and status in ('needs_result', 'needs_confirmation'))",
        )
        .bind(session_id)
        .fetch_one(&mut **tx)
        .await
        .map_err(Error::internal)?;
        Ok(!missing)
    }
}

async fn lock(tx: &mut sqlx::PgTransaction<'_>, id: &str) -> Result<Locked> {
    let row: Option<Locked> = sqlx::query_as(
        "select status, stop_reason, archived_at, last_seq from sessions where id = $1 for update",
    )
    .bind(id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Error::internal)?;
    row.ok_or_else(|| Error::not_found("the session"))
}

async fn take_sandbox(tx: &mut sqlx::PgTransaction<'_>, id: &str) -> Result<Option<String>> {
    let (sandbox,): (Option<String>,) =
        sqlx::query_as("select sandbox_id from sessions where id = $1")
            .bind(id)
            .fetch_one(&mut **tx)
            .await
            .map_err(Error::internal)?;
    sqlx::query(
        "update sessions set sandbox_id = null, sandbox_ready = false, hook_token_hash = null, placeholders = '{}'
         where id = $1",
    )
    .bind(id)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    Ok(sandbox)
}

async fn confirm(
    tx: &mut sqlx::PgTransaction<'_>,
    session_id: &str,
    call_id: &str,
    decision: Confirmation,
    message: Option<&str>,
) -> Result<()> {
    let refusal = match decision {
        Confirmation::Allow => None,
        Confirmation::Deny => Some(vec![ContentBlock::text(match message {
            Some(message) => format!("A person did not allow this call: {message}"),
            None => "A person did not allow this call.".to_owned(),
        })]),
    };
    let done = sqlx::query(
        "update tool_calls set status = case when $3 then 'done' else 'pending' end, result = $4, is_error = $3,
                finished_at = case when $3 then now() end
         where session_id = $1 and id = $2 and status = 'needs_confirmation'",
    )
    .bind(session_id)
    .bind(call_id)
    .bind(refusal.is_some())
    .bind(refusal.map(Json))
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict(format!(
            "the call {call_id} does not wait for a confirmation"
        )));
    }
    Ok(())
}

async fn answer(
    tx: &mut sqlx::PgTransaction<'_>,
    session_id: &str,
    call_id: &str,
    content: &[ContentBlock],
    is_error: bool,
) -> Result<()> {
    let done = sqlx::query(
        "update tool_calls set status = 'done', result = $3, is_error = $4, finished_at = now()
         where session_id = $1 and id = $2 and status = 'needs_result'",
    )
    .bind(session_id)
    .bind(call_id)
    .bind(Json(content))
    .bind(is_error)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    if done.rows_affected() == 0 {
        return Err(Error::conflict(format!(
            "the call {call_id} does not wait for a result"
        )));
    }
    Ok(())
}

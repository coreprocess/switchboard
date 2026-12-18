//! Running sessions: the lease, and the steps of a turn. Every step checks in its own transaction that this pod
//! still holds the lease, so a pod that lost it can write nothing any more.

use std::time::Duration;

use serde::{Serialize, de::DeserializeOwned};
use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    content::{ContentBlock, Message},
    event::{EventBody, StopReason},
    id::{Kind, new_id},
    session::{SessionAgent, Usage},
};

use crate::{Db, events::EventLog, files::put_shared};

/// One agent's conversation inside a session.
#[derive(Debug, Clone, PartialEq)]
pub struct Thread {
    pub id: String,
    /// The call that started it; absent for the main thread.
    pub tool_call_id: Option<String>,
    pub agent: SessionAgent,
    pub status: ThreadStatus,
    pub epoch: i32,
    pub context_tokens: i64,
}

impl Thread {
    /// How events name the thread: the main thread stays unnamed.
    pub fn event_id(&self) -> Option<&str> {
        self.tool_call_id.is_some().then_some(self.id.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadStatus {
    Running,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    /// A built-in tool that works in the sandbox.
    Toolset,
    Mcp,
    /// Answered by whoever uses the session.
    Custom,
    /// Subagents and the advisor.
    Platform,
}

impl CallKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Toolset => "toolset",
            Self::Mcp => "mcp",
            Self::Custom => "custom",
            Self::Platform => "platform",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    Pending,
    NeedsConfirmation,
    NeedsResult,
    Running,
    Done,
}

impl CallStatus {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::NeedsConfirmation => "needs_confirmation",
            Self::NeedsResult => "needs_result",
            Self::Running => "running",
            Self::Done => "done",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// Also the ID of the event that shows the call.
    pub id: String,
    pub thread_id: String,
    pub provider_call_id: String,
    pub kind: CallKind,
    pub mcp_server_name: Option<String>,
    pub name: String,
    pub input: serde_json::Value,
    pub status: CallStatus,
    pub result: Vec<ContentBlock>,
    pub is_error: bool,
}

#[derive(FromRow)]
struct ThreadRow {
    id: String,
    tool_call_id: Option<String>,
    agent: Json<SessionAgent>,
    status: String,
    epoch: i32,
    context_tokens: i64,
}

impl From<ThreadRow> for Thread {
    fn from(row: ThreadRow) -> Self {
        Self {
            id: row.id,
            tool_call_id: row.tool_call_id,
            agent: row.agent.0,
            status: if row.status == "running" {
                ThreadStatus::Running
            } else {
                ThreadStatus::Idle
            },
            epoch: row.epoch,
            context_tokens: row.context_tokens,
        }
    }
}

#[derive(FromRow)]
struct CallRow {
    id: String,
    thread_id: String,
    provider_call_id: String,
    kind: String,
    mcp_server_name: Option<String>,
    name: String,
    input: serde_json::Value,
    status: String,
    result: Option<Json<Vec<ContentBlock>>>,
    is_error: bool,
}

impl TryFrom<CallRow> for ToolCall {
    type Error = Error;

    fn try_from(row: CallRow) -> Result<Self> {
        let kind = match row.kind.as_str() {
            "toolset" => CallKind::Toolset,
            "mcp" => CallKind::Mcp,
            "custom" => CallKind::Custom,
            "platform" => CallKind::Platform,
            other => {
                return Err(Error::internal(format!(
                    "unknown kind of tool call '{other}'"
                )));
            }
        };
        let status = match row.status.as_str() {
            "pending" => CallStatus::Pending,
            "needs_confirmation" => CallStatus::NeedsConfirmation,
            "needs_result" => CallStatus::NeedsResult,
            "running" => CallStatus::Running,
            "done" => CallStatus::Done,
            other => {
                return Err(Error::internal(format!(
                    "unknown status of tool call '{other}'"
                )));
            }
        };
        Ok(Self {
            id: row.id,
            thread_id: row.thread_id,
            provider_call_id: row.provider_call_id,
            kind,
            mcp_server_name: row.mcp_server_name,
            name: row.name,
            input: row.input,
            status,
            result: row.result.map(|result| result.0).unwrap_or_default(),
            is_error: row.is_error,
        })
    }
}

/// What happens after a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Something arrived meanwhile: the session keeps running.
    GoOn,
    /// The session is idle and the lease released.
    Idle,
}

impl Db {
    /// Running sessions nobody runs: new ones, and those of pods that died.
    pub async fn orphaned_sessions(&self) -> Result<Vec<String>> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "select id from sessions where status = 'running' and (lease_until is null or lease_until < now())
             order by updated_at limit 200",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }

    /// Takes the lease of a running session if nobody holds it.
    pub async fn claim_session(&self, id: &str, owner: &str, lease: Duration) -> Result<bool> {
        let done = sqlx::query(
            "update sessions set lease_owner = $2, lease_until = now() + $3 * interval '1 second'
             where id = $1 and status = 'running' and (lease_until is null or lease_until < now())",
        )
        .bind(id)
        .bind(owner)
        .bind(lease.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(done.rows_affected() == 1)
    }

    /// Extends the lease; `false` when the session belongs to someone else (or is gone).
    pub async fn renew_session(&self, id: &str, owner: &str, lease: Duration) -> Result<bool> {
        let done = sqlx::query(
            "update sessions set lease_until = now() + $3 * interval '1 second' where id = $1 and lease_owner = $2",
        )
        .bind(id)
        .bind(owner)
        .bind(lease.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(done.rows_affected() == 1)
    }

    /// Gives a session back while it is still running, so another pod takes it over at once.
    pub async fn release_session(&self, id: &str, owner: &str) -> Result<()> {
        sqlx::query("update sessions set lease_owner = null, lease_until = null where id = $1 and lease_owner = $2")
            .bind(id)
            .bind(owner)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    pub async fn is_interrupted(&self, session_id: &str) -> Result<bool> {
        let (interrupted,): (bool,) = sqlx::query_as(
            "select exists (select 1 from events
             where session_id = $1 and processed_at is null and type = 'user.interrupt')",
        )
        .bind(session_id)
        .fetch_one(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(interrupted)
    }

    pub async fn threads(&self, session_id: &str) -> Result<Vec<Thread>> {
        let rows: Vec<ThreadRow> = sqlx::query_as(
            "select id, tool_call_id, agent, status, epoch, context_tokens from threads
             where session_id = $1 order by created_at, id",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Thread::from).collect())
    }

    /// What the thread's model sees.
    pub async fn transcript(&self, thread_id: &str) -> Result<Vec<Message>> {
        let rows: Vec<(Json<Message>,)> = sqlx::query_as(
            "select t.message from transcript t join threads h on h.id = t.thread_id and h.epoch = t.epoch
             where t.thread_id = $1 order by t.position",
        )
        .bind(thread_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(|(message,)| message.0).collect())
    }

    /// What `Step::set_prefix` kept.
    pub async fn prefix<T: DeserializeOwned>(&self, thread_id: &str) -> Result<Option<T>> {
        let (prefix,): (Option<String>,) =
            sqlx::query_as("select prefix::text from threads where id = $1")
                .bind(thread_id)
                .fetch_one(&self.pool)
                .await
                .map_err(Error::internal)?;
        prefix
            .map(|text| serde_json::from_str(&text).map_err(Error::internal))
            .transpose()
    }

    /// Calls whose results are not part of the thread's transcript yet, in the model's order.
    pub async fn open_calls(&self, thread_id: &str) -> Result<Vec<ToolCall>> {
        let rows: Vec<CallRow> = sqlx::query_as(
            "select id, thread_id, provider_call_id, kind, mcp_server_name, name, input, status, result, is_error
             from tool_calls where thread_id = $1 and not delivered order by position",
        )
        .bind(thread_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        rows.into_iter().map(ToolCall::try_from).collect()
    }

    /// Begins a step of a session this pod runs. `Conflict` when the lease is lost.
    pub async fn step(&self, session_id: &str, owner: &str) -> Result<Step> {
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let row: Option<(i64,)> = sqlx::query_as(
            "select last_seq from sessions where id = $1 and lease_owner = $2 for update",
        )
        .bind(session_id)
        .bind(owner)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let (last_seq,) = row.ok_or_else(|| Error::conflict("another pod runs the session now"))?;
        Ok(Step {
            tx,
            log: EventLog::new(session_id.to_owned(), last_seq),
            session_id: session_id.to_owned(),
        })
    }
}

/// Bound as text: sqlx sends other values as jsonb, which loses the order of keys.
fn json_text<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string(value).map_err(Error::internal)
}

/// Changes of one step; nothing happens until `commit`.
pub struct Step {
    tx: sqlx::PgTransaction<'static>,
    log: EventLog,
    session_id: String,
}

impl Step {
    pub async fn event(&mut self, thread: &Thread, body: &EventBody) -> Result<String> {
        let id = new_id(Kind::Event);
        self.log
            .append(&mut self.tx, &id, thread.event_id(), body, true)
            .await?;
        Ok(id)
    }

    /// Records a call and shows it as an event with the same ID.
    pub async fn new_call(
        &mut self,
        thread: &Thread,
        call: &ToolCall,
        body: &EventBody,
    ) -> Result<()> {
        sqlx::query(
            "insert into tool_calls (id, session_id, thread_id, provider_call_id, kind, mcp_server_name, name,
                                     input, status)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(&call.id)
        .bind(&self.session_id)
        .bind(&thread.id)
        .bind(&call.provider_call_id)
        .bind(call.kind.as_str())
        .bind(&call.mcp_server_name)
        .bind(&call.name)
        .bind(&call.input)
        .bind(call.status.as_str())
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        self.log
            .append(&mut self.tx, &call.id, thread.event_id(), body, true)
            .await
    }

    /// Marks a call as started. Whoever finds it in this state later knows that it may have had effects.
    pub async fn start_call(&mut self, call_id: &str) -> Result<()> {
        sqlx::query(
            "update tool_calls set status = 'running' where id = $1 and status = 'pending'",
        )
        .bind(call_id)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Stores the result of a call and shows it as an event.
    pub async fn finish_call(
        &mut self,
        thread: &Thread,
        call: &ToolCall,
        content: Vec<ContentBlock>,
        is_error: bool,
    ) -> Result<()> {
        let done = sqlx::query(
            "update tool_calls set status = 'done', result = $2, is_error = $3, finished_at = now()
             where id = $1 and status <> 'done'",
        )
        .bind(&call.id)
        .bind(Json(&content))
        .bind(is_error)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        if done.rows_affected() == 0 {
            return Ok(());
        }
        let body = match call.kind {
            CallKind::Mcp => EventBody::AgentMcpToolResult {
                mcp_tool_use_id: call.id.clone(),
                content,
                is_error,
            },
            CallKind::Toolset | CallKind::Platform => EventBody::AgentToolResult {
                tool_use_id: call.id.clone(),
                content,
                is_error,
            },
            // whoever answers a custom tool sends the result as an event of its own
            CallKind::Custom => return Ok(()),
        };
        self.event(thread, &body).await?;
        Ok(())
    }

    /// Stores a file of the sandbox for the people the session works for, and shows it as an event.
    pub async fn share_file(&mut self, thread: &Thread, name: &str, content: &[u8]) -> Result<()> {
        let file_id = put_shared(&mut self.tx, &self.session_id, name, content).await?;
        let body = EventBody::AgentFile {
            file_id,
            name: name.to_owned(),
            size_bytes: i64::try_from(content.len()).map_err(Error::internal)?,
        };
        self.event(thread, &body).await?;
        Ok(())
    }

    /// The results of the thread's calls are part of its transcript now.
    pub async fn deliver_results(&mut self, thread: &Thread) -> Result<()> {
        sqlx::query(
            "update tool_calls set delivered = true where thread_id = $1 and status = 'done' and not delivered",
        )
        .bind(&thread.id)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    pub async fn append_message(&mut self, thread: &Thread, message: &Message) -> Result<()> {
        sqlx::query(
            "insert into transcript (thread_id, epoch, position, message)
             select $1, $2, coalesce(max(position) + 1, 0), $3::json from transcript
             where thread_id = $1 and epoch = $2",
        )
        .bind(&thread.id)
        .bind(thread.epoch)
        .bind(json_text(message)?)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Replaces what the thread's model sees; the earlier messages stay stored.
    pub async fn restart_transcript(
        &mut self,
        thread: &mut Thread,
        messages: &[Message],
    ) -> Result<()> {
        thread.epoch += 1;
        thread.context_tokens = 0;
        sqlx::query(
            "update threads set epoch = $2, context_tokens = 0, prefix = null where id = $1",
        )
        .bind(&thread.id)
        .bind(thread.epoch)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        for message in messages {
            self.append_message(thread, message).await?;
        }
        Ok(())
    }

    /// Keeps what precedes the thread's messages in every request, until the transcript starts anew.
    pub async fn set_prefix<T: Serialize + Sync>(
        &mut self,
        thread: &Thread,
        prefix: &T,
    ) -> Result<()> {
        sqlx::query("update threads set prefix = $2::json where id = $1")
            .bind(&thread.id)
            .bind(json_text(prefix)?)
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Creates the thread of a subagent with its first message.
    pub async fn new_thread(
        &mut self,
        call_id: &str,
        agent: &SessionAgent,
        message: &Message,
    ) -> Result<Thread> {
        let thread = Thread {
            id: new_id(Kind::Thread),
            tool_call_id: Some(call_id.to_owned()),
            agent: agent.clone(),
            status: ThreadStatus::Running,
            epoch: 0,
            context_tokens: 0,
        };
        sqlx::query(
            "insert into threads (id, session_id, tool_call_id, agent, status) values ($1, $2, $3, $4, 'running')",
        )
        .bind(&thread.id)
        .bind(&self.session_id)
        .bind(call_id)
        .bind(Json(agent))
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        let body = EventBody::ThreadCreated {
            agent_name: agent.name.clone(),
            tool_use_id: call_id.to_owned(),
        };
        self.event(&thread, &body).await?;
        self.append_message(&thread, message).await?;
        Ok(thread)
    }

    pub async fn set_thread_status(
        &mut self,
        thread: &mut Thread,
        status: ThreadStatus,
    ) -> Result<()> {
        thread.status = status;
        sqlx::query("update threads set status = $2 where id = $1")
            .bind(&thread.id)
            .bind(match status {
                ThreadStatus::Running => "running",
                ThreadStatus::Idle => "idle",
            })
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Adds the usage of one model request to the session.
    pub async fn add_usage(&mut self, usage: &Usage) -> Result<()> {
        sqlx::query(
            "update sessions set input_tokens = input_tokens + $2,
                    cache_read_input_tokens = cache_read_input_tokens + $3,
                    cache_creation_input_tokens = cache_creation_input_tokens + $4,
                    output_tokens = output_tokens + $5, list_cost_micros = list_cost_micros + $6
             where id = $1",
        )
        .bind(&self.session_id)
        .bind(usage.input_tokens)
        .bind(usage.cache_read_input_tokens)
        .bind(usage.cache_creation_input_tokens)
        .bind(usage.output_tokens)
        .bind(usage.list_cost_usd.micros())
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Remembers how large the thread's conversation is.
    pub async fn set_context_tokens(&mut self, thread: &mut Thread, tokens: i64) -> Result<()> {
        thread.context_tokens = tokens;
        sqlx::query("update threads set context_tokens = $2 where id = $1")
            .bind(&thread.id)
            .bind(tokens)
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Takes the messages that wait for the session, oldest first.
    pub async fn take_messages(&mut self) -> Result<Vec<ContentBlock>> {
        let rows: Vec<(Json<EventBody>,)> = sqlx::query_as(
            "with taken as (
                 update events set processed_at = now()
                 where session_id = $1 and processed_at is null and type = 'user.message' returning seq, body)
             select body from taken order by seq",
        )
        .bind(&self.session_id)
        .fetch_all(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .filter_map(|(body,)| match body.0 {
                EventBody::UserMessage { content } => Some(content),
                _ => None,
            })
            .flatten()
            .collect())
    }

    /// Marks interrupts as carried out.
    pub async fn take_interrupts(&mut self) -> Result<()> {
        sqlx::query(
            "update events set processed_at = now()
             where session_id = $1 and processed_at is null and type = 'user.interrupt'",
        )
        .bind(&self.session_id)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Ends the turn. The session goes idle, unless there is more to do already: a message it can take, or an answer
    /// to one of the calls it wanted to wait for.
    pub async fn end_turn(mut self, main: &Thread, stop: StopReason) -> Result<After> {
        if let StopReason::RequiresAction { event_ids } = &stop
            && self.can_go_on(event_ids).await?
        {
            return Ok(After::GoOn);
        }
        self.take_interrupts().await?;
        self.event(
            main,
            &EventBody::StatusIdle {
                stop_reason: stop.clone(),
            },
        )
        .await?;
        let takes_more = matches!(stop, StopReason::EndTurn | StopReason::Refusal { .. });
        if takes_more && self.has_messages().await? {
            self.event(main, &EventBody::StatusRunning {}).await?;
            self.commit().await?;
            return Ok(After::GoOn);
        }
        sqlx::query(
            "update sessions set status = 'idle', stop_reason = $2, lease_owner = null, lease_until = null
             where id = $1",
        )
        .bind(&self.session_id)
        .bind(Json(&stop))
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        self.commit().await?;
        Ok(After::Idle)
    }

    /// Whether one of these calls was answered, or an interrupt arrived, since the pod last looked.
    async fn can_go_on(&mut self, call_ids: &[String]) -> Result<bool> {
        let (go_on,): (bool,) = sqlx::query_as(
            "select exists (select 1 from tool_calls
                            where id = any($2) and status not in ('needs_result', 'needs_confirmation'))
                 or exists (select 1 from events
                            where session_id = $1 and processed_at is null and type = 'user.interrupt')",
        )
        .bind(&self.session_id)
        .bind(call_ids)
        .fetch_one(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(go_on)
    }

    async fn has_messages(&mut self) -> Result<bool> {
        let (waiting,): (bool,) = sqlx::query_as(
            "select exists (select 1 from events
             where session_id = $1 and processed_at is null and type = 'user.message')",
        )
        .bind(&self.session_id)
        .fetch_one(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(waiting)
    }

    pub async fn commit(mut self) -> Result<()> {
        self.log.close(&mut self.tx).await?;
        self.tx.commit().await.map_err(Error::internal)
    }
}

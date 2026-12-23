//! Running crews: the lease, and the steps of each agent. Every step checks in its own transaction that this pod
//! still holds the lease, so a pod that lost it can write nothing any more.

use std::{collections::BTreeSet, time::Duration};

use serde::{Serialize, de::DeserializeOwned};
use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    agent::{AgentStatus, Block},
    content::Message,
    event::{Event, EventBody, ShownCall},
    id::{Kind, new_id},
    memory::MemoryActor,
    message::{FileRef, NewMessage, Sender},
    usage::Usage,
};
use time::OffsetDateTime;

use crate::{
    Db,
    agents::{Locked, hold_crew, lock, lock_all, no_agent},
    calls::{self, CallStatus, Outcome, Start, ToolCall},
    commit,
    events::{EventLog, EventRow},
    files::{insert_file, refer},
    json_text,
    memories::{self, Expected, Written},
    messages::{set_working, tell},
};

/// An agent as the pod that runs it sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Worker {
    pub id: String,
    pub space_id: String,
    pub crew_id: String,
    pub caller_id: Option<String>,
    pub name: String,
    /// The agent whose sandbox it works in.
    pub sandbox_of: String,
    pub status: AgentStatus,
    /// Someone wants it halted.
    pub stop_requested: bool,
    pub epoch: i32,
    pub context_tokens: i64,
    /// The number of its latest event.
    pub last_seq: i64,
}

#[derive(FromRow)]
struct WorkerRow {
    id: String,
    space_id: String,
    crew_id: String,
    caller_id: Option<String>,
    name: String,
    sandbox_of: String,
    status: String,
    stop_requested: bool,
    epoch: i32,
    context_tokens: i64,
    last_seq: i64,
}

/// How a turn ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEnd {
    /// The model has nothing more to do.
    Done,
    Blocked {
        block: Block,
        /// The agent's latest event when the work that failed began. What had come until then does not let the agent
        /// go on: with it the work failed.
        seen_seq: i64,
    },
}

/// What happens after a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum After {
    /// Something arrived meanwhile: the agent goes on.
    GoOn,
    /// It sleeps or is blocked.
    Rest,
}

/// Agents that have something to do: a turn, a halt, or calls to carry out.
const BUSY: &str = "select a.id from agents a where a.crew_id = $1 and (a.status = 'working' or a.stop_requested
    or exists (select 1 from tool_calls t where t.agent_id = a.id and t.status in ('pending', 'running')))";

impl Db {
    /// Crews with work that nobody runs: new ones, and those of pods that died.
    pub async fn orphaned_crews(&self) -> Result<Vec<String>> {
        sqlx::query_scalar(
            "select id from crews where active and (lease_until is null or lease_until < now())
             order by lease_until nulls first, created_at limit 200",
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Takes the lease of a crew with work if nobody holds it.
    pub async fn claim_crew(&self, id: &str, owner: &str, lease: Duration) -> Result<bool> {
        let done = sqlx::query(
            "update crews set lease_owner = $2, lease_until = now() + $3 * interval '1 second'
             where id = $1 and active and (lease_until is null or lease_until < now())",
        )
        .bind(id)
        .bind(owner)
        .bind(lease.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(done.rows_affected() == 1)
    }

    /// Extends the lease; `false` when the crew belongs to someone else (or is gone).
    pub async fn renew_crew(&self, id: &str, owner: &str, lease: Duration) -> Result<bool> {
        let done = sqlx::query(
            "update crews set lease_until = now() + $3 * interval '1 second' where id = $1 and lease_owner = $2",
        )
        .bind(id)
        .bind(owner)
        .bind(lease.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(done.rows_affected() == 1)
    }

    /// Gives a crew back while it still has work, so another pod takes it over at once.
    pub async fn release_crew(&self, id: &str, owner: &str) -> Result<()> {
        sqlx::query(
            "update crews set lease_owner = null, lease_until = null where id = $1 and lease_owner = $2",
        )
        .bind(id)
        .bind(owner)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Gives the lease back if nobody of the crew has anything to do; `false` when somebody has.
    pub async fn rest_crew(&self, id: &str, owner: &str) -> Result<bool> {
        let mut tx = self.begin().await?;
        hold_crew(&mut tx, id, owner).await?;
        // a statement of its own: it sees what those committed whom the lock waited for
        let query = format!("select exists ({BUSY})");
        let busy: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_one(&mut *tx)
            .await
            .map_err(Error::internal)?;
        if busy {
            return Ok(false);
        }
        sqlx::query(
            "update crews set active = false, lease_owner = null, lease_until = null where id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        commit(tx).await?;
        Ok(true)
    }

    /// The agents of the crew that have something to do.
    pub async fn busy_agents(&self, crew_id: &str) -> Result<Vec<String>> {
        let query = format!("{BUSY} order by a.created_at, a.id");
        sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(crew_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)
    }

    /// Agents that are blocked for a reason that ends without anyone writing to them; `crew_id` asks for one crew.
    pub async fn blocked_for_now(&self, crew_id: Option<&str>) -> Result<Vec<String>> {
        let rows: Vec<(String, Json<Block>)> = sqlx::query_as(
            "select id, blocked from agents
             where status = 'blocked' and not is_stopped and ($1::text is null or crew_id = $1)
             order by last_active_at",
        )
        .bind(crew_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .filter(|(_, block)| block.0.kind.ends_by_itself())
            .map(|(id, _)| id)
            .collect())
    }

    /// Lets an agent go on whose block ended by itself; the caller has checked that. Another block may have come since:
    /// one that needs a message stays.
    pub async fn unblock(&self, agent_id: &str) -> Result<()> {
        let mut tx = self.begin().await?;
        let agent = lock(&mut tx, agent_id).await?;
        if agent.is_blocked_for_now() && !agent.is_stopped {
            let mut log = EventLog::of(&agent);
            set_working(&mut tx, &mut log, &agent).await?;
            log.close(&mut tx).await?;
        }
        commit(tx).await
    }

    pub async fn worker(&self, agent_id: &str) -> Result<Option<Worker>> {
        let row: Option<WorkerRow> = sqlx::query_as(
            "select id, space_id, crew_id, caller_id, name, sandbox_of, status, stop_requested, epoch, context_tokens,
                    last_seq
             from agents where id = $1",
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        row.map(|row| {
            let status = AgentStatus::parse(&row.status)
                .ok_or_else(|| Error::internal(format!("unknown status '{}'", row.status)))?;
            Ok(Worker {
                id: row.id,
                space_id: row.space_id,
                crew_id: row.crew_id,
                caller_id: row.caller_id,
                name: row.name,
                sandbox_of: row.sandbox_of,
                status,
                stop_requested: row.stop_requested,
                epoch: row.epoch,
                context_tokens: row.context_tokens,
                last_seq: row.last_seq,
            })
        })
        .transpose()
    }

    /// Whether the agent's model has not seen everything: a message, or the late result of a call.
    pub async fn has_news(&self, agent_id: &str) -> Result<bool> {
        let mut connection = self.pool.acquire().await.map_err(Error::internal)?;
        has_news(&mut connection, agent_id, 0).await
    }

    /// Whether other agents than this one work, or have calls that run, in the sandbox of `owner_id`.
    pub async fn is_sandbox_busy(&self, owner_id: &str, besides: &str) -> Result<bool> {
        sqlx::query_scalar(
            "select exists (select 1 from agents a where a.sandbox_of = $1 and a.id <> $2
                 and (a.status = 'working' or exists (select 1 from tool_calls t where t.agent_id = a.id
                      and t.kind = 'built_in' and t.status in ('pending', 'running'))))",
        )
        .bind(owner_id)
        .bind(besides)
        .fetch_one(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// What the agent's model sees.
    pub async fn transcript(&self, agent_id: &str) -> Result<Vec<Message>> {
        let rows: Vec<Json<Message>> = sqlx::query_scalar(
            "select t.message from transcript t join agents a on a.id = t.agent_id and a.epoch = t.epoch
             where t.agent_id = $1 order by t.position",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(|message| message.0).collect())
    }

    /// What `Step::set_prefix` kept.
    pub async fn prefix<T: DeserializeOwned>(&self, agent_id: &str) -> Result<Option<T>> {
        let prefix: Option<Option<String>> =
            sqlx::query_scalar("select prefix::text from agents where id = $1")
                .bind(agent_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        prefix
            .ok_or_else(no_agent)?
            .map(|text| serde_json::from_str(&text).map_err(Error::internal))
            .transpose()
    }

    /// Begins a step of an agent whose crew this pod runs. `Conflict` when the lease is lost, `NotFound` when the
    /// agent is gone.
    pub async fn step(&self, agent_id: &str, owner: &str) -> Result<Step> {
        let mut tx = self.begin().await?;
        let agent = lock(&mut tx, agent_id).await?;
        hold_crew(&mut tx, &agent.crew_id, owner).await?;
        Ok(Step {
            log: EventLog::of(&agent),
            tx,
            agent,
        })
    }

    /// Ends the agent's turn, unless there is more to do already. A subagent that is done with everything hands what
    /// it said to those above it that asked.
    pub async fn end_turn(&self, agent_id: &str, owner: &str, end: &TurnEnd) -> Result<After> {
        let (mut tx, locked) = self.lock_with_askers(agent_id).await?;
        let agent = locked.iter().find(|agent| agent.id == agent_id);
        let agent = agent.ok_or_else(no_agent)?;
        hold_crew(&mut tx, &agent.crew_id, owner).await?;
        let (block, seen_seq) = match end {
            TurnEnd::Done => (None, 0),
            TurnEnd::Blocked { block, seen_seq } => (Some(block), *seen_seq),
        };
        // news cannot help against a block that has to end first
        let can_go_on = block.is_none_or(|block| !block.kind.ends_by_itself());
        if agent.stop_requested || (can_go_on && has_news(&mut tx, agent_id, seen_seq).await?) {
            return Ok(After::GoOn);
        }
        let mut log = EventLog::of(agent);
        let body = match block {
            None => EventBody::Sleeping { stopped: false },
            Some(block) => EventBody::Blocked {
                block: block.clone(),
            },
        };
        log.append(&mut tx, &body).await?;
        log.close(&mut tx).await?;
        let answers =
            !agent.answers_to.is_empty() && block.is_none() && is_done(&mut tx, agent).await?;
        sqlx::query(
            "update agents set status = $2, blocked = $3, last_active_at = now(),
                    answers_to = case when $4 then '{}' else answers_to end
             where id = $1",
        )
        .bind(agent_id)
        .bind(if block.is_some() {
            AgentStatus::Blocked.as_str()
        } else {
            AgentStatus::Sleeping.as_str()
        })
        .bind(block.map(Json))
        .bind(answers)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let message = match block {
            Some(block) if !agent.answers_to.is_empty() => Some(blocked_message(agent, block)),
            None if answers => Some(answer(agent, said_last(&mut tx, agent_id).await?)),
            _ => None,
        };
        if let Some(message) = message {
            for asker in locked.iter().filter(|other| other.id != agent.id) {
                let mut log = EventLog::of(asker);
                tell(&mut tx, &mut log, asker, &message).await?;
                log.close(&mut tx).await?;
            }
        }
        commit(tx).await?;
        Ok(After::Rest)
    }

    /// Locks the agent and those that wait for its answer.
    async fn lock_with_askers(
        &self,
        agent_id: &str,
    ) -> Result<(sqlx::PgTransaction<'static>, Vec<Locked>)> {
        loop {
            let mut tx = self.begin().await?;
            let askers: Option<Vec<String>> =
                sqlx::query_scalar("select answers_to from agents where id = $1")
                    .bind(agent_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(Error::internal)?;
            let mut ids: BTreeSet<String> = askers.ok_or_else(no_agent)?.into_iter().collect();
            ids.insert(agent_id.to_owned());
            let locked = lock_all(&mut tx, &ids).await?;
            // someone may have asked while the locks were waited for: once more, to keep their order
            let is_complete = locked
                .iter()
                .filter(|agent| agent.id == agent_id)
                .all(|agent| agent.answers_to.iter().all(|id| ids.contains(id)));
            if is_complete {
                return Ok((tx, locked));
            }
        }
    }
}

/// What those who asked are told when the agent cannot go on.
fn blocked_message(agent: &Locked, block: &Block) -> NewMessage {
    NewMessage::text(
        Sender::Switchboard {
            notice: "subagent-blocked".to_owned(),
        },
        format!(
            "Your subagent '{}' ({}) cannot go on: {}",
            agent.name, agent.id, block.reason
        ),
    )
}

/// What those who asked get when the agent is done.
fn answer(agent: &Locked, text: Option<String>) -> NewMessage {
    match text {
        Some(text) => NewMessage::text(
            Sender::Agent {
                agent_id: agent.id.clone(),
                name: agent.name.clone(),
            },
            text,
        ),
        None => NewMessage::text(
            Sender::Switchboard {
                notice: "subagent-done".to_owned(),
            },
            format!(
                "Your subagent '{}' ({}) is done and said nothing.",
                agent.name, agent.id
            ),
        ),
    }
}

/// The last thing the agent said since it read its latest message.
async fn said_last(connection: &mut sqlx::PgConnection, agent_id: &str) -> Result<Option<String>> {
    sqlx::query_scalar(
        "select body->>'text' from events
         where agent_id = $1 and type = 'agent.text' and created_at > coalesce(
             (select max(read_at) from events where agent_id = $1 and type = 'message.received'), '-infinity')
         order by seq desc limit 1",
    )
    .bind(agent_id)
    .fetch_optional(connection)
    .await
    .map_err(Error::internal)
}

/// Whether the agent waits for nothing any more: neither for a call nor for an answer of an agent below it. One that
/// is blocked answers nobody for now.
async fn is_done(connection: &mut sqlx::PgConnection, agent: &Locked) -> Result<bool> {
    sqlx::query_scalar(
        "select not exists (select 1 from tool_calls where agent_id = $1 and status <> 'done')
            and not exists (select 1 from agents where crew_id = $2 and $1 = any(answers_to) and status <> 'blocked')",
    )
    .bind(&agent.id)
    .bind(&agent.crew_id)
    .fetch_one(connection)
    .await
    .map_err(Error::internal)
}

/// Whether something came after the event `seen_seq` that the agent's model does not know.
async fn has_news(
    connection: &mut sqlx::PgConnection,
    agent_id: &str,
    seen_seq: i64,
) -> Result<bool> {
    sqlx::query_scalar(
        "select exists (select 1 from events
                        where agent_id = $1 and read_at is null and type = 'message.received' and seq > $2)
             or exists (select 1 from tool_calls t
                        where t.agent_id = $1 and t.answered and not t.delivered and t.status = 'done'
                          and exists (select 1 from events e
                                      where e.agent_id = $1 and e.seq > $2 and e.type = 'call.finished'
                                        and e.body->>'call_id' = t.id))",
    )
    .bind(agent_id)
    .bind(seen_seq)
    .fetch_one(connection)
    .await
    .map_err(Error::internal)
}

/// Changes of one step of an agent; nothing happens until `commit`.
pub struct Step {
    tx: sqlx::PgTransaction<'static>,
    log: EventLog,
    agent: Locked,
}

impl Step {
    pub async fn event(&mut self, body: &EventBody) -> Result<String> {
        self.log.append(&mut self.tx, body).await
    }

    /// Records a call and shows it as an event with the same ID.
    pub async fn new_call(&mut self, call: &ToolCall) -> Result<()> {
        sqlx::query(
            "insert into tool_calls (id, agent_id, provider_call_id, kind, mcp_server, mcp_server_url, name, input, status)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
        )
        .bind(&call.id)
        .bind(&self.agent.id)
        .bind(&call.provider_call_id)
        .bind(call.kind.as_str())
        .bind(&call.mcp_server)
        .bind(&call.mcp_server_url)
        .bind(&call.name)
        .bind(&call.input)
        .bind(call.status.as_str())
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        let body = EventBody::CallStarted {
            call: ShownCall {
                name: call.name.clone(),
                mcp_server: call.mcp_server.clone(),
                input: call.input.clone(),
                needs_approval: call.status == CallStatus::NeedsApproval,
            },
        };
        self.log.append_as(&mut self.tx, &call.id, &body).await
    }

    /// Marks a call as started. With `asks` a person has to have allowed it; otherwise it waits for one from now on.
    pub async fn start_call(&mut self, call_id: &str, asks: bool) -> Result<Start> {
        if self.agent.stop_requested || self.agent.is_stopped {
            // `halt` ends it
            return Ok(Start::Not);
        }
        let started: Option<(bool, bool)> = sqlx::query_as(
            "update tool_calls set status = case when $3 and not allowed then 'needs_approval' else 'running' end
             where id = $1 and agent_id = $2 and status = 'pending' returning status = 'running', answered",
        )
        .bind(call_id)
        .bind(&self.agent.id)
        .bind(asks)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        match started {
            None => Ok(Start::Not),
            Some((true, _)) => Ok(Start::Runs),
            Some((false, is_put_off)) => {
                let call_id = call_id.to_owned();
                self.event(&EventBody::CallApprovalNeeded { call_id })
                    .await?;
                Ok(Start::NeedsApproval { is_put_off })
            }
        }
    }

    /// Ends a call that did not begin because the agent does not want it any more; `false` when it has a result
    /// already, which then reaches the model as ever.
    pub async fn withdraw_call(&mut self, call_id: &str, text: &str) -> Result<bool> {
        if !self.finish_call(call_id, Outcome::error(text)).await? {
            return Ok(false);
        }
        // the model knows it already; an answer the call is still owed carries the text
        sqlx::query(
            "update tool_calls set delivered = true where id = $1 and agent_id = $2 and answered",
        )
        .bind(call_id)
        .bind(&self.agent.id)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(true)
    }

    /// Tells the agent something that nobody wrote to it.
    pub async fn tell(&mut self, message: &NewMessage) -> Result<()> {
        tell(&mut self.tx, &mut self.log, &self.agent, message).await
    }

    /// Stores the result of a call and shows it as an event; `false` when it has one already. An agent that sleeps
    /// because it did not wait for the call goes on.
    pub async fn finish_call(&mut self, call_id: &str, outcome: Outcome) -> Result<bool> {
        calls::finish(&mut self.tx, &mut self.log, &self.agent, call_id, outcome).await
    }

    /// The model gets an answer to the call: its result, or (`is_result` = false) only that it goes on.
    pub async fn answer_call(&mut self, call_id: &str, is_result: bool) -> Result<()> {
        sqlx::query(
            "update tool_calls set answered = true, delivered = $3 where id = $1 and agent_id = $2",
        )
        .bind(call_id)
        .bind(&self.agent.id)
        .bind(is_result)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// See `Db::open_calls`. Nobody changes them until the step ends.
    pub async fn open_calls(&mut self) -> Result<Vec<ToolCall>> {
        calls::open(&mut self.tx, &self.agent.id).await
    }

    /// Takes the results of the calls the model did not wait for.
    pub async fn take_late_results(&mut self) -> Result<Vec<ToolCall>> {
        let query = format!(
            "with taken as (
                 update tool_calls set delivered = true
                 where agent_id = $1 and answered and not delivered and status = 'done'
                 returning {}, position)
             select {} from taken order by position",
            calls::COLUMNS,
            calls::COLUMNS
        );
        let rows: Vec<calls::Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&self.agent.id)
            .fetch_all(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        rows.into_iter().map(ToolCall::try_from).collect()
    }

    /// Takes the messages the agent has not read, oldest first.
    pub async fn take_messages(&mut self) -> Result<Vec<Event>> {
        let rows: Vec<EventRow> = sqlx::query_as(
            "with taken as (
                 update events set read_at = $2
                 where agent_id = $1 and read_at is null and type = 'message.received'
                 returning id, agent_id, seq, body, created_at, read_at)
             select * from taken order by seq",
        )
        .bind(&self.agent.id)
        // the clock of the other events: `said_last` compares them
        .bind(OffsetDateTime::from(Timestamp::now()))
        .fetch_all(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        if !rows.is_empty() {
            self.log.touch();
        }
        Ok(rows.into_iter().map(Event::from).collect())
    }

    pub async fn append_message(&mut self, message: &Message) -> Result<()> {
        sqlx::query(
            "insert into transcript (agent_id, epoch, position, message)
             select a.id, a.epoch,
                    (select coalesce(max(t.position) + 1, 0) from transcript t
                     where t.agent_id = a.id and t.epoch = a.epoch),
                    $2::json
             from agents a where a.id = $1",
        )
        .bind(&self.agent.id)
        .bind(json_text(message)?)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }

    /// Replaces what the agent's model sees; the earlier messages stay stored.
    pub async fn restart_transcript(&mut self, messages: &[Message]) -> Result<()> {
        sqlx::query(
            "update agents set epoch = epoch + 1, context_tokens = 0, prefix = null where id = $1",
        )
        .bind(&self.agent.id)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        for message in messages {
            self.append_message(message).await?;
        }
        Ok(())
    }

    /// Keeps what precedes the agent's messages in every request, until the transcript starts anew.
    pub async fn set_prefix<T: Serialize + Sync>(&mut self, prefix: &T) -> Result<()> {
        sqlx::query("update agents set prefix = $2::json where id = $1")
            .bind(&self.agent.id)
            .bind(json_text(prefix)?)
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Remembers how large the agent's conversation is.
    pub async fn set_context_tokens(&mut self, tokens: i64) -> Result<()> {
        sqlx::query("update agents set context_tokens = $2 where id = $1")
            .bind(&self.agent.id)
            .bind(tokens)
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Books what one model request used on the crew.
    pub async fn book(&mut self, model: &str, usage: &Usage) -> Result<()> {
        sqlx::query(
            "insert into model_requests (crew_id, agent_id, model, input_tokens, cache_read_input_tokens,
                                         cache_creation_input_tokens, output_tokens, list_cost_micros)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(&self.agent.crew_id)
        .bind(&self.agent.id)
        .bind(model)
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

    /// Places a card in the agent's conversation and returns its ID.
    pub async fn put_card(&mut self, content: &serde_json::Value) -> Result<String> {
        let id = new_id(Kind::Card);
        sqlx::query("insert into cards (id, agent_id, content) values ($1, $2, $3::json)")
            .bind(&id)
            .bind(&self.agent.id)
            .bind(json_text(content)?)
            .execute(&mut *self.tx)
            .await
            .map_err(Error::internal)?;
        self.show_card(&id, content, 1).await?;
        Ok(id)
    }

    /// Changes a card of the agent; it takes a click again.
    pub async fn update_card(&mut self, id: &str, content: &serde_json::Value) -> Result<()> {
        let version: Option<i32> = sqlx::query_scalar(
            "update cards set content = $3::json, version = version + 1, answered_by = null
             where id = $1 and agent_id = $2 returning version",
        )
        .bind(id)
        .bind(&self.agent.id)
        .bind(json_text(content)?)
        .fetch_optional(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        let version = version.ok_or_else(|| Error::not_found("the card"))?;
        self.show_card(id, content, version).await
    }

    async fn show_card(
        &mut self,
        id: &str,
        content: &serde_json::Value,
        version: i32,
    ) -> Result<()> {
        let body = EventBody::AgentCard {
            card_id: id.to_owned(),
            content: content.clone(),
            version,
        };
        self.event(&body).await?;
        Ok(())
    }

    /// Writes a file of a memory store in the agent's name if it still is what the agent believes.
    pub async fn write_memory(
        &mut self,
        store_id: &str,
        path: &str,
        content: &str,
        expected: Expected<'_>,
    ) -> Result<Written> {
        let actor = self.as_memory_actor();
        memories::write(&mut self.tx, store_id, path, content, expected, &actor).await
    }

    /// The same for deleting one.
    pub async fn delete_memory(
        &mut self,
        store_id: &str,
        path: &str,
        expected: Expected<'_>,
    ) -> Result<Written> {
        let actor = self.as_memory_actor();
        memories::delete(&mut self.tx, store_id, path, expected, &actor).await
    }

    fn as_memory_actor(&self) -> MemoryActor {
        MemoryActor::Agent {
            agent_id: self.agent.id.clone(),
            name: self.agent.name.clone(),
        }
    }

    /// Offers a file of the sandbox to the readers of the conversation.
    pub async fn offer_file(
        &mut self,
        name: &str,
        media_type: &str,
        content: &[u8],
    ) -> Result<FileRef> {
        let file = insert_file(&mut *self.tx, name, media_type, content, None).await?;
        refer(
            &mut self.tx,
            &self.agent.id,
            std::slice::from_ref(&file.id),
            false,
        )
        .await?;
        self.event(&EventBody::AgentFile { file: file.clone() })
            .await?;
        Ok(file)
    }

    /// Takes files that came with a call's result: the agent gets them into its sandbox.
    pub async fn take_files(&mut self, file_ids: &[String]) -> Result<Vec<FileRef>> {
        refer(&mut self.tx, &self.agent.id, file_ids, true).await
    }

    /// Carries out that someone stopped the agent: its open calls end, and it sleeps unless it got a message since.
    pub async fn halt(&mut self) -> Result<()> {
        let open: Vec<(String, String)> = sqlx::query_as(
            "select id, status from tool_calls where agent_id = $1 and status <> 'done' order by position",
        )
        .bind(&self.agent.id)
        .fetch_all(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        for (id, status) in open {
            let text = if status == CallStatus::Running.as_str() {
                "The call was stopped while it ran; it may have had effects."
            } else {
                "The call was stopped before it began."
            };
            self.finish_call(&id, Outcome::error(text)).await?;
        }
        sqlx::query(
            "update agents set stop_requested = false, last_active_at = now(),
                    status = case when is_stopped then 'sleeping' else status end,
                    blocked = case when is_stopped then null else blocked end
             where id = $1",
        )
        .bind(&self.agent.id)
        .execute(&mut *self.tx)
        .await
        .map_err(Error::internal)?;
        if self.agent.is_stopped {
            self.event(&EventBody::Sleeping { stopped: true }).await?;
        }
        Ok(())
    }

    pub async fn commit(mut self) -> Result<()> {
        self.log.close(&mut self.tx).await?;
        commit(self.tx).await
    }
}

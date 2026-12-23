//! Tool calls. A call that takes longer than the model waits for it stays here until its result is known; the result
//! then reaches the agent like a message.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    content::ContentBlock,
    event::EventBody,
    space::Person,
    text::{neutralise, quoted},
};

use crate::{
    Db,
    agents::{Locked, activate, lock},
    commit,
    events::EventLog,
    messages::set_working,
};

const MAX_NOTE_CHARS: usize = 2_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallKind {
    /// Works in the sandbox.
    BuiltIn,
    Mcp,
    /// Teams and the like.
    Integration,
    /// Switchboard's own: other agents, loops, cards, models.
    Platform,
}

impl CallKind {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::BuiltIn => "built_in",
            Self::Mcp => "mcp",
            Self::Integration => "integration",
            Self::Platform => "platform",
        }
    }

    fn parse(text: &str) -> Result<Self> {
        [Self::BuiltIn, Self::Mcp, Self::Integration, Self::Platform]
            .into_iter()
            .find(|kind| kind.as_str() == text)
            .ok_or_else(|| Error::internal(format!("unknown kind of tool call '{text}'")))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    /// A person has to allow it.
    NeedsApproval,
    Pending,
    /// Whoever finds it in this state later knows that it may have had effects.
    Running,
    Done,
}

impl CallStatus {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::NeedsApproval => "needs_approval",
            Self::Pending => "pending",
            Self::Running => "running",
            Self::Done => "done",
        }
    }

    fn parse(text: &str) -> Result<Self> {
        [
            Self::NeedsApproval,
            Self::Pending,
            Self::Running,
            Self::Done,
        ]
        .into_iter()
        .find(|status| status.as_str() == text)
        .ok_or_else(|| Error::internal(format!("unknown status of tool call '{text}'")))
    }
}

/// How a call ended.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outcome {
    /// What the tool returned.
    pub content: Vec<ContentBlock>,
    /// What Switchboard adds. The model reads it outside of the result, where nobody else can write.
    pub notes: Vec<String>,
    pub is_error: bool,
}

impl Outcome {
    pub fn error(text: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::text(text)],
            is_error: true,
            ..Self::default()
        }
    }
}

/// What became of a call that was about to begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    /// It runs.
    Runs,
    /// It waits for a person now. `is_put_off`: the model knows it as one that still runs.
    NeedsApproval { is_put_off: bool },
    /// It is not there to be started any more, or somebody stopped the agent.
    Not,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    /// Also the ID of the event that shows the call.
    pub id: String,
    pub agent_id: String,
    pub provider_call_id: String,
    pub kind: CallKind,
    pub mcp_server: Option<String>,
    /// The server's address when the model asked for the call.
    pub mcp_server_url: Option<String>,
    pub name: String,
    pub input: serde_json::Value,
    pub status: CallStatus,
    pub result: Vec<ContentBlock>,
    pub notes: Vec<String>,
    pub is_error: bool,
    /// The model got an answer to the call, maybe only that it still runs.
    pub answered: bool,
}

#[derive(FromRow)]
pub(crate) struct Row {
    id: String,
    agent_id: String,
    provider_call_id: String,
    kind: String,
    mcp_server: Option<String>,
    mcp_server_url: Option<String>,
    name: String,
    input: serde_json::Value,
    status: String,
    result: Option<Json<Vec<ContentBlock>>>,
    notes: Vec<String>,
    is_error: bool,
    answered: bool,
}

impl TryFrom<Row> for ToolCall {
    type Error = Error;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            kind: CallKind::parse(&row.kind)?,
            status: CallStatus::parse(&row.status)?,
            id: row.id,
            agent_id: row.agent_id,
            provider_call_id: row.provider_call_id,
            mcp_server: row.mcp_server,
            mcp_server_url: row.mcp_server_url,
            name: row.name,
            input: row.input,
            result: row.result.map(|result| result.0).unwrap_or_default(),
            notes: row.notes,
            is_error: row.is_error,
            answered: row.answered,
        })
    }
}

pub(crate) const COLUMNS: &str = "id, agent_id, provider_call_id, kind, mcp_server, mcp_server_url, name, input, status, result, notes,
    is_error, answered";

/// Stores the result of a call and shows it as an event; says whether the call was still open. What Switchboard noted
/// before, such as a person's words, stays. An agent that sleeps because it did not wait for the call goes on.
pub(crate) async fn finish(
    tx: &mut sqlx::PgTransaction<'_>,
    log: &mut EventLog,
    agent: &Locked,
    call_id: &str,
    outcome: Outcome,
) -> Result<bool> {
    let ended: Option<(bool, Vec<String>)> = sqlx::query_as(
        "update tool_calls set status = 'done', result = $3, notes = notes || $4, is_error = $5, finished_at = now()
         where id = $1 and agent_id = $2 and status <> 'done' returning answered, notes",
    )
    .bind(call_id)
    .bind(&agent.id)
    .bind(Json(&outcome.content))
    .bind(&outcome.notes)
    .bind(outcome.is_error)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Error::internal)?;
    let Some((answered, notes)) = ended else {
        return Ok(false);
    };
    let Outcome {
        mut content,
        is_error,
        ..
    } = outcome;
    content.extend(notes.into_iter().map(ContentBlock::text));
    let body = EventBody::CallFinished {
        call_id: call_id.to_owned(),
        content,
        is_error,
    };
    log.append(tx, &body).await?;
    if answered && agent.can_be_woken() {
        set_working(tx, log, agent).await?;
    }
    Ok(true)
}

/// See `Db::open_calls`.
pub(crate) async fn open(
    connection: &mut sqlx::PgConnection,
    agent_id: &str,
) -> Result<Vec<ToolCall>> {
    let query = format!(
        "select {COLUMNS} from tool_calls where agent_id = $1 and not delivered order by position"
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(agent_id)
        .fetch_all(connection)
        .await
        .map_err(Error::internal)?;
    rows.into_iter().map(ToolCall::try_from).collect()
}

impl Db {
    /// Calls whose results the agent's model does not have yet, in the model's order.
    pub async fn open_calls(&self, agent_id: &str) -> Result<Vec<ToolCall>> {
        let mut connection = self.pool.acquire().await.map_err(Error::internal)?;
        open(&mut connection, agent_id).await
    }

    /// A person's decision about a call of the agent. The first one counts. The agent reads the note with the result.
    pub async fn decide_call(
        &self,
        agent_id: &str,
        call_id: &str,
        allowed: bool,
        by: &Person,
        note: Option<&str>,
    ) -> Result<()> {
        let note = note.map(str::trim).filter(|note| !note.is_empty());
        if note.is_some_and(|note| note.chars().count() > MAX_NOTE_CHARS) {
            return Err(Error::invalid(format!(
                "note: at most {MAX_NOTE_CHARS} characters"
            )));
        }
        let mut tx = self.begin().await?;
        let agent = lock(&mut tx, agent_id).await?;
        let status: Option<String> =
            sqlx::query_scalar("select status from tool_calls where id = $1 and agent_id = $2")
                .bind(call_id)
                .bind(agent_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Error::internal)?;
        let status = status.ok_or_else(|| Error::not_found("the call"))?;
        if CallStatus::parse(&status)? != CallStatus::NeedsApproval {
            return Err(Error::conflict(
                "nobody has to decide about this call any more",
            ));
        }
        let mut log = EventLog::of(&agent);
        let body = EventBody::CallDecided {
            call_id: call_id.to_owned(),
            allowed,
            by: by.clone(),
            note: note.map(str::to_owned),
        };
        log.append(&mut tx, &body).await?;
        if allowed {
            let note = note.map(|note| {
                format!(
                    "[switchboard:call-allowed] call={call_id} by={}\n{}",
                    quoted(&by.name),
                    neutralise(note)
                )
            });
            sqlx::query(
                "update tool_calls set status = 'pending', allowed = true, notes = notes || $2 where id = $1",
            )
            .bind(call_id)
            .bind(note.into_iter().collect::<Vec<_>>())
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
            activate(&mut tx, &agent.crew_id).await?;
        } else {
            let mut text = format!("{} did not allow this call.", quoted(&by.name));
            if let Some(note) = note {
                text.push_str(" Their note:\n");
                text.push_str(&neutralise(note));
            }
            finish(&mut tx, &mut log, &agent, call_id, Outcome::error(text)).await?;
        }
        log.close(&mut tx).await?;
        commit(tx).await
    }
}

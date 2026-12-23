//! Agents as callers see them. Starting, changing and ending them has a file each.

mod change;
mod end;
mod locks;
mod start;

use sqlx::{FromRow, PgConnection, types::Json};
use switchboard_core::{
    Error, Result,
    agent::{Agent, AgentStatus, Block, Source},
    setup::{Deviations, Setup},
    space::Person,
};
use time::OffsetDateTime;

use crate::{Db, setups::setup_and_inherited};
pub use end::Deleted;
pub use locks::By;
pub(crate) use locks::{Locked, activate, hold_crew, is_above, lock, lock_all, lock_by, no_agent};
pub use start::NewSubagent;

/// The agents a person may see: all of the workspaces they read, and their own where they run agents.
#[derive(Debug, Clone, Default)]
pub struct Visible {
    pub person_id: String,
    pub read_all: Vec<String>,
    pub run: Vec<String>,
}

/// An agent and what it works with, as they were at one moment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentWithSetup {
    pub agent: Agent,
    pub setup: Setup,
    /// What it would have without its deviations; an agent without a source has none to go back to.
    pub inherited: Option<Setup>,
}

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    crew_id: String,
    caller_id: Option<String>,
    name: String,
    task: String,
    source: String,
    profession_id: Option<String>,
    deviations: Json<Deviations>,
    sandbox_of: String,
    status: String,
    blocked: Option<Json<Block>>,
    is_stopped: bool,
    waiting_approvals: i64,
    running_calls: i64,
    loops: i64,
    channels: Vec<String>,
    started_by: Option<Json<Person>>,
    created_at: OffsetDateTime,
    last_active_at: OffsetDateTime,
    revision: i32,
}

impl TryFrom<Row> for Agent {
    type Error = Error;

    fn try_from(row: Row) -> Result<Self> {
        let status = AgentStatus::parse(&row.status)
            .ok_or_else(|| Error::internal(format!("unknown status '{}'", row.status)))?;
        let source = match (row.source.as_str(), row.profession_id) {
            ("profession", Some(profession_id)) => Source::Profession { profession_id },
            ("caller", None) => Source::Caller,
            ("own", None) => Source::Own,
            (other, _) => return Err(Error::internal(format!("unknown source '{other}'"))),
        };
        Ok(Self {
            id: row.id,
            space_id: row.space_id,
            crew_id: row.crew_id,
            caller_id: row.caller_id,
            name: row.name,
            task: row.task,
            source,
            deviations: row.deviations.0,
            sandbox_of: row.sandbox_of,
            status,
            blocked: row.blocked.map(|block| block.0),
            is_stopped: row.is_stopped,
            waiting_approvals: row.waiting_approvals,
            running_calls: row.running_calls,
            loops: row.loops,
            channels: row.channels,
            started_by: row.started_by.map(|person| person.0),
            created_at: row.created_at.into(),
            last_active_at: row.last_active_at.into(),
            revision: row.revision,
        })
    }
}

const SELECT: &str = "select a.id, a.space_id, a.crew_id, a.caller_id, a.name, a.task, a.source, a.profession_id,
        a.deviations, a.sandbox_of, a.status, a.blocked, a.is_stopped, c.started_by, a.created_at, a.last_active_at, a.revision,
        (select count(*) from tool_calls t where t.agent_id = a.id and not t.delivered and t.status = 'needs_approval')
            as waiting_approvals,
        (select count(*) from tool_calls t
         where t.agent_id = a.id and not t.delivered and t.status in ('pending', 'running')) as running_calls,
        (select count(*) from loops l where l.agent_id = a.id) as loops,
        array(select h.name from channels h where h.agent_id = a.id order by lower(h.name), h.id) as channels
    from agents a join crews c on c.id = a.crew_id";

/// The agent as the transaction or the pool sees it now.
async fn read(executor: impl sqlx::PgExecutor<'_>, id: &str) -> Result<Option<Agent>> {
    let query = format!("{SELECT} where a.id = $1");
    let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(id)
        .fetch_optional(executor)
        .await
        .map_err(Error::internal)?;
    row.map(Agent::try_from).transpose()
}

/// The connection's transaction must see one state of the database, or hold the agent.
async fn read_with_setup(connection: &mut PgConnection, id: &str) -> Result<AgentWithSetup> {
    let agent = read(&mut *connection, id).await?.ok_or_else(no_agent)?;
    let (setup, inherited) = setup_and_inherited(connection, id).await?;
    Ok(AgentWithSetup {
        agent,
        setup,
        inherited,
    })
}

impl Db {
    pub async fn agent(&self, id: &str) -> Result<Option<Agent>> {
        read(&self.pool, id).await
    }

    pub async fn agent_with_setup(&self, id: &str) -> Result<AgentWithSetup> {
        let snapshot = "begin isolation level repeatable read read only";
        let mut tx = self
            .pool
            .begin_with(snapshot)
            .await
            .map_err(Error::internal)?;
        read_with_setup(&mut tx, id).await
    }

    /// The agents of these crews, callers before those they started.
    pub async fn agents_of_crews(&self, crew_ids: &[String]) -> Result<Vec<Agent>> {
        let query = format!("{SELECT} where a.crew_id = any($1) order by a.created_at, a.id");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(crew_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        rows.into_iter().map(Agent::try_from).collect()
    }

    pub async fn agent_ids(&self, crew_id: &str) -> Result<Vec<String>> {
        sqlx::query_scalar("select id from agents where crew_id = $1")
            .bind(crew_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)
    }

    /// Moves the agent's last activity into the past.
    #[cfg(feature = "testing")]
    pub async fn age_agent(&self, id: &str, by: std::time::Duration) -> Result<()> {
        sqlx::query(
            "update agents set last_active_at = now() - $2 * interval '1 second' where id = $1",
        )
        .bind(id)
        .bind(by.as_secs_f64())
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(())
    }
}

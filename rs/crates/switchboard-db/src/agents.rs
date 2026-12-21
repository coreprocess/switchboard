//! Agents and their versions.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    agent::{Agent, AgentRef, AgentSpec, SkillRef},
    id::{Kind, new_id},
};
use time::OffsetDateTime;

use crate::{Db, db_error};

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    version: i32,
    spec: Json<AgentSpec>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    archived_at: Option<OffsetDateTime>,
}

impl From<Row> for Agent {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            version: row.version,
            spec: row.spec.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
            archived_at: row.archived_at.map(Into::into),
        }
    }
}

const SELECT: &str =
    "select a.id, a.space_id, v.version, v.spec, a.created_at, v.created_at as updated_at, a.archived_at
    from agents a join agent_versions v on v.agent_id = a.id";

/// The versions of agents new sessions can get: the latest ones, and those a deployment or another agent names.
pub(crate) const AGENTS_IN_USE: &str = "with in_use as (
    select a.id, a.name, v.spec from agents a join agent_versions v on v.agent_id = a.id
    where a.archived_at is null and (
        v.version = a.latest_version
        or exists (
            select 1 from deployments d where d.archived_at is null and d.agent_id = a.id
            and (d.spec -> 'agent' ->> 'version')::integer = v.version
        )
        or exists (
            select 1 from agents p join agent_versions l on l.agent_id = p.id and l.version = p.latest_version
            where p.archived_at is null and l.spec -> 'multiagent' -> 'subagents'
                @> jsonb_build_array(jsonb_build_object('id', a.id, 'version', v.version))
        )
    )
)";

impl Db {
    /// The newest version of every agent, sorted by name.
    pub async fn agents(&self, with_archived: bool) -> Result<Vec<Agent>> {
        let query = format!(
            "{SELECT} where v.version = a.latest_version and ($1 or a.archived_at is null) order by lower(a.name)"
        );
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(with_archived)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Agent::from).collect())
    }

    /// The agent in the given version, or its newest one.
    pub async fn agent(&self, id: &str, version: Option<i32>) -> Result<Option<Agent>> {
        let query =
            format!("{SELECT} where a.id = $1 and v.version = coalesce($2, a.latest_version)");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .bind(version)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Agent::from))
    }

    /// Every version of the agent, newest first.
    pub async fn agent_versions(&self, id: &str) -> Result<Vec<Agent>> {
        let query = format!("{SELECT} where a.id = $1 order by v.version desc");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Agent::from).collect())
    }

    /// Creates an agent in a workspace.
    pub async fn create_agent(&self, space_id: &str, spec: &AgentSpec) -> Result<Agent> {
        self.check_agent(space_id, spec).await?;
        let id = new_id(Kind::Agent);
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        sqlx::query(
            "insert into agents (id, space_id, name, latest_version) values ($1, $2, $3, 1)",
        )
        .bind(&id)
        .bind(space_id)
        .bind(&spec.name)
        .execute(&mut *tx)
        .await
        .map_err(db_error("an agent"))?;
        sqlx::query("insert into agent_versions (agent_id, version, spec) values ($1, 1, $2)")
            .bind(&id)
            .bind(Json(spec))
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        tx.commit().await.map_err(Error::internal)?;
        self.agent(&id, None)
            .await?
            .ok_or_else(|| Error::not_found("the agent"))
    }

    /// Saves a new version of the agent, if `based_on` is still its newest one. An unchanged definition saves
    /// nothing.
    pub async fn update_agent(&self, id: &str, based_on: i32, spec: &AgentSpec) -> Result<Agent> {
        let Some(agent) = self.agent(id, None).await? else {
            return Err(Error::not_found("the agent"));
        };
        self.check_agent(&agent.space_id, spec).await?;
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        let latest: Option<(i32, Json<AgentSpec>, Option<OffsetDateTime>)> = sqlx::query_as(
            "select a.latest_version, v.spec, a.archived_at from agents a
             join agent_versions v on v.agent_id = a.id and v.version = a.latest_version
             where a.id = $1 for update of a",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let Some((version, current, archived_at)) = latest else {
            return Err(Error::not_found("the agent"));
        };
        if archived_at.is_some() {
            return Err(Error::conflict("the agent is archived"));
        }
        if version != based_on {
            return Err(Error::conflict(format!(
                "the agent was changed meanwhile: its newest version is {version}, not {based_on}"
            )));
        }
        if &current.0 != spec {
            sqlx::query("insert into agent_versions (agent_id, version, spec) values ($1, $2, $3)")
                .bind(id)
                .bind(version + 1)
                .bind(Json(spec))
                .execute(&mut *tx)
                .await
                .map_err(Error::internal)?;
            sqlx::query("update agents set latest_version = $2, name = $3 where id = $1")
                .bind(id)
                .bind(version + 1)
                .bind(&spec.name)
                .execute(&mut *tx)
                .await
                .map_err(db_error("an agent"))?;
        }
        tx.commit().await.map_err(Error::internal)?;
        self.agent(id, None)
            .await?
            .ok_or_else(|| Error::not_found("the agent"))
    }

    /// What can be told about an agent before it is saved: its own rules, that its workspace allows its MCP servers,
    /// and that its skills and subagents are of the same workspace.
    async fn check_agent(&self, space_id: &str, spec: &AgentSpec) -> Result<()> {
        spec.validate()?;
        let space = self.space_for(space_id).await?;
        for server in &spec.mcp_servers {
            space.spec.check_server(&server.url)?;
        }
        for SkillRef { skill_id, .. } in &spec.skills {
            let skill = self.skill(skill_id).await?;
            if skill.is_none_or(|skill| skill.space_id != space_id) {
                return Err(Error::invalid(format!(
                    "skills: there is no skill {skill_id}"
                )));
            }
        }
        for AgentRef { id, version } in &spec.multiagent.subagents {
            let subagent = self.agent(id, *version).await?;
            if subagent.is_none_or(|subagent| subagent.space_id != space_id) {
                return Err(Error::invalid(format!(
                    "multiagent.subagents: there is no agent {id} (or version)"
                )));
            }
        }
        Ok(())
    }

    pub async fn archive_agent(&self, id: &str) -> Result<()> {
        let used: Option<(String,)> = sqlx::query_as(
            "select name from deployments where agent_id = $1 and archived_at is null limit 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        if let Some((name,)) = used {
            return Err(Error::conflict(format!(
                "the deployment '{name}' still uses the agent"
            )));
        }
        let used: Option<(String,)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "{AGENTS_IN_USE} select name from in_use where id <> $1
             and spec -> 'multiagent' -> 'subagents' @> jsonb_build_array(jsonb_build_object('id', $1)) limit 1"
        )))
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        if let Some((name,)) = used {
            return Err(Error::conflict(format!(
                "the agent '{name}' still has it as a subagent"
            )));
        }
        self.archive("agents", id, "the agent").await
    }

    /// Marks a definition as archived; running sessions keep what they started with.
    pub(crate) async fn archive(&self, table: &'static str, id: &str, what: &str) -> Result<()> {
        let query =
            format!("update {table} set archived_at = coalesce(archived_at, now()) where id = $1");
        let done = sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        if done.rows_affected() == 0 {
            return Err(Error::not_found(what));
        }
        Ok(())
    }

    /// Why a conditional update of a definition found nothing to change.
    pub(crate) async fn refused_update(&self, table: &'static str, id: &str, what: &str) -> Error {
        let query = format!("select archived_at is not null from {table} where id = $1");
        let found = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await;
        match found {
            Ok(None) => Error::not_found(what),
            Ok(Some(true)) => Error::conflict(format!("{what} is archived")),
            Ok(Some(false)) => Error::conflict(format!("{what} was changed meanwhile")),
            Err(error) => Error::internal(error),
        }
    }
}

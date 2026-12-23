//! Rows of agents and crews, and the order in which everyone locks them: agents by ID, then their crew.

use std::collections::BTreeSet;

use sqlx::{FromRow, PgConnection, types::Json};
use switchboard_core::{Error, Result, agent::Block};

/// On whose behalf something happens to an agent.
#[derive(Debug, Clone, Copy)]
pub enum By<'a> {
    /// A person, an integration, or Switchboard itself.
    Outside,
    /// Another agent of the crew, or the agent itself. This pod has to run it, and nobody may have stopped it.
    Agent { id: &'a str, pod: &'a str },
}

impl By<'_> {
    pub(crate) fn is(&self, agent_id: &str) -> bool {
        matches!(self, Self::Agent { id, .. } if *id == agent_id)
    }
}

/// An agent whose row the transaction has locked.
#[derive(FromRow)]
pub(crate) struct Locked {
    pub id: String,
    pub crew_id: String,
    pub caller_id: Option<String>,
    pub name: String,
    pub status: String,
    blocked: Option<Json<Block>>,
    pub is_stopped: bool,
    pub stop_requested: bool,
    /// The agents above it that wait for what it says when it is done.
    pub answers_to: Vec<String>,
    pub last_seq: i64,
}

impl Locked {
    /// Whether something else than a message makes it work: nobody stopped it, it does not work already, and nothing
    /// blocks it that has to end first.
    pub(crate) fn can_be_woken(&self) -> bool {
        !self.is_stopped && self.status != "working" && !self.is_blocked_for_now()
    }

    /// Whether it is blocked for a reason that ends without anyone writing to it.
    pub(crate) fn is_blocked_for_now(&self) -> bool {
        self.blocked
            .as_ref()
            .is_some_and(|block| block.0.kind.ends_by_itself())
    }
}

const LOCK: &str = "select id, crew_id, caller_id, name, status, blocked, is_stopped, stop_requested, answers_to, last_seq
    from agents";

pub(crate) fn no_agent() -> Error {
    Error::not_found("the agent")
}

pub(crate) async fn lock(connection: &mut PgConnection, id: &str) -> Result<Locked> {
    let query = format!("{LOCK} where id = $1 for no key update");
    let row: Option<Locked> = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(id)
        .fetch_optional(connection)
        .await
        .map_err(Error::internal)?;
    row.ok_or_else(no_agent)
}

/// Locks several agents in the order everyone does.
pub(crate) async fn lock_all(
    connection: &mut PgConnection,
    ids: &BTreeSet<String>,
) -> Result<Vec<Locked>> {
    let ids: Vec<&String> = ids.iter().collect();
    // plain bytes, like the order of the set
    let query = format!("{LOCK} where id = any($1) order by id collate \"C\" for no key update");
    sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(ids)
        .fetch_all(connection)
        .await
        .map_err(Error::internal)
}

/// The agent and everyone below it.
pub(crate) async fn subtree(connection: &mut PgConnection, id: &str) -> Result<BTreeSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "with recursive below as (
             select id from agents where id = $1
             union all select a.id from agents a join below b on a.caller_id = b.id)
         select id from below",
    )
    .bind(id)
    .fetch_all(connection)
    .await
    .map_err(Error::internal)?;
    Ok(ids.into_iter().collect())
}

/// The same, together with the agent that asks for it, which has to be allowed to act.
pub(crate) async fn lock_by(
    connection: &mut PgConnection,
    ids: &BTreeSet<String>,
    by: By<'_>,
) -> Result<Vec<Locked>> {
    let By::Agent { id, pod } = by else {
        return lock_all(connection, ids).await;
    };
    let mut all = ids.clone();
    all.insert(id.to_owned());
    let locked = lock_all(connection, &all).await?;
    let actor = locked.iter().find(|agent| agent.id == id);
    let actor = actor.ok_or_else(no_agent)?;
    if actor.stop_requested || actor.is_stopped {
        return Err(Error::conflict("you were stopped"));
    }
    hold_crew(connection, &actor.crew_id, pod).await?;
    Ok(locked)
}

/// Keeps the crew with this pod until the transaction ends. It is the last row everyone locks.
pub(crate) async fn hold_crew(connection: &mut PgConnection, id: &str, owner: &str) -> Result<()> {
    let holder: Option<Option<String>> =
        sqlx::query_scalar("select lease_owner from crews where id = $1 for no key update")
            .bind(id)
            .fetch_optional(connection)
            .await
            .map_err(Error::internal)?;
    if holder.flatten().as_deref() == Some(owner) {
        return Ok(());
    }
    Err(Error::conflict("another pod runs the crew now"))
}

/// Whether the one agent started the other, or one of those above it.
pub(crate) async fn is_above(
    connection: &mut PgConnection,
    above_id: &str,
    id: &str,
) -> Result<bool> {
    sqlx::query_scalar(
        "with recursive above as (
             select caller_id from agents where id = $1
             union all select a.caller_id from agents a join above b on a.id = b.caller_id)
         select exists (select 1 from above where caller_id = $2)",
    )
    .bind(id)
    .bind(above_id)
    .fetch_one(connection)
    .await
    .map_err(Error::internal)
}

/// Tells whoever runs crews that there is something to do in this one. Always with the crew's row locked, so that
/// nobody puts the crew to rest at the same moment.
pub(crate) async fn activate(connection: &mut PgConnection, crew_id: &str) -> Result<()> {
    sqlx::query("update crews set active = true where id = $1")
        .bind(crew_id)
        .execute(connection)
        .await
        .map_err(Error::internal)?;
    Ok(())
}

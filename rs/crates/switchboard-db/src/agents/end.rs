//! Stopping agents and deleting them, always with everyone below.

use std::collections::BTreeSet;

use switchboard_core::{
    Error, Result,
    event::EventBody,
    message::{NewMessage, Sender},
};

use super::{
    By,
    locks::{Locked, activate, is_above, lock_by, no_agent, subtree},
};
use crate::{Db, commit, events::EventLog, gone::gone, messages::tell};

/// What was removed with an agent.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Deleted {
    pub agent_ids: Vec<String>,
    /// The provider's IDs of their sandboxes, which the caller deletes.
    pub sandboxes: Vec<String>,
}

/// An agent and everyone below it, locked together with those above that wait for one of them.
struct Branch {
    tx: sqlx::PgTransaction<'static>,
    ids: BTreeSet<String>,
    locked: Vec<Locked>,
}

/// What agents outside of the branch are told that wait for an answer from inside.
struct Notice {
    name: &'static str,
    text: &'static str,
}

const STOPPED: Notice = Notice {
    name: "subagent-stopped",
    text: "Someone stopped these agents before they answered you. They rest until they get a message again:",
};
const DELETED: Notice = Notice {
    name: "subagent-deleted",
    text: "Someone deleted these agents. They will not answer you any more:",
};
const EXPIRED_NOTICE: Notice = Notice {
    name: "subagent-deleted",
    text: "These agents did nothing for so long that they were deleted. They will not answer you any more:",
};

impl Branch {
    fn members(&self) -> impl Iterator<Item = &Locked> {
        self.locked
            .iter()
            .filter(|agent| self.ids.contains(&agent.id))
    }

    /// Tells those outside that wait for someone inside, except the one that asked for this; `event` shows in the log
    /// of the agent that started the branch.
    async fn tell_others(
        &mut self,
        root: &Root,
        notice: &Notice,
        event: Option<&EventBody>,
        by: By<'_>,
    ) -> Result<()> {
        let (members, others): (Vec<&Locked>, Vec<&Locked>) = self
            .locked
            .iter()
            .partition(|agent| self.ids.contains(&agent.id));
        for other in others {
            let mut log = EventLog::of(other);
            if let Some(event) = event
                && root.caller_id.as_ref() == Some(&other.id)
            {
                log.append(&mut self.tx, event).await?;
            }
            let awaited: Vec<String> = members
                .iter()
                .filter(|agent| agent.answers_to.contains(&other.id))
                .map(|agent| format!("\n- '{}' ({})", agent.name, agent.id))
                .collect();
            if !awaited.is_empty() && !by.is(&other.id) {
                let from = Sender::Switchboard {
                    notice: notice.name.to_owned(),
                };
                let text = format!("{}{}", notice.text, awaited.concat());
                tell(&mut self.tx, &mut log, other, &NewMessage::text(from, text)).await?;
            }
            log.close(&mut self.tx).await?;
        }
        Ok(())
    }
}

/// The agent a branch begins with.
struct Root {
    name: String,
    crew_id: String,
    caller_id: Option<String>,
}

/// Nothing holds it: it did nothing for as long as its workspace keeps agents, it has no channel and no loop, and
/// nobody is below it.
const EXPIRED: &str = "a.last_active_at < now() - s.retention_days * interval '1 day' and a.status <> 'working'
    and not exists (select 1 from agents b where b.caller_id = a.id)
    and not exists (select 1 from loops l where l.agent_id = a.id)
    and not exists (select 1 from channels c where c.agent_id = a.id)
    and not exists (select 1 from tool_calls t where t.agent_id = a.id and t.status in ('pending', 'running'))";

impl Db {
    /// Locks the agent, everyone below it, its caller and those that wait for one of them. `None` when the agent is
    /// gone. While the locks were waited for, someone may have come in: then it begins again, so that nobody is
    /// missed and the order of the locks is kept.
    async fn branch(&self, id: &str, by: By<'_>) -> Result<Option<(Branch, Root)>> {
        loop {
            let mut tx = self.begin().await?;
            if let By::Agent { id: above_id, .. } = by
                && !is_above(&mut tx, above_id, id).await?
            {
                return Err(Error::invalid(format!("the agent {id} is not below you")));
            }
            let ids = subtree(&mut tx, id).await?;
            let mut wanted = with_others(&mut tx, &ids).await?;
            let locked = lock_by(&mut tx, &wanted, by).await?;
            let Some(root) = locked.iter().find(|agent| agent.id == id) else {
                return Ok(None);
            };
            let root = Root {
                name: root.name.clone(),
                crew_id: root.crew_id.clone(),
                caller_id: root.caller_id.clone(),
            };
            let ids_now = subtree(&mut tx, id).await?;
            wanted.retain(|id| locked.iter().any(|agent| agent.id == *id));
            if ids_now == ids && with_others(&mut tx, &ids_now).await?.is_subset(&wanted) {
                return Ok(Some((Branch { tx, ids, locked }, root)));
            }
        }
    }

    /// Halts the agent and everyone below it. Those that work are halted by the pod that runs them.
    pub async fn stop_agent(&self, id: &str, by: By<'_>) -> Result<()> {
        let (mut branch, root) = self.branch(id, by).await?.ok_or_else(no_agent)?;
        branch.tell_others(&root, &STOPPED, None, by).await?;
        let Branch {
            mut tx,
            ids,
            locked,
        } = branch;
        for agent in locked.iter().filter(|agent| ids.contains(&agent.id)) {
            let has_calls: bool = sqlx::query_scalar(
                "select exists (select 1 from tool_calls where agent_id = $1 and status <> 'done')",
            )
            .bind(&agent.id)
            .fetch_one(&mut *tx)
            .await
            .map_err(Error::internal)?;
            let runs = agent.status == "working" || has_calls;
            sqlx::query(
                "update agents set is_stopped = true, stop_requested = $2, answers_to = '{}',
                        status = case when $2 then status else 'sleeping' end,
                        blocked = case when $2 then blocked end
                 where id = $1",
            )
            .bind(&agent.id)
            .bind(runs)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
            let mut log = EventLog::of(agent);
            if !runs && !agent.is_stopped {
                let body = EventBody::Sleeping { stopped: true };
                log.append(&mut tx, &body).await?;
            }
            log.touch();
            log.close(&mut tx).await?;
        }
        activate(&mut tx, &root.crew_id).await?;
        commit(tx).await
    }

    /// Removes the agent with everyone below it. Nothing happens when it is gone already.
    pub async fn delete_agent(&self, id: &str, by: By<'_>) -> Result<Deleted> {
        match self.branch(id, by).await? {
            Some((branch, root)) => delete(branch, id, &root, &DELETED, by).await,
            None => Ok(Deleted::default()),
        }
    }

    /// Removes the agent if it is still expired; something may have happened to it since it was looked up.
    pub async fn delete_expired_agent(&self, id: &str) -> Result<Deleted> {
        let Some((mut branch, root)) = self.branch(id, By::Outside).await? else {
            return Ok(Deleted::default());
        };
        // whoever gives it a channel right now holds its row, too
        sqlx::query("select 1 from agents where id = $1 for update")
            .bind(id)
            .execute(&mut *branch.tx)
            .await
            .map_err(Error::internal)?;
        let query = format!(
            "select exists (select 1 from agents a join spaces s on s.id = a.space_id where a.id = $1 and {EXPIRED})"
        );
        let is_expired: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_one(&mut *branch.tx)
            .await
            .map_err(Error::internal)?;
        if !is_expired {
            return Ok(Deleted::default());
        }
        delete(branch, id, &root, &EXPIRED_NOTICE, By::Outside).await
    }

    /// Agents that nothing holds any more. Deleting them makes their callers candidates for the next look.
    pub async fn expired_agents(&self, limit: i64) -> Result<Vec<String>> {
        let query = format!(
            "select a.id from agents a join spaces s on s.id = a.space_id where {EXPIRED}
             order by a.last_active_at limit $1"
        );
        sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(limit)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)
    }
}

/// The agents, the caller of the first one, and those that wait for an answer of one of them.
async fn with_others(
    connection: &mut sqlx::PgConnection,
    ids: &BTreeSet<String>,
) -> Result<BTreeSet<String>> {
    let others: Vec<String> = sqlx::query_scalar(
        "select id from agents where id in (
             select caller_id from agents where id = any($1)
             union all select unnest(answers_to) from agents where id = any($1))",
    )
    .bind(ids.iter().collect::<Vec<_>>())
    .fetch_all(connection)
    .await
    .map_err(Error::internal)?;
    Ok(ids.iter().cloned().chain(others).collect())
}

async fn delete(
    mut branch: Branch,
    id: &str,
    root: &Root,
    notice: &Notice,
    by: By<'_>,
) -> Result<Deleted> {
    let sandboxes: Vec<String> = sqlx::query_scalar(
        "select provider_id from sandboxes where agent_id = any($1) and provider_id is not null",
    )
    .bind(branch.ids.iter().collect::<Vec<_>>())
    .fetch_all(&mut *branch.tx)
    .await
    .map_err(Error::internal)?;
    let event = EventBody::SubagentDeleted {
        subagent_id: id.to_owned(),
        name: root.name.clone(),
    };
    branch.tell_others(root, notice, Some(&event), by).await?;
    let logs: Vec<EventLog> = branch.members().map(EventLog::of).collect();
    for mut log in logs {
        log.touch();
        log.close(&mut branch.tx).await?;
    }
    let (deletion, what) = match root.caller_id {
        None => ("delete from crews where id = $1", root.crew_id.as_str()),
        Some(_) => ("delete from agents where id = $1", id),
    };
    sqlx::query(deletion)
        .bind(what)
        .execute(&mut *branch.tx)
        .await
        .map_err(Error::internal)?;
    if root.caller_id.is_none() {
        gone(&root.crew_id, &mut branch.tx).await?;
    }
    commit(branch.tx).await?;
    Ok(Deleted {
        agent_ids: branch.ids.into_iter().collect(),
        sandboxes,
    })
}

//! What agents work with now, and who works with what. Setups name environments, skills, memory stores and professions
//! inside JSON documents, where no foreign key protects them. So the workspace's row does: whoever saves a name
//! holds it (`hold_definitions`), and whoever deletes something or changes a profession has it alone
//! (`change_definitions`). It is locked before any agent.

use std::collections::HashMap;

use sqlx::{FromRow, PgConnection, types::Json};
use switchboard_core::{
    Error, Result,
    agent::{Link, resolve},
    profession::{Affected, ProfessionSpec},
    setup::{Deviations, Reference, Setup},
    space::Person,
};

use crate::Db;

/// What of a setup is looked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Used<'a> {
    Environment(&'a str),
    Skill(&'a str),
    MemoryStore(&'a str),
    /// As the source of an agent, or in the list of professions one may start.
    Profession(&'a str),
}

impl Used<'_> {
    fn is_in(self, setup: &Setup) -> bool {
        match self {
            Self::Environment(id) => setup.environment_id == id,
            Self::Skill(id) => setup.skill_ids.iter().any(|skill| skill == id),
            Self::MemoryStore(id) => setup.memory.iter().any(|store| store.memory_store_id == id),
            Self::Profession(id) => setup.profession_ids.iter().any(|known| known == id),
        }
    }
}

#[derive(FromRow)]
struct LinkRow {
    deviations: Json<Deviations>,
    spec: Option<Json<ProfessionSpec>>,
}

/// An agent as its setup is worked out.
#[derive(FromRow)]
struct Node {
    id: String,
    caller_id: Option<String>,
    source: String,
    profession_id: Option<String>,
    deviations: Json<Deviations>,
    spec: Option<Json<ProfessionSpec>>,
}

const NODES: &str =
    "select a.id, a.caller_id, a.source, a.profession_id, a.deviations, v.spec from agents a
    left join professions p on p.id = a.profession_id
    left join profession_versions v on v.profession_id = p.id and v.version = p.latest_version";

/// The setup the agent has now, which may be one it cannot work with (see `resolve`).
pub(crate) async fn setup_of(connection: &mut PgConnection, agent_id: &str) -> Result<Setup> {
    resolve(&chain_of(connection, agent_id).await?)
}

/// The agent and those it inherits from.
async fn chain_of(connection: &mut PgConnection, agent_id: &str) -> Result<Vec<Link>> {
    let rows: Vec<LinkRow> = sqlx::query_as(
        "with recursive chain as (
             select id, caller_id, source, profession_id, deviations, 0 as depth from agents where id = $1
             union all
             select a.id, a.caller_id, a.source, a.profession_id, a.deviations, c.depth + 1
             from agents a join chain c on a.id = c.caller_id and c.source = 'caller')
         select c.deviations, v.spec from chain c
         left join professions p on p.id = c.profession_id
         left join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
         order by c.depth",
    )
    .bind(agent_id)
    .fetch_all(connection)
    .await
    .map_err(Error::internal)?;
    if rows.is_empty() {
        return Err(Error::not_found("the agent"));
    }
    Ok(rows
        .into_iter()
        .map(|row| Link {
            deviations: row.deviations.0,
            profession: row.spec.map(|spec| spec.0.setup),
        })
        .collect())
}

/// The setup an agent has now, and the one it would have without its deviations; an agent without a source has none to
/// go back to. For people, who also repair what an agent cannot work with.
pub(crate) async fn setup_and_inherited(
    connection: &mut PgConnection,
    agent_id: &str,
) -> Result<(Setup, Option<Setup>)> {
    let mut chain = chain_of(connection, agent_id).await?;
    let setup = resolve(&chain)?;
    let stands_alone = matches!(chain.as_slice(), [only] if only.profession.is_none());
    if stands_alone {
        return Ok((setup, None));
    }
    if let Some(own) = chain.first_mut() {
        own.deviations = Deviations::default();
    }
    Ok((setup, Some(resolve(&chain)?)))
}

/// Whatever the workspace's definitions are now, they stay until the transaction ends.
pub(crate) async fn hold_definitions(connection: &mut PgConnection, space_id: &str) -> Result<()> {
    lock_space(connection, space_id, "share").await
}

/// Nobody else reads or changes what setups name until the transaction ends.
pub(crate) async fn change_definitions(
    connection: &mut PgConnection,
    space_id: &str,
) -> Result<()> {
    // new rows of the workspace, such as crews, may still refer to it
    lock_space(connection, space_id, "no key update").await
}

async fn lock_space(connection: &mut PgConnection, space_id: &str, mode: &str) -> Result<()> {
    let query = format!("select id from spaces where id = $1 for {mode}");
    let found: Option<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
        .bind(space_id)
        .fetch_optional(connection)
        .await
        .map_err(Error::internal)?;
    found
        .map(drop)
        .ok_or_else(|| Error::not_found("the workspace"))
}

/// The profession an agent of the workspace starts from.
pub(crate) async fn profession_for(
    connection: &mut PgConnection,
    space_id: &str,
    id: &str,
) -> Result<ProfessionSpec> {
    let spec: Option<Json<ProfessionSpec>> = sqlx::query_scalar(
        "select v.spec from professions p
         join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
         where p.id = $1 and p.space_id = $2",
    )
    .bind(id)
    .bind(space_id)
    .fetch_optional(connection)
    .await
    .map_err(Error::internal)?;
    spec.map(|spec| spec.0)
        .ok_or_else(|| Error::not_found("the profession"))
}

/// Everything the setup names exists in the workspace, whose definitions the caller holds.
pub(crate) async fn check_setup(
    connection: &mut PgConnection,
    space_id: &str,
    setup: &Setup,
) -> Result<()> {
    setup.validate()?;
    let environment = std::slice::from_ref(&setup.environment_id);
    let stores: Vec<String> = setup
        .memory
        .iter()
        .map(|memory| memory.memory_store_id.clone())
        .collect();
    let named: [(&str, &str, &[String]); 4] = [
        (
            "environments",
            "environment_id: there is no environment",
            environment,
        ),
        ("skills", "skill_ids: there is no skill", &setup.skill_ids),
        ("memory_stores", "memory: there is no memory store", &stores),
        (
            "professions",
            "profession_ids: there is no profession",
            &setup.profession_ids,
        ),
    ];
    for (table, complaint, ids) in named {
        if ids.is_empty() {
            continue;
        }
        let query = format!("select id from {table} where id = any($1) and space_id = $2");
        let found: Vec<String> = sqlx::query_scalar(sqlx::AssertSqlSafe(query))
            .bind(ids)
            .bind(space_id)
            .fetch_all(&mut *connection)
            .await
            .map_err(Error::internal)?;
        if let Some(missing) = ids.iter().find(|id| !found.contains(id)) {
            return Err(Error::invalid(format!("{complaint} {missing}")));
        }
    }
    Ok(())
}

/// The agents that have it in their setup, and the professions that name it.
pub(crate) async fn affected(
    connection: &mut PgConnection,
    space_id: &str,
    used: Used<'_>,
) -> Result<Affected> {
    let professions: Vec<(String, String, Json<ProfessionSpec>)> = sqlx::query_as(
        "select p.id, p.name, v.spec from professions p
         join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
         where p.space_id = $1 order by lower(p.name)",
    )
    .bind(space_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(Error::internal)?;
    let query = format!("{NODES} where a.space_id = $1");
    let nodes: Vec<Node> = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(space_id)
        .fetch_all(connection)
        .await
        .map_err(Error::internal)?;
    let tree = Tree::new(nodes);
    let agents = tree
        .nodes
        .keys()
        .filter(|id| {
            let inherits = matches!(used, Used::Profession(profession)
                if tree.origin(id).and_then(|node| node.profession_id.as_deref()) == Some(profession));
            inherits || tree.setup(id).is_ok_and(|setup| used.is_in(&setup))
        })
        .count();
    Ok(Affected {
        agents: i64::try_from(agents).map_err(Error::internal)?,
        professions: professions
            .into_iter()
            .filter(|(_, _, spec)| used.is_in(&spec.0.setup))
            .map(|(_, name, _)| name)
            .collect(),
    })
}

/// Agents with their callers, to work out many setups at once.
struct Tree {
    nodes: HashMap<String, Node>,
}

impl Tree {
    fn new(nodes: Vec<Node>) -> Self {
        Self {
            nodes: nodes
                .into_iter()
                .map(|node| (node.id.clone(), node))
                .collect(),
        }
    }

    /// The agent and those it inherits from, up to the first that does not inherit from its caller.
    fn chain(&self, id: &str) -> Vec<&Node> {
        let mut chain = Vec::new();
        let mut next = self.nodes.get(id);
        while let Some(node) = next {
            chain.push(node);
            next = node
                .caller_id
                .as_ref()
                .filter(|_| node.source == "caller")
                .and_then(|caller| self.nodes.get(caller));
        }
        chain
    }

    fn origin(&self, id: &str) -> Option<&Node> {
        self.chain(id).pop()
    }

    fn setup(&self, id: &str) -> Result<Setup> {
        let chain: Vec<Link> = self
            .chain(id)
            .into_iter()
            .map(|node| Link {
                deviations: node.deviations.0.clone(),
                profession: node.spec.as_ref().map(|spec| spec.0.setup.clone()),
            })
            .collect();
        resolve(&chain)
    }
}

/// Takes something that is being deleted out of every profession and every agent of the workspace, whose definitions
/// the caller has alone. The agents of a profession that goes are locked with the others, all in one order: the caller
/// changes them next.
pub(crate) async fn forget(
    connection: &mut PgConnection,
    space_id: &str,
    reference: Reference<'_>,
) -> Result<()> {
    let professions: Vec<(String, i32, Json<ProfessionSpec>)> = sqlx::query_as(
        "select p.id, p.latest_version, v.spec from professions p
         join profession_versions v on v.profession_id = p.id and v.version = p.latest_version
         where p.space_id = $1",
    )
    .bind(space_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(Error::internal)?;
    for (id, version, Json(mut spec)) in professions {
        if spec.setup.forget(reference) {
            save_version(connection, &id, version + 1, &spec, None).await?;
        }
    }
    let profession = match reference {
        Reference::Profession(id) => Some(id),
        Reference::Skill(_) | Reference::MemoryStore(_) => None,
    };
    let agents: Vec<(String, Json<Deviations>)> = sqlx::query_as(
        "select id, deviations from agents where space_id = $1 and (deviations <> '{}' or profession_id = $2)
         order by id collate \"C\" for no key update",
    )
    .bind(space_id)
    .bind(profession)
    .fetch_all(&mut *connection)
    .await
    .map_err(Error::internal)?;
    for (id, Json(mut deviations)) in agents {
        if deviations.forget(reference) {
            save_deviations(connection, &id, &deviations).await?;
        }
    }
    Ok(())
}

/// Makes a profession's next version its newest one.
pub(crate) async fn save_version(
    connection: &mut PgConnection,
    profession_id: &str,
    version: i32,
    spec: &ProfessionSpec,
    saved_by: Option<&Person>,
) -> Result<()> {
    sqlx::query(
        "insert into profession_versions (profession_id, version, spec, saved_by) values ($1, $2, $3, $4)",
    )
    .bind(profession_id)
    .bind(version)
    .bind(Json(spec))
    .bind(saved_by.map(Json))
    .execute(&mut *connection)
    .await
    .map_err(Error::internal)?;
    sqlx::query("update professions set latest_version = $2, name = $3 where id = $1")
        .bind(profession_id)
        .bind(version)
        .bind(spec.name.trim())
        .execute(connection)
        .await
        .map_err(crate::db_error("a profession"))?;
    Ok(())
}

pub(crate) async fn save_deviations(
    connection: &mut PgConnection,
    agent_id: &str,
    deviations: &Deviations,
) -> Result<()> {
    sqlx::query("update agents set deviations = $2, revision = revision + 1 where id = $1")
        .bind(agent_id)
        .bind(Json(deviations))
        .execute(connection)
        .await
        .map_err(Error::internal)?;
    Ok(())
}

impl Db {
    /// The setup an agent works with now; `Invalid` when it cannot work with it.
    pub async fn setup(&self, agent_id: &str) -> Result<Setup> {
        let mut connection = self.pool.acquire().await.map_err(Error::internal)?;
        let setup = setup_of(&mut connection, agent_id).await?;
        setup.validate()?;
        Ok(setup)
    }

    /// The setups of all agents of these crews; agents whose setup cannot be used are left out.
    pub async fn crew_setups(&self, crew_ids: &[String]) -> Result<HashMap<String, Setup>> {
        let query = format!("{NODES} where a.crew_id = any($1)");
        let nodes: Vec<Node> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(crew_ids)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        let tree = Tree::new(nodes);
        Ok(tree
            .nodes
            .keys()
            .filter_map(|id| {
                let setup = tree.setup(id).ok()?;
                setup.validate().is_ok().then(|| (id.clone(), setup))
            })
            .collect())
    }

    /// Who works with something of the workspace.
    pub async fn affected(&self, space_id: &str, used: Used<'_>) -> Result<Affected> {
        let mut connection = self.pool.acquire().await.map_err(Error::internal)?;
        affected(&mut connection, space_id, used).await
    }
}

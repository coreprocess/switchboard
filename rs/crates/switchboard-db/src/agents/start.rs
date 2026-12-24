//! Starting agents: the lead of a new crew, and agents below others.

use std::collections::BTreeSet;

use sqlx::types::Json;
use switchboard_core::{
    Error, Result,
    agent::{Agent, SandboxChoice, Source},
    event::EventBody,
    id::{Kind, new_id},
    message::NewMessage,
    profession::{ProfessionSpec, check_name},
    service::NewLead,
    setup::Deviations,
    text::clip,
};

use super::{
    By,
    locks::{lock, lock_by, no_agent},
};
use crate::{
    Db, commit,
    events::EventLog,
    gone::arrives,
    messages::deliver,
    setups::{check_setup, hold_definitions, profession_for, setup_of},
};

const MAX_TASK_CHARS: usize = 500;

/// A subagent to start.
#[derive(Debug, Clone)]
pub struct NewSubagent {
    /// The profession's name when absent; one that starts from its caller needs one.
    pub name: Option<String>,
    /// The caller, or one of the professions it may start.
    pub source: Source,
    pub deviations: Deviations,
    pub sandbox: SandboxChoice,
    /// The first message: its task.
    pub message: NewMessage,
}

/// What is written for a new agent, whoever started it.
struct Insert<'a> {
    space_id: &'a str,
    crew_id: &'a str,
    caller_id: Option<&'a str>,
    name: &'a str,
    source: &'a Source,
    deviations: &'a Deviations,
    /// Its own when absent.
    sandbox_of: Option<&'a str>,
    message: &'a NewMessage,
}

/// Writes the agent with its first message; it works from then on. Returns its ID.
async fn insert(tx: &mut sqlx::PgTransaction<'_>, new: Insert<'_>) -> Result<String> {
    if new.message.is_empty() {
        return Err(Error::invalid("the first message is empty"));
    }
    check_name(new.name)?;
    let id = new_id(Kind::Agent);
    let (source, profession_id) = match new.source {
        Source::Profession { profession_id } => ("profession", Some(profession_id)),
        Source::Caller => ("caller", None),
        Source::Own => ("own", None),
    };
    sqlx::query(
        "insert into agents (id, space_id, crew_id, caller_id, name, task, source, profession_id, deviations,
                             sandbox_of, status)
         values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'sleeping')",
    )
    .bind(&id)
    .bind(new.space_id)
    .bind(new.crew_id)
    .bind(new.caller_id)
    .bind(new.name.trim())
    .bind(clip(new.message.text.trim(), MAX_TASK_CHARS))
    .bind(source)
    .bind(profession_id)
    .bind(Json(new.deviations))
    .bind(new.sandbox_of.unwrap_or(&id))
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    let agent = lock(tx, &id).await?;
    let mut log = EventLog::of(&agent);
    deliver(tx, &mut log, &agent, new.message).await?;
    log.close(tx).await?;
    Ok(id)
}

fn name_or<'a>(
    name: Option<&'a String>,
    profession: Option<&'a ProfessionSpec>,
) -> Result<&'a str> {
    name.or(profession.map(|spec| &spec.name))
        .map(String::as_str)
        .ok_or_else(|| Error::invalid("name: an agent without a profession needs one"))
}

/// Starts an agent below another one, which gets what it says at the end of its turn. Checks that it gets no more
/// than its caller has or the profession brings. Returns its ID and its name.
async fn start_below(
    tx: &mut sqlx::PgTransaction<'_>,
    caller_id: &str,
    new: &NewSubagent,
) -> Result<(String, String)> {
    let (space_id, crew_id, sandbox_of): (String, String, String) =
        sqlx::query_as("select space_id, crew_id, sandbox_of from agents where id = $1")
            .bind(caller_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(Error::internal)?;
    let caller = setup_of(tx, caller_id).await?;
    let (setup, profession) = match &new.source {
        Source::Caller => (caller.with(&new.deviations), None),
        Source::Profession { profession_id } => {
            if !caller.profession_ids.contains(profession_id) {
                return Err(Error::invalid(format!(
                    "the profession {profession_id} is not one of those you may start"
                )));
            }
            let profession = profession_for(tx, &space_id, profession_id).await?;
            (profession.setup.with(&new.deviations), Some(profession))
        }
        Source::Own => {
            return Err(Error::invalid(
                "a subagent starts from its caller or from a profession",
            ));
        }
    };
    caller.check_passed_on(profession.as_ref().map(|spec| &spec.setup), None, &setup)?;
    // with a profession comes another environment, so also another sandbox
    let shares = profession.is_none() && new.sandbox == SandboxChoice::Shared;
    if shares && new.deviations.memory.is_some() {
        return Err(Error::invalid(
            "memory: everyone in a sandbox has the same memory; give the subagent a sandbox of its own",
        ));
    }
    check_setup(tx, &space_id, &setup).await?;
    let name = name_or(new.name.as_ref(), profession.as_ref())?;
    let id = insert(
        tx,
        Insert {
            space_id: &space_id,
            crew_id: &crew_id,
            caller_id: Some(caller_id),
            name,
            source: &new.source,
            deviations: &new.deviations,
            sandbox_of: shares.then_some(sandbox_of.as_str()),
            message: &new.message,
        },
    )
    .await?;
    Ok((id, name.trim().to_owned()))
}

impl Db {
    /// Starts a crew with one agent, which works from now on.
    pub async fn start_lead(&self, new: &NewLead) -> Result<Agent> {
        self.start(&new_id(Kind::Crew), new, false).await
    }

    /// The same for a crew that was announced with `expect_crew`.
    pub async fn start_expected_crew(&self, crew_id: &str, new: &NewLead) -> Result<Agent> {
        self.start(crew_id, new, true).await
    }

    async fn start(&self, crew_id: &str, new: &NewLead, is_expected: bool) -> Result<Agent> {
        self.space_for(&new.space_id).await?;
        if let Some(budget) = &new.budget {
            budget.validate()?;
        }
        let mut tx = self.begin().await?;
        if is_expected {
            arrives(crew_id, &mut tx).await?;
        }
        hold_definitions(&mut tx, &new.space_id).await?;
        let (setup, profession) = match &new.source {
            Source::Own => (new.deviations.alone()?, None),
            Source::Profession { profession_id } => {
                let profession = profession_for(&mut tx, &new.space_id, profession_id).await?;
                (profession.setup.with(&new.deviations), Some(profession))
            }
            Source::Caller => return Err(Error::invalid("a lead has no caller")),
        };
        check_setup(&mut tx, &new.space_id, &setup).await?;
        sqlx::query(
            "insert into crews (id, space_id, started_by, budget_override) values ($1, $2, $3, $4)",
        )
        .bind(crew_id)
        .bind(&new.space_id)
        .bind(new.started_by.as_ref().map(Json))
        .bind(new.budget.as_ref().map(Json))
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        let id = insert(
            &mut tx,
            Insert {
                space_id: &new.space_id,
                crew_id,
                caller_id: None,
                name: name_or(new.name.as_ref(), profession.as_ref())?,
                source: &new.source,
                deviations: &new.deviations,
                sandbox_of: None,
                message: &new.message,
            },
        )
        .await?;
        commit(tx).await?;
        self.agent(&id).await?.ok_or_else(no_agent)
    }

    /// Starts an agent below another one, which this pod runs. Returns its ID and its name.
    pub async fn start_subagent(
        &self,
        caller_id: &str,
        pod: &str,
        new: &NewSubagent,
    ) -> Result<(String, String)> {
        let caller = self.agent(caller_id).await?.ok_or_else(no_agent)?;
        let mut tx = self.begin().await?;
        hold_definitions(&mut tx, &caller.space_id).await?;
        let by = By::Agent { id: caller_id, pod };
        let locked = lock_by(&mut tx, &BTreeSet::new(), by).await?;
        let caller = locked.first().ok_or_else(no_agent)?;
        let (agent_id, name) = start_below(&mut tx, caller_id, new).await?;
        let mut log = EventLog::of(caller);
        let body = EventBody::SubagentStarted {
            subagent_id: agent_id.clone(),
            name: name.clone(),
        };
        log.append(&mut tx, &body).await?;
        log.close(&mut tx).await?;
        commit(tx).await?;
        Ok((agent_id, name))
    }
}

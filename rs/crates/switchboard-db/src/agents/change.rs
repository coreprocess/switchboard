//! Changing the name of an agent and how it differs from its source.

use std::collections::BTreeSet;

use sqlx::PgConnection;
use switchboard_core::{
    Error, Result,
    agent::{Agent, Source},
    profession::check_name,
    setup::{Deviations, Setup},
};

use super::{
    AgentWithSetup, By,
    locks::{is_above, lock_by, no_agent},
    read, read_with_setup,
};
use crate::{
    Db, commit,
    setups::{check_setup, hold_definitions, profession_for, save_deviations, setup_of},
};

impl Db {
    /// Changes the name and the deviations of an agent, which works with them from its next step on. `based_on`: only
    /// if nobody changed it since that revision. An agent changes only those below it, and passes on only what it
    /// has itself.
    pub async fn update_agent(
        &self,
        id: &str,
        name: &str,
        deviations: &Deviations,
        based_on: Option<i32>,
        by: By<'_>,
    ) -> Result<AgentWithSetup> {
        check_name(name)?;
        let space_id = self.agent(id).await?.ok_or_else(no_agent)?.space_id;
        let mut tx = self.begin().await?;
        hold_definitions(&mut tx, &space_id).await?;
        lock_by(&mut tx, &BTreeSet::from([id.to_owned()]), by).await?;
        let agent = read(&mut *tx, id).await?.ok_or_else(no_agent)?;
        if based_on.is_some_and(|revision| revision != agent.revision) {
            return Err(Error::conflict("the agent was changed meanwhile"));
        }
        // what it has without its deviations
        let source = match &agent.source {
            Source::Own => None,
            Source::Profession { profession_id } => Some(
                profession_for(&mut tx, &agent.space_id, profession_id)
                    .await?
                    .setup,
            ),
            Source::Caller => {
                let caller = agent.caller_id.as_deref().ok_or_else(no_agent)?;
                Some(setup_of(&mut tx, caller).await?)
            }
        };
        let setup = changed_setup(&agent, source.as_ref(), deviations)?;
        if let By::Agent { id: above_id, .. } = by {
            check_change(&mut tx, above_id, &agent, source.as_ref(), &setup).await?;
        }
        check_setup(&mut tx, &agent.space_id, &setup).await?;
        save_deviations(&mut tx, id, deviations).await?;
        sqlx::query("update agents set name = $2 where id = $1")
            .bind(id)
            .bind(name.trim())
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        // read before anyone else can change it: the revision stands for exactly what was saved here
        let saved = read_with_setup(&mut tx, id).await?;
        commit(tx).await?;
        Ok(saved)
    }
}

/// The setup the agent would have with these deviations, if it may have them.
fn changed_setup(agent: &Agent, source: Option<&Setup>, deviations: &Deviations) -> Result<Setup> {
    if agent.sandbox_of != agent.id && deviations.memory.is_some() {
        return Err(Error::invalid(
            "memory: everyone in a sandbox has the same memory, and this agent has none of its own",
        ));
    }
    if agent.source == Source::Caller && deviations.environment_id.is_some() {
        return Err(Error::invalid(
            "environment_id: a subagent works in the environment of its caller",
        ));
    }
    source.map_or_else(|| deviations.alone(), |source| Ok(source.with(deviations)))
}

/// Whether the agent above may change this one so. What it had before, such as something a person gave it, it may keep.
async fn check_change(
    connection: &mut PgConnection,
    above_id: &str,
    agent: &Agent,
    source: Option<&Setup>,
    setup: &Setup,
) -> Result<()> {
    if !is_above(connection, above_id, &agent.id).await? {
        return Err(Error::invalid(format!(
            "the agent {} is not below you",
            agent.id
        )));
    }
    let before = setup_of(connection, &agent.id).await?;
    let above = setup_of(connection, above_id).await?;
    above.check_passed_on(source, Some(&before), setup)
}

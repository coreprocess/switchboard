//! What an agent works with right now. It is read anew before each request to its model, so every change of its setup
//! applies from the next step of its work on.

mod basis;
mod facts;
mod prompt;
mod servers;
mod toolbox;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use switchboard_core::{agent::Agent, model::ToolSpec};
use switchboard_db::run::Worker;

use crate::{
    crew::Member,
    flow::{Flow, Halt},
};
pub(crate) use basis::Basis;
use facts::Facts;
pub(crate) use servers::Servers;
pub(crate) use toolbox::{Route, has_artifacts, has_sandbox, reads_files};

/// What precedes an agent's messages in every request, as the last one had it. Models reject their earlier reasoning
/// when anything before it has changed, and providers find only unchanged beginnings in their caches: it is compared
/// before each request and changes only when the setup did.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Prefix {
    pub system: String,
    pub tools: Vec<ToolSpec>,
    pub routes: BTreeMap<String, Route>,
    /// What of the setup the agent has been told about.
    facts: Facts,
}

pub(crate) struct Live {
    pub prefix: Prefix,
    /// The prefix differs from the one that is stored.
    pub is_changed: bool,
    /// What is different for the agent since its last request, one line each.
    pub changes: Vec<String>,
}

impl Member {
    /// Everything that precedes the agent's messages now, and what of it is new.
    pub async fn live(&self, worker: &Worker, basis: &Basis) -> Flow<Live> {
        let kept: Option<Prefix> = self.engine().db.prefix(&self.id).await?;
        let agent = self.engine().db.agent(&self.id).await?;
        let agent: Agent = agent.ok_or(Halt::Gone)?;
        let toolbox = self.toolbox(&agent, basis, kept.as_ref()).await?;
        let surroundings = self.surroundings(worker, &agent, basis).await?;
        let facts = Facts::new(basis, &surroundings, &toolbox, kept.as_ref());
        let prefix = Prefix {
            system: prompt::write(&agent, basis, &surroundings, &toolbox),
            tools: toolbox.specs,
            routes: toolbox.routes,
            facts,
        };
        let mut changes = prefix.facts.since(kept.as_ref().map(|kept| &kept.facts));
        if let Some(kept) = &kept {
            changes.extend(facts::tool_changes(&kept.routes, &prefix.routes));
        }
        Ok(Live {
            is_changed: kept.as_ref() != Some(&prefix),
            prefix,
            changes,
        })
    }
}

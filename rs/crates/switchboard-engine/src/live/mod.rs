//! What an agent works with right now. It is read anew before each request to its model, so every change of its setup
//! applies from the next step of its work on.

mod basis;
mod facts;
mod prompt;
mod servers;
mod toolbox;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use switchboard_core::{agent::Agent, event::ProblemKind, model::ToolSpec};
use switchboard_db::run::Worker;

use crate::{
    crew::Member,
    flow::{Flow, Halt},
};
pub(crate) use basis::Basis;
use facts::Facts;
pub(crate) use servers::Servers;
use toolbox::Toolbox;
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
    /// What the readers of the agent's log are shown now: the failures of MCP servers that are new for this agent.
    /// They are noted with the prefix, in one step, so that each is shown once.
    pub problems: Vec<(ProblemKind, String)>,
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
        let problems = failures(&toolbox, kept.as_ref());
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
            problems,
        })
    }
}

/// The failures of MCP servers that the readers of this agent's log have not been shown. The agents of a crew share
/// the connections, and each has a log of its own; a server that stays as it is, is asked again and again, and its
/// failure is news only once.
fn failures(toolbox: &Toolbox, kept: Option<&Prefix>) -> Vec<(ProblemKind, String)> {
    let failed = toolbox.unavailable.iter().filter_map(|missing| {
        let (kind, cause) = missing.failure.as_ref()?;
        let is_shown = kept.is_some_and(|kept| kept.facts.has_shown(&missing.server, *cause));
        let message = format!(
            "The agent goes on without the MCP server '{}': {}",
            missing.server, missing.reason
        );
        (!is_shown).then_some((*kind, message))
    });
    failed.collect()
}

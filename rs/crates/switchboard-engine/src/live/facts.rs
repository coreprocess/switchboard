//! What an agent knows about its setup, so that it is told when something of it changes.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use switchboard_core::{
    environment::Networking,
    memory::MemoryAccess,
    text::{clip, quoted},
};

use super::{
    Basis, Prefix,
    prompt::Surroundings,
    servers::MAX_REASON_CHARS,
    toolbox::{Route, Toolbox},
};
use crate::{
    mcp::Cause,
    workspace::{MEMORY_ROOT, skill_dir},
};

/// Only so many names of tools are listed in one line.
const LISTED_TOOLS: usize = 30;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Facts {
    model: String,
    effort: Option<String>,
    environment_id: String,
    /// Of the setup's own text.
    instructions: String,
    /// Name → version.
    skills: BTreeMap<String, i32>,
    stores: BTreeMap<String, MemoryAccess>,
    /// Variables with credentials, and the hosts that take them.
    variables: BTreeMap<String, Vec<String>>,
    /// Those of them that stand for a GitHub App: the accounts the credential names, and whether it is for all the
    /// app is installed for. Prefixes stored before this was known have none.
    #[serde(default)]
    github: BTreeMap<String, (Vec<String>, bool)>,
    /// What the sandbox may reach.
    network: Option<Networking>,
    /// ID → name.
    professions: BTreeMap<String, String>,
    /// The provider's ID of the newest sandbox the agent had.
    sandbox: Option<String>,
    /// The MCP servers of the environment.
    servers: BTreeSet<String>,
    /// Those of them without a connection, and why.
    unavailable: BTreeMap<String, String>,
    /// Those of them that failed, and the cause the readers of the agent's log were shown last, as the word of
    /// `Cause`: no text of a failure is kept here. A failure is shown when it is not here: a new one, one with
    /// another cause, and one after the server was available again. Prefixes stored before this was kept have none.
    #[serde(default)]
    shown: BTreeMap<String, String>,
}

impl Facts {
    pub fn new(
        basis: &Basis,
        surroundings: &Surroundings,
        toolbox: &Toolbox,
        kept: Option<&Prefix>,
    ) -> Self {
        let known = kept.map(|kept| &kept.facts);
        let setup = &basis.setup;
        Self {
            model: setup.model.id.clone(),
            effort: setup
                .model
                .effort
                .map(|effort| format!("{effort:?}").to_lowercase()),
            environment_id: basis.environment.id.clone(),
            instructions: digest(setup.system.as_deref().unwrap_or_default()),
            skills: surroundings
                .skills
                .iter()
                .map(|skill| (skill.name.clone(), skill.latest_version))
                .collect(),
            stores: surroundings
                .mounts
                .iter()
                .map(|mount| (mount.store.name.clone(), mount.access))
                .collect(),
            variables: surroundings
                .variables
                .iter()
                .map(|variable| (variable.name.clone(), variable.hosts.clone()))
                .collect(),
            github: surroundings
                .variables
                .iter()
                .filter_map(|variable| {
                    let app = variable.github.as_ref()?;
                    let accounts = (app.accounts.clone(), app.all_accounts);
                    Some((variable.name.clone(), accounts))
                })
                .collect(),
            network: Some(surroundings.networking.clone()),
            professions: surroundings
                .professions
                .iter()
                .map(|profession| (profession.id.clone(), profession.spec.name.clone()))
                .collect(),
            // between a lost sandbox and the next one there is nothing to say yet
            sandbox: surroundings
                .sandbox_id
                .clone()
                .or_else(|| known?.sandbox.clone()),
            servers: basis
                .environment
                .spec
                .mcp_servers
                .iter()
                .map(|server| server.name.clone())
                .collect(),
            unavailable: toolbox
                .unavailable
                .iter()
                .map(|missing| {
                    // the wording of a failure changes from try to try; the first one stays, at the length that
                    // holds now, whenever it was kept
                    let first = known.and_then(|known| known.unavailable.get(&missing.server));
                    let reason = clip(first.unwrap_or(&missing.reason), MAX_REASON_CHARS);
                    (missing.server.clone(), reason)
                })
                .collect(),
            shown: toolbox
                .unavailable
                .iter()
                .filter_map(|missing| {
                    let (_, cause) = missing.failure.as_ref()?;
                    Some((missing.server.clone(), cause.to_string()))
                })
                .collect(),
        }
    }

    /// Whether the readers of the agent's log were shown this failure of the server, and none since.
    pub fn has_shown(&self, server: &str, cause: Cause) -> bool {
        let shown = self.shown.get(server);
        shown.is_some_and(|shown| *shown == cause.to_string())
    }

    /// What is different, as the agent is told. A new agent knows everything from its instructions, except which
    /// servers are missing: that is no part of them, since it changes too often.
    pub fn since(&self, known: Option<&Self>) -> Vec<String> {
        let mut changes = Vec::new();
        let nothing = BTreeMap::new();
        if let Some(known) = known {
            self.compare(known, &mut changes);
        }
        let missing = known.map_or(&nothing, |known| &known.unavailable);
        for (server, reason) in &self.unavailable {
            if !missing.contains_key(server) {
                changes.push(format!(
                    "The MCP server {} is not available: {}",
                    quoted(server),
                    quoted(reason)
                ));
            }
        }
        for server in missing
            .keys()
            .filter(|server| !self.unavailable.contains_key(*server))
        {
            changes.push(if self.servers.contains(server) {
                format!("The MCP server {} is available now.", quoted(server))
            } else {
                format!("The MCP server {} was taken away.", quoted(server))
            });
        }
        changes
    }

    fn compare(&self, known: &Self, changes: &mut Vec<String>) {
        if (&self.model, &self.effort) != (&known.model, &known.effort) {
            let effort = self.effort.as_deref().unwrap_or("its default");
            changes.push(format!(
                "Your model is now {}, effort: {effort}.",
                quoted(&self.model)
            ));
        }
        if self.instructions != known.instructions {
            changes.push("Your instructions were changed; what you see now counts.".to_owned());
        }
        if self.environment_id != known.environment_id {
            changes.push("You work in another environment now.".to_owned());
        }
        if self.sandbox != known.sandbox && known.sandbox.is_some() {
            changes.push(format!(
                "Your sandbox was replaced by a new one: every file outside {MEMORY_ROOT} is gone, and so is what ran \
                 there. Skills and files from messages are put back."
            ));
        }
        self.compare_skills(known, changes);
        for (name, access) in &self.stores {
            let path = format!("{MEMORY_ROOT}/{name}");
            let how = match access {
                MemoryAccess::ReadWrite => "to read and write",
                MemoryAccess::ReadOnly => "to read only",
            };
            match known.stores.get(name) {
                None => changes.push(format!("New memory store: {path}, {how}.")),
                Some(before) if before != access => {
                    changes.push(format!("The memory store {path} is now {how}."));
                }
                Some(_) => {}
            }
        }
        for name in known
            .stores
            .keys()
            .filter(|name| !self.stores.contains_key(*name))
        {
            changes.push(format!(
                "The memory store {MEMORY_ROOT}/{name} was taken away."
            ));
        }
        self.compare_access(known, changes);
        for (id, name) in &self.professions {
            if !known.professions.contains_key(id) {
                changes.push(format!(
                    "You may now start subagents from the profession {}.",
                    quoted(name)
                ));
            }
        }
        for (id, name) in &known.professions {
            if !self.professions.contains_key(id) {
                changes.push(format!(
                    "You may no longer start subagents from the profession {}.",
                    quoted(name)
                ));
            }
        }
    }

    fn compare_access(&self, known: &Self, changes: &mut Vec<String>) {
        if self.network != known.network {
            changes.push(
                "The hosts your sandbox reaches were changed; your instructions name them."
                    .to_owned(),
            );
        }
        for (name, hosts) in &self.variables {
            match known.variables.get(name) {
                None => changes.push(format!(
                    "New environment variable with a credential: {name}, for {}.",
                    hosts.join(", ")
                )),
                Some(before) if before != hosts => changes.push(format!(
                    "The environment variable {name} is now for {}.",
                    hosts.join(", ")
                )),
                Some(_) => {}
            }
        }
        for name in known
            .variables
            .keys()
            .filter(|name| !self.variables.contains_key(*name))
        {
            changes.push(format!("The environment variable {name} was taken away."));
        }
        // a variable that is new was named above
        for (name, accounts) in &self.github {
            let before = known.github.get(name);
            if before.is_some_and(|before| before != accounts) {
                changes.push(format!(
                    "The environment variable {name} is now for other accounts on GitHub; your instructions say \
                     which."
                ));
            }
        }
    }

    fn compare_skills(&self, known: &Self, changes: &mut Vec<String>) {
        for (name, version) in &self.skills {
            let path = format!("{}/SKILL.md", skill_dir(name));
            match known.skills.get(name) {
                None => changes.push(format!("New skill: {} ({path}).", quoted(name))),
                Some(before) if before != version => changes.push(format!(
                    "The skill {} was changed; read {path} again before you use it.",
                    quoted(name)
                )),
                Some(_) => {}
            }
        }
        for name in known
            .skills
            .keys()
            .filter(|name| !self.skills.contains_key(*name))
        {
            changes.push(format!("The skill {} was taken away.", quoted(name)));
        }
    }
}

/// Tools that came or went, or whose calls now need a person's approval, or no longer.
pub(super) fn tool_changes(
    before: &BTreeMap<String, Route>,
    now: &BTreeMap<String, Route>,
) -> Vec<String> {
    let new = now.keys().filter(|name| !before.contains_key(*name));
    let gone = before.keys().filter(|name| !now.contains_key(*name));
    let both = |asks: bool| {
        now.iter().filter_map(move |(name, route)| {
            let known = before.get(name)?;
            (route.asks() == asks && known.asks() != asks).then_some(name)
        })
    };
    [
        ("New tools", new.collect::<Vec<_>>()),
        ("Tools you do not have any more", gone.collect()),
        ("Calls that a person has to allow now", both(true).collect()),
        (
            "Calls that need no approval any more",
            both(false).collect(),
        ),
    ]
    .into_iter()
    .filter(|(_, names)| !names.is_empty())
    .map(|(what, names)| {
        let listed: Vec<&str> = names
            .iter()
            .take(LISTED_TOOLS)
            .map(|name| name.as_str())
            .collect();
        let rest = match names.len() - listed.len() {
            0 => String::new(),
            more => format!(" and {more} more"),
        };
        format!("{what}: {}{rest}.", listed.join(", "))
    })
    .collect()
}

fn digest(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use switchboard_core::tool::Permission;

    use super::*;
    use crate::mcp::Breakdown;

    #[test]
    fn a_change_is_told_once() {
        let before = Facts {
            model: "a".into(),
            skills: BTreeMap::from([("report".into(), 1), ("old".into(), 1)]),
            sandbox: Some("one".into()),
            github: BTreeMap::from([("GITHUB_TOKEN".into(), (vec!["acme".into()], false))]),
            ..Facts::default()
        };
        let now = Facts {
            model: "b".into(),
            skills: BTreeMap::from([("report".into(), 2), ("new".into(), 1)]),
            stores: BTreeMap::from([("notes".into(), MemoryAccess::ReadOnly)]),
            sandbox: Some("two".into()),
            unavailable: BTreeMap::from([("logs".into(), "no answer".into())]),
            github: BTreeMap::from([
                ("GITHUB_TOKEN".into(), (vec!["acme".into()], true)),
                // what was not known before is no change
                ("OTHER_TOKEN".into(), (Vec::new(), true)),
            ]),
            ..Facts::default()
        };
        let changes = now.since(Some(&before));
        assert_eq!(changes.len(), 8, "{changes:#?}");
        let told = "The environment variable GITHUB_TOKEN is now for other accounts on GitHub; your instructions \
                    say which.";
        assert!(changes.iter().any(|change| change == told), "{changes:#?}");
        assert!(now.since(Some(&now)).is_empty());
        // what the readers of the log were shown is another matter: the latest cause of each failure
        let down = Cause::Failed(Breakdown::Status(503));
        assert!(!now.has_shown("logs", down));
        let shown = Facts {
            shown: BTreeMap::from([("logs".into(), "status-503".into())]),
            ..now.clone()
        };
        assert!(shown.has_shown("logs", down));
        assert!(!shown.has_shown("logs", Cause::Refused));
        assert!(!shown.has_shown("logs", Cause::Failed(Breakdown::Status(500))));
        assert!(!shown.has_shown("other", down));
        // a new agent only hears of the missing server
        assert_eq!(now.since(None).len(), 1);
        let later = |servers: &[&str]| {
            let servers = servers.iter().map(|name| (*name).to_owned()).collect();
            let facts = Facts {
                servers,
                unavailable: BTreeMap::new(),
                ..now.clone()
            };
            facts.since(Some(&now)).join("")
        };
        assert_eq!(
            later(&["logs"]),
            "The MCP server \"logs\" is available now."
        );
        assert_eq!(later(&[]), "The MCP server \"logs\" was taken away.");
    }

    /// Agents that worked before a variable's accounts were noted are told nothing about them: nothing changed.
    #[test]
    fn a_prefix_from_before_knows_no_accounts_and_tells_of_none() {
        let accounts = (vec!["acme".to_owned()], false);
        let now = Facts {
            model: "a".into(),
            variables: BTreeMap::from([("GITHUB_TOKEN".into(), vec!["github.com".into()])]),
            github: BTreeMap::from([("GITHUB_TOKEN".into(), accounts)]),
            ..Facts::default()
        };
        let mut stored = serde_json::to_value(&now).expect("JSON");
        let fields = stored.as_object_mut().expect("an object");
        assert!(fields.remove("github").is_some());
        let before: Facts = serde_json::from_value(stored).expect("it is still read");
        assert!(before.github.is_empty());
        assert_eq!(now.since(Some(&before)), Vec::<String>::new());
        // the next change is told
        let later = Facts {
            github: BTreeMap::from([("GITHUB_TOKEN".into(), (Vec::new(), true))]),
            ..now.clone()
        };
        assert_eq!(later.since(Some(&now)).len(), 1);
    }

    #[test]
    fn tools_that_came_and_went_are_named() {
        let route = |permission| Route::BuiltIn { permission };
        let before = BTreeMap::from([
            ("bash".to_owned(), route(Permission::AlwaysAllow)),
            ("read".to_owned(), route(Permission::AlwaysAllow)),
        ]);
        let now = BTreeMap::from([
            ("bash".to_owned(), route(Permission::AlwaysAsk)),
            ("write".to_owned(), route(Permission::AlwaysAllow)),
        ]);
        assert_eq!(
            tool_changes(&before, &now),
            [
                "New tools: write.",
                "Tools you do not have any more: read.",
                "Calls that a person has to allow now: bash.",
            ]
        );
    }
}

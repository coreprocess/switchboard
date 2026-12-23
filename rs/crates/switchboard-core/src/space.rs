//! Workspaces ("spaces" in code and in the API): each holds its own professions, agents, environments, skills and
//! memory stores, and people get their rights per workspace.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    Error, Result, Timestamp, agent::Agent, credential::is_same_server, crew::Crew,
    environment::Environment, memory::MemoryStore, profession::Profession, skill::Skill,
};

const MAX_NAME_CHARS: usize = 128;
const DEFAULT_RETENTION_DAYS: i32 = 90;
const MAX_RETENTION_DAYS: i32 = 3_650;

const fn default_retention() -> i32 {
    DEFAULT_RETENTION_DAYS
}

/// What an admin configures.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SpaceSpec {
    pub name: String,
    /// Agents that did nothing for so many days are deleted, unless they have a channel, a loop or agents below them.
    #[serde(default = "default_retention")]
    pub retention_days: i32,
    /// The MCP servers the workspace's environments and credentials may name. Switchboard calls them itself, from inside
    /// its network. It has no default: a change that leaves the list out would take every server away.
    pub mcp_servers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Space {
    pub id: String,
    #[serde(flatten)]
    pub spec: SpaceSpec,
    /// Counts the changes; what an update is based on.
    pub revision: i32,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl SpaceSpec {
    pub fn validate(&self) -> Result<()> {
        let name_chars = self.name.trim().chars().count();
        if name_chars == 0 || name_chars > MAX_NAME_CHARS {
            return Err(Error::invalid(format!(
                "name: 1 to {MAX_NAME_CHARS} characters"
            )));
        }
        if !(1..=MAX_RETENTION_DAYS).contains(&self.retention_days) {
            return Err(Error::invalid(format!(
                "retention_days: 1 to {MAX_RETENTION_DAYS}"
            )));
        }
        for server in &self.mcp_servers {
            let is_address = url::Url::parse(server)
                .is_ok_and(|url| matches!(url.scheme(), "https" | "http") && url.has_host());
            if !is_address {
                return Err(Error::invalid(format!(
                    "mcp_servers: '{server}' is not a web address"
                )));
            }
        }
        Ok(())
    }

    /// Refuses a server the workspace does not allow.
    pub fn check_server(&self, url: &str) -> Result<()> {
        if self
            .mcp_servers
            .iter()
            .any(|allowed| is_same_server(allowed, url))
        {
            return Ok(());
        }
        Err(Error::invalid(format!(
            "the workspace '{}' does not allow the MCP server {url}; an admin can add it",
            self.name
        )))
    }
}

/// Something that belongs to a workspace.
pub trait InSpace {
    fn space_id(&self) -> &str;
}

macro_rules! in_space {
    ($($thing:ty),*) => {
        $(impl InSpace for $thing {
            fn space_id(&self) -> &str {
                &self.space_id
            }
        })*
    };
}

in_space!(Agent, Crew, Environment, MemoryStore, Profession, Skill);

/// One thing a person may do in a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Right {
    Run,
    ReadAll,
    ContinueAll,
    Configure,
}

/// What a person may do in a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Rights {
    /// Start agents from professions; read, message, stop and delete one's own.
    #[serde(default)]
    pub run: bool,
    /// Read every agent and the memory stores.
    #[serde(default)]
    pub read_all: bool,
    /// Message agents of others, stop them and decide about their calls; needs `read_all`.
    #[serde(default)]
    pub continue_all: bool,
    /// Change professions, environments with their credentials, skills and memory stores; start agents with a
    /// setup of one's own, change and delete every agent.
    #[serde(default)]
    pub configure: bool,
}

impl Rights {
    pub const ALL: Self = Self {
        run: true,
        read_all: true,
        continue_all: true,
        configure: true,
    };

    pub const fn has(self, right: Right) -> bool {
        match right {
            Right::Run => self.run,
            Right::ReadAll => self.read_all,
            Right::ContinueAll => self.continue_all,
            Right::Configure => self.configure,
        }
    }

    pub const fn any(self) -> bool {
        self.run || self.read_all || self.continue_all || self.configure
    }

    /// What a member can be given.
    pub fn validate(self) -> Result<()> {
        if !self.any() {
            return Err(Error::invalid(
                "a member has at least one right; remove the member instead",
            ));
        }
        if self.continue_all && !self.read_all {
            return Err(Error::invalid(
                "continue_all: whoever writes to the agents of others must be able to read them (read_all)",
            ));
        }
        Ok(())
    }
}

/// Someone who signed in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Person {
    /// The Entra object ID.
    pub id: String,
    pub name: String,
}

/// A person with rights in a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Member {
    #[serde(flatten)]
    pub person: Person,
    #[serde(flatten)]
    pub rights: Rights,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn space(servers: &[&str]) -> SpaceSpec {
        SpaceSpec {
            name: "Ops".to_owned(),
            retention_days: DEFAULT_RETENTION_DAYS,
            mcp_servers: servers.iter().map(|&server| server.to_owned()).collect(),
        }
    }

    #[test]
    fn only_listed_servers_are_allowed() {
        let ops = space(&["https://mcp.example.com/mcp/"]);
        assert!(ops.validate().is_ok());
        assert!(ops.check_server("https://mcp.example.com/mcp").is_ok());
        assert!(ops.check_server("https://mcp.example.com/other").is_err());
        assert!(ops.check_server("https://other.example.com/mcp").is_err());
        assert!(space(&["mcp.example.com"]).validate().is_err());
        assert!(space(&["file:///etc/passwd"]).validate().is_err());
    }

    #[test]
    fn rights_fit_together() {
        let rights = |run, read_all, continue_all| Rights {
            run,
            read_all,
            continue_all,
            configure: false,
        };
        assert!(rights(true, false, false).validate().is_ok());
        assert!(rights(false, true, true).validate().is_ok());
        assert!(rights(true, false, true).validate().is_err());
        assert!(Rights::default().validate().is_err());
        assert!(Rights::ALL.has(Right::Configure));
        assert!(!rights(true, false, false).has(Right::ReadAll));
    }
}

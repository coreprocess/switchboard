//! The tools agents work with, and the rules an environment has for them.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{Error, Result};

/// The tools an environment switches: those that work in the agent's sandbox, and those for artifacts.
pub const BUILT_IN_TOOLS: [&str; 18] = [
    "bash",
    "read",
    "write",
    "edit",
    "glob",
    "grep",
    "web_fetch",
    "share_file",
    "artifact_list",
    "artifact_get",
    "artifact_create",
    "artifact_upload",
    "artifact_download",
    "artifact_link",
    "artifact_recipients",
    "artifact_share",
    "artifact_update",
    "artifact_delete",
];

/// Those of them that move files between the sandbox and an artifact.
pub const ARTIFACT_FILE_TOOLS: [&str; 2] = ["artifact_upload", "artifact_download"];

/// Those of them that show an agent what is in a file.
pub const READING_TOOLS: [&str; 3] = ["bash", "read", "grep"];

/// Between the name of an MCP server and that of its tool: `server__tool`.
pub const SERVER_SEPARATOR: &str = "__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    #[default]
    AlwaysAllow,
    /// A person decides about every call in the web app.
    AlwaysAsk,
}

const fn enabled_by_default() -> bool {
    true
}

/// How the tools of one source behave unless a rule of their own says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ToolDefaults {
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default)]
    pub permission: Permission,
}

impl Default for ToolDefaults {
    fn default() -> Self {
        Self {
            enabled: true,
            permission: Permission::AlwaysAllow,
        }
    }
}

/// What differs from the defaults for one tool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ToolRule {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<Permission>,
}

/// The switches of all tools of one source: the built-in ones, or those of an MCP server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct ToolRules {
    #[serde(default)]
    pub defaults: ToolDefaults,
    #[serde(default)]
    pub tools: Vec<ToolRule>,
}

impl ToolRules {
    /// Whether the tool is offered, and with which permission.
    pub fn permission(&self, tool: &str) -> Option<Permission> {
        let rule = self.tools.iter().find(|rule| rule.name == tool);
        let enabled = rule
            .and_then(|rule| rule.enabled)
            .unwrap_or(self.defaults.enabled);
        enabled.then(|| {
            rule.and_then(|rule| rule.permission)
                .unwrap_or(self.defaults.permission)
        })
    }

    /// Refuses two rules for one tool: nobody could tell which one counts.
    pub fn validate(&self) -> Result<()> {
        let mut names = HashSet::new();
        match self.tools.iter().find(|rule| !names.insert(&rule.name)) {
            Some(twice) => Err(Error::invalid(format!(
                "there are two rules for the tool '{}'",
                twice.name
            ))),
            None => Ok(()),
        }
    }
}

/// Whether the built-in tool is for artifacts; there is none without a service that keeps them.
pub fn is_for_artifacts(tool: &str) -> bool {
    tool.starts_with("artifact_")
}

/// Whether the built-in tool needs a sandbox.
pub fn uses_sandbox(tool: &str) -> bool {
    !is_for_artifacts(tool) || ARTIFACT_FILE_TOOLS.contains(&tool)
}

/// Names of tools, MCP servers and the like: what every model provider accepts in a tool name.
pub fn is_tool_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_rule_overrides_the_defaults() {
        let rules: ToolRules = serde_json::from_value(json!({
            "defaults": {"enabled": false},
            "tools": [{"name": "read", "enabled": true}, {"name": "bash", "permission": "always_ask"}],
        }))
        .expect("rules");
        assert_eq!(rules.permission("read"), Some(Permission::AlwaysAllow));
        assert_eq!(rules.permission("bash"), None, "it stays switched off");
        assert_eq!(
            ToolRules::default().permission("bash"),
            Some(Permission::AlwaysAllow)
        );
    }

    #[test]
    fn some_tools_for_artifacts_need_no_sandbox() {
        assert!(BUILT_IN_TOOLS.iter().all(|name| is_tool_name(name)));
        let without = BUILT_IN_TOOLS.iter().filter(|name| !uses_sandbox(name));
        assert_eq!(without.count(), 8);
        assert!(uses_sandbox("bash") && uses_sandbox("artifact_upload"));
        assert!(!uses_sandbox("artifact_share"));
    }

    #[test]
    fn a_tool_has_one_rule() {
        let rules: ToolRules = serde_json::from_value(json!({
            "tools": [{"name": "read"}, {"name": "read", "enabled": false}],
        }))
        .expect("rules");
        assert!(rules.validate().is_err());
    }
}

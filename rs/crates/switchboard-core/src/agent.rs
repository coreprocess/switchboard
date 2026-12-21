//! Agent definitions: model, instructions, tools, MCP servers, skills and the agents an agent may call.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use url::Url;
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp};

/// The tools an agent toolset offers; they act inside the session's sandbox.
pub const TOOLSET_TOOLS: [&str; 10] = [
    "bash",
    "read",
    "write",
    "edit",
    "glob",
    "grep",
    "web_fetch",
    "share_file",
    "mcp_download",
    "mcp_upload",
];

/// Those of them that move files between the sandbox and the agent's MCP servers: an agent without such a server
/// does not get them.
pub const MCP_FILE_TOOLS: [&str; 2] = ["mcp_download", "mcp_upload"];

/// The tools Switchboard offers to agents that may bring in other agents or an advisor.
pub const PLATFORM_TOOLS: [&str; 3] = ["start_subagent", "message_subagent", "consult_advisor"];

const MAX_NAME_CHARS: usize = 128;
const MAX_SYSTEM_CHARS: usize = 400_000;

/// How much a model thinks before it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Effort {
    Low,
    Medium,
    High,
    Xhigh,
    Max,
}

impl<'de> Deserialize<'de> for Effort {
    /// Takes `"high"` as well as `{"type": "high"}`.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "snake_case")]
        enum Name {
            Low,
            Medium,
            High,
            Xhigh,
            Max,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Form {
            Plain(Name),
            Tagged { r#type: Name },
        }
        let (Form::Plain(name) | Form::Tagged { r#type: name }) = Form::deserialize(deserializer)?;
        Ok(match name {
            Name::Low => Self::Low,
            Name::Medium => Self::Medium,
            Name::High => Self::High,
            Name::Xhigh => Self::Xhigh,
            Name::Max => Self::Max,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModelConfig {
    /// The name of a deployed model (see `GET /v1/models`).
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<Effort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PermissionPolicy {
    #[default]
    AlwaysAllow,
    /// A person confirms every call.
    AlwaysAsk,
}

const fn enabled_by_default() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ToolDefaults {
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    #[serde(default)]
    pub permission_policy: PermissionPolicy,
}

impl Default for ToolDefaults {
    fn default() -> Self {
        Self {
            enabled: true,
            permission_policy: PermissionPolicy::AlwaysAllow,
        }
    }
}

/// Settings of one tool that differ from the toolset's defaults.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ToolConfig {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_policy: Option<PermissionPolicy>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Tool {
    /// The built-in tools that work inside the sandbox.
    #[serde(rename = "agent_toolset_20260401")]
    AgentToolset {
        #[serde(default)]
        default_config: ToolDefaults,
        #[serde(default)]
        configs: Vec<ToolConfig>,
    },
    /// The tools of one of the agent's MCP servers.
    McpToolset {
        mcp_server_name: String,
        #[serde(default)]
        default_config: ToolDefaults,
        #[serde(default)]
        configs: Vec<ToolConfig>,
    },
    /// A tool the caller of the session carries out.
    Custom {
        name: String,
        description: String,
        input_schema: Value,
    },
}

/// Whether a toolset offers the tool, and under which policy.
pub fn tool_policy(
    name: &str,
    defaults: &ToolDefaults,
    configs: &[ToolConfig],
) -> Option<PermissionPolicy> {
    let config = configs.iter().find(|config| config.name == name);
    let enabled = config
        .and_then(|config| config.enabled)
        .unwrap_or(defaults.enabled);
    enabled.then(|| {
        config
            .and_then(|config| config.permission_policy)
            .unwrap_or(defaults.permission_policy)
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct McpServer {
    pub name: String,
    pub url: String,
}

/// A skill of the agent; without a version, the newest one when a session starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SkillRef {
    pub skill_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
}

/// Another agent; without a version, the newest one when a session starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct AgentRef {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
}

/// Which other models and agents an agent may bring in.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Multiagent {
    /// The deployed model that gives advice on the session's transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisor: Option<ModelConfig>,
    /// The agent may start subagents with instructions it writes itself.
    #[serde(default)]
    pub inline_subagents: bool,
    /// Agents it may start as subagents.
    #[serde(default)]
    pub subagents: Vec<AgentRef>,
}

/// What a person configures; every change saves a new version.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct AgentSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub model: ModelConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<String>,
    #[serde(default)]
    pub tools: Vec<Tool>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServer>,
    #[serde(default)]
    pub skills: Vec<SkillRef>,
    #[serde(default)]
    pub multiagent: Multiagent,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Agent {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    pub version: i32,
    #[serde(flatten)]
    pub spec: AgentSpec,
    pub created_at: Timestamp,
    /// When this version was saved.
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
}

/// Whether a custom tool may have this name: the built-in tools and those of MCP servers (`server__tool`) keep theirs.
pub fn is_custom_tool_name(name: &str) -> bool {
    is_tool_name(name)
        && !name.contains("__")
        && !TOOLSET_TOOLS.contains(&name)
        && !PLATFORM_TOOLS.contains(&name)
}

/// Names of tools, MCP servers and the like: what every model provider accepts in a tool name.
pub fn is_tool_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

impl AgentSpec {
    /// Checks everything that can be told without looking anything up.
    pub fn validate(&self) -> Result<()> {
        let name_chars = self.name.trim().chars().count();
        if name_chars == 0 || name_chars > MAX_NAME_CHARS {
            return Err(Error::invalid(format!(
                "name: 1 to {MAX_NAME_CHARS} characters"
            )));
        }
        if self.model.id.trim().is_empty() {
            return Err(Error::invalid("model: choose a deployed model"));
        }
        if self
            .system
            .as_ref()
            .is_some_and(|text| text.chars().count() > MAX_SYSTEM_CHARS)
        {
            return Err(Error::invalid(format!(
                "system: at most {MAX_SYSTEM_CHARS} characters"
            )));
        }
        self.validate_servers()?;
        self.validate_tools()
    }

    fn validate_servers(&self) -> Result<()> {
        let mut names = HashSet::new();
        for server in &self.mcp_servers {
            if !is_tool_name(&server.name) || server.name.len() > 40 {
                return Err(Error::invalid(format!(
                    "MCP server '{}': the name takes 1 to 40 letters, digits, '-' and '_'",
                    server.name
                )));
            }
            if !names.insert(&server.name) {
                return Err(Error::invalid(format!(
                    "MCP server '{}' is listed twice",
                    server.name
                )));
            }
            let url = Url::parse(&server.url)
                .map_err(|_| Error::invalid(format!("MCP server '{}': not a URL", server.name)))?;
            if !matches!(url.scheme(), "https" | "http") || url.host_str().is_none() {
                return Err(Error::invalid(format!(
                    "MCP server '{}': not a web address",
                    server.name
                )));
            }
        }
        Ok(())
    }

    fn validate_tools(&self) -> Result<()> {
        let mut toolsets = 0;
        let mut servers = HashSet::new();
        let mut names = HashSet::new();
        for tool in &self.tools {
            match tool {
                Tool::AgentToolset { configs, .. } => {
                    toolsets += 1;
                    if let Some(unknown) = configs
                        .iter()
                        .find(|config| !TOOLSET_TOOLS.contains(&config.name.as_str()))
                    {
                        return Err(Error::invalid(format!(
                            "there is no tool '{}'",
                            unknown.name
                        )));
                    }
                }
                Tool::McpToolset {
                    mcp_server_name, ..
                } => {
                    if !self
                        .mcp_servers
                        .iter()
                        .any(|server| &server.name == mcp_server_name)
                    {
                        return Err(Error::invalid(format!(
                            "the toolset '{mcp_server_name}' names no MCP server of the agent"
                        )));
                    }
                    if !servers.insert(mcp_server_name) {
                        return Err(Error::invalid(format!(
                            "the toolset of '{mcp_server_name}' is listed twice"
                        )));
                    }
                }
                Tool::Custom {
                    name, input_schema, ..
                } => {
                    if !is_custom_tool_name(name) {
                        return Err(Error::invalid(format!(
                            "'{name}' cannot be the name of a tool"
                        )));
                    }
                    if !names.insert(name) {
                        return Err(Error::invalid(format!("the tool '{name}' is listed twice")));
                    }
                    if input_schema.get("type").and_then(Value::as_str) != Some("object") {
                        return Err(Error::invalid(format!(
                            "tool '{name}': the input schema must be of type 'object'"
                        )));
                    }
                }
            }
        }
        if toolsets > 1 {
            return Err(Error::invalid("the agent toolset is listed twice"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn spec(value: Value) -> AgentSpec {
        serde_json::from_value(value).expect("a readable agent")
    }

    #[test]
    fn effort_has_two_forms() {
        let plain = spec(json!({"name": "a", "model": {"id": "m", "effort": "high"}}));
        let tagged = spec(json!({"name": "a", "model": {"id": "m", "effort": {"type": "high"}}}));
        assert_eq!(plain, tagged);
        assert_eq!(
            serde_json::to_value(&plain.model).expect("json")["effort"],
            "high"
        );
    }

    #[test]
    fn a_tool_config_overrides_the_defaults() {
        let defaults = ToolDefaults {
            enabled: false,
            ..ToolDefaults::default()
        };
        let configs = [ToolConfig {
            name: "read".into(),
            enabled: Some(true),
            permission_policy: None,
        }];
        assert_eq!(
            tool_policy("read", &defaults, &configs),
            Some(PermissionPolicy::AlwaysAllow)
        );
        assert_eq!(tool_policy("bash", &defaults, &configs), None);
    }

    #[test]
    fn toolsets_need_their_server() {
        let agent = spec(json!({
            "name": "a", "model": {"id": "m"},
            "tools": [{"type": "mcp_toolset", "mcp_server_name": "logs"}],
        }));
        assert!(agent.validate().is_err());
        let agent = spec(json!({
            "name": "a", "model": {"id": "m"},
            "mcp_servers": [{"name": "logs", "type": "url", "url": "https://logs.example.com/mcp"}],
            "tools": [{"type": "mcp_toolset", "mcp_server_name": "logs"}, {"type": "agent_toolset_20260401"}],
        }));
        agent.validate().expect("a valid agent");
    }

    #[test]
    fn custom_tools_do_not_take_reserved_names() {
        for name in ["bash", "start_subagent", "logs__query", "with space", ""] {
            let agent = spec(json!({
                "name": "a", "model": {"id": "m"},
                "tools": [{"type": "custom", "name": name, "description": "", "input_schema": {"type": "object"}}],
            }));
            assert!(agent.validate().is_err(), "{name}");
        }
    }
}

//! Sessions: one run of an agent, with its own sandbox, conversation and budget.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    Error, Result, Timestamp,
    agent::{McpServer, ModelConfig, Tool},
    environment::EnvironmentConfig,
    event::StopReason,
    money::Usd,
};

/// The metadata of a session that name the person who started it.
pub const CREATED_BY: &str = "created_by";
pub const CREATED_BY_ID: &str = "created_by_id";

/// The most a session may cost at list prices.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Budget {
    pub max_list_cost_usd: Usd,
}

impl Budget {
    pub fn validate(&self) -> Result<()> {
        if self.max_list_cost_usd.micros() > 0 {
            Ok(())
        } else {
            Err(Error::invalid("budget: more than 0 dollars"))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MemoryAccess {
    #[default]
    ReadWrite,
    ReadOnly,
}

/// Something a session finds in its sandbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Resource {
    MemoryStore {
        memory_store_id: String,
        #[serde(default)]
        access: MemoryAccess,
        /// What the agent is told about the store in this session.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        instructions: Option<String>,
    },
    File {
        file_id: String,
        /// Relative to `/mnt/session/uploads`; the file's own name when absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mount_path: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Running,
    Idle,
    /// The session ended for good.
    Terminated,
}

impl SessionStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Idle => "idle",
            Self::Terminated => "terminated",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "running" => Some(Self::Running),
            "idle" => Some(Self::Idle),
            "terminated" => Some(Self::Terminated),
            _ => None,
        }
    }
}

/// A skill as a session uses it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SessionSkill {
    pub skill_id: String,
    pub version: i32,
    pub name: String,
    pub description: String,
}

/// An agent as a session runs it: every reference resolved to a version. It does not change while the session
/// lives, whatever happens to the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct SessionAgent {
    /// Absent for subagents a session's agent wrote itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<i32>,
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
    pub skills: Vec<SessionSkill>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub advisor: Option<ModelConfig>,
    #[serde(default)]
    pub inline_subagents: bool,
    /// The agents it may start; they start no agents themselves.
    #[serde(default)]
    #[schema(no_recursion)]
    pub subagents: Vec<SessionAgent>,
}

impl SessionAgent {
    /// What people see who may not configure the workspace: which agent it is, not how it is instructed.
    #[must_use]
    pub fn summary(self) -> Self {
        Self {
            id: self.id,
            version: self.version,
            name: self.name,
            description: self.description,
            model: self.model,
            system: None,
            tools: Vec::new(),
            mcp_servers: Vec::new(),
            skills: Vec::new(),
            advisor: None,
            inline_subagents: false,
            subagents: Vec::new(),
        }
    }
}

/// Tokens and what they cost at list prices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
pub struct Usage {
    /// Input tokens that were neither read from nor written to a cache.
    pub input_tokens: i64,
    pub cache_read_input_tokens: i64,
    pub cache_creation_input_tokens: i64,
    pub output_tokens: i64,
    /// Zero for models without a known price.
    pub list_cost_usd: Usd,
}

impl Usage {
    /// Everything the model read and wrote in one request: the size of the conversation after it.
    pub const fn context_tokens(&self) -> i64 {
        self.input_tokens
            + self.cache_read_input_tokens
            + self.cache_creation_input_tokens
            + self.output_tokens
    }
}

impl std::ops::AddAssign for Usage {
    fn add_assign(&mut self, other: Self) {
        self.input_tokens += other.input_tokens;
        self.cache_read_input_tokens += other.cache_read_input_tokens;
        self.cache_creation_input_tokens += other.cache_creation_input_tokens;
        self.output_tokens += other.output_tokens;
        self.list_cost_usd = self.list_cost_usd + other.list_cost_usd;
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Session {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    pub title: Option<String>,
    pub status: SessionStatus,
    /// Why the session is idle; absent before its first turn ended and while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    pub agent: SessionAgent,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_id: Option<String>,
    pub environment_id: String,
    pub environment: EnvironmentConfig,
    pub vault_ids: Vec<String>,
    pub resources: Vec<Resource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    pub usage: Usage,
    pub metadata: BTreeMap<String, String>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
}

impl Session {
    /// The person who started it through the API or the MCP server (`metadata.created_by_id`).
    pub fn created_by_id(&self) -> Option<&str> {
        self.metadata.get(CREATED_BY_ID).map(String::as_str)
    }

    /// What people see who may not configure the workspace: the conversation and its cost, not the configuration.
    #[must_use]
    pub fn summary(self) -> Self {
        Self {
            agent: self.agent.summary(),
            vault_ids: Vec::new(),
            resources: Vec::new(),
            ..self
        }
    }
}

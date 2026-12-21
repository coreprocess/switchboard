//! Deployments: everything needed to start a session of an agent, under one name.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::{
    Error, Result, Timestamp,
    agent::AgentRef,
    content::ContentBlock,
    session::{Budget, Resource},
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct DeploymentSpec {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Without a version, every session takes the agent's newest one.
    pub agent: AgentRef,
    pub environment_id: String,
    #[serde(default)]
    pub vault_ids: Vec<String>,
    #[serde(default)]
    pub resources: Vec<Resource>,
    /// What every session is told first; may be empty.
    #[serde(default)]
    pub initial_message: Vec<ContentBlock>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<Budget>,
    /// Whether people's local agents may talk to its sessions over Switchboard's MCP server. What an agent answers
    /// there reaches the local agent's model, so the answer is no unless an admin says otherwise.
    #[serde(default)]
    pub for_local_agents: bool,
    #[serde(default)]
    pub metadata: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Deployment {
    pub id: String,
    /// The workspace it belongs to.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: DeploymentSpec,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub archived_at: Option<Timestamp>,
}

impl Deployment {
    /// What people see who may not configure the workspace: enough to choose it and to start a session.
    #[must_use]
    pub fn summary(self) -> Self {
        Self {
            spec: DeploymentSpec {
                vault_ids: Vec::new(),
                resources: Vec::new(),
                metadata: BTreeMap::new(),
                ..self.spec
            },
            ..self
        }
    }
}

impl DeploymentSpec {
    pub fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty() {
            return Err(Error::invalid("name: it is empty"));
        }
        if let Some(budget) = &self.budget {
            budget.validate()?;
        }
        Ok(())
    }
}

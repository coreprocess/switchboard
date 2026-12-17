//! Deployments as admins choose them and as sessions start from them. Switchboard adds its system appendix and its
//! tools to every session; the agents' definitions stay free of them.

use switchboard_core::{
    agent::{Agent, Tool},
    deployment::Deployment,
};

use crate::{
    error::{Error, Result},
    store::sessions::SessionKind,
    switchboard::Switchboard,
    tools::definitions::ToolName,
};

const APPENDIX: &str = include_str!("../../../../prompt/switchboard-appendix.md");

/// What every session from Teams reads after its agent's instructions.
pub fn system_appendix() -> String {
    format!("# Switchboard\n\n{}", APPENDIX.trim())
}

/// A deployment with the agent it starts now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeploymentInfo {
    pub id: String,
    pub name: String,
    pub agent_name: String,
    pub agent_version: i32,
}

impl DeploymentInfo {
    /// As people choose it and as `status` shows it.
    pub fn description(&self) -> String {
        format!(
            "{} · {} · {} v{}",
            self.name, self.id, self.agent_name, self.agent_version
        )
    }
}

/// Names of the agent's own tools that would clash with Switchboard's.
fn clashing_tools(agent: &Agent) -> Vec<&str> {
    agent
        .spec
        .tools
        .iter()
        .filter_map(|tool| match tool {
            Tool::Custom { name, .. } => Some(name.as_str()),
            Tool::AgentToolset { .. } | Tool::McpToolset { .. } => None,
        })
        .filter(|name| ToolName::parse(name).is_some())
        .collect()
}

impl Switchboard {
    async fn deployed_agent(&self, deployment: &Deployment) -> Result<Option<Agent>> {
        let agent = &deployment.spec.agent;
        Ok(self.sessions.agent(&agent.id, agent.version).await?)
    }

    /// Deployments an admin can choose, sorted by name; those whose agent is gone are left out.
    pub async fn selectable_deployments(&self) -> Result<Vec<DeploymentInfo>> {
        let mut options = Vec::new();
        for deployment in self.sessions.deployments().await? {
            if let Some(agent) = self.deployed_agent(&deployment).await? {
                options.push(describe(&deployment, &agent));
            }
        }
        options.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(options)
    }

    /// `None` when the deployment or its agent does not exist (any more).
    pub async fn deployment_info(&self, id: &str) -> Result<Option<DeploymentInfo>> {
        let Some(deployment) = self.sessions.deployment(id).await? else {
            return Ok(None);
        };
        let agent = self.deployed_agent(&deployment).await?;
        Ok(agent.map(|agent| describe(&deployment, &agent)))
    }

    /// Problems that keep a deployment from serving in this role; empty when it can serve.
    pub async fn deployment_problems(&self, id: &str, kind: SessionKind) -> Result<Vec<String>> {
        let Some(deployment) = self.sessions.deployment(id).await? else {
            return Ok(vec![format!("deployment {id} was not found")]);
        };
        let name = format!("deployment \"{}\"", deployment.spec.name);
        let mut problems = Vec::new();
        if deployment.archived_at.is_some() {
            problems.push(format!("{name} is archived"));
        }
        if kind == SessionKind::Job && deployment.spec.initial_message.is_empty() {
            problems.push(format!(
                "{name} has no initial message; a job deployment needs one that tells the agent what to do"
            ));
        }
        let Some(agent) = self.deployed_agent(&deployment).await? else {
            problems.push(format!("the agent of {name} was not found"));
            return Ok(problems);
        };
        if agent.archived_at.is_some() {
            problems.push(format!("the agent of {name} is archived"));
        }
        let clashes = clashing_tools(&agent);
        if !clashes.is_empty() {
            problems.push(format!(
                "the agent of {name} has tools named like Switchboard's: {}",
                clashes.join(", ")
            ));
        }
        Ok(problems)
    }

    /// Deployments change while channels use them, so every start of a session checks again.
    pub async fn require_deployment(&self, id: &str, kind: SessionKind) -> Result<()> {
        let problems = self.deployment_problems(id, kind).await?;
        if problems.is_empty() {
            return Ok(());
        }
        Err(Error::refused(problems.join("; ")))
    }
}

fn describe(deployment: &Deployment, agent: &Agent) -> DeploymentInfo {
    DeploymentInfo {
        id: deployment.id.clone(),
        name: deployment.spec.name.clone(),
        agent_name: agent.spec.name.clone(),
        agent_version: agent.version,
    }
}

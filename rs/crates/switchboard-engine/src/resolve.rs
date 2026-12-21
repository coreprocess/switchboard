//! From a deployment to a session: every reference becomes the version it has at this moment. Everything a session
//! gets comes from the deployment's workspace; what belongs to another one does not exist for it.

use switchboard_core::{
    Error, Result,
    agent::{Agent, AgentRef, ModelConfig, SkillRef, Tool, is_custom_tool_name},
    model::{ModelError, ModelInfo},
    service::NewSession,
    session::{SessionAgent, SessionSkill},
    space::Space,
};
use switchboard_db::sessions::SessionRecord;

use crate::Engine;

impl Engine {
    pub(crate) async fn resolve(&self, new: NewSession) -> Result<SessionRecord> {
        let deployment = self
            .db
            .deployment(&new.deployment_id)
            .await?
            .ok_or_else(|| Error::not_found("the deployment"))?;
        if deployment.archived_at.is_some() {
            return Err(Error::conflict("the deployment is archived"));
        }
        let space = self
            .db
            .space(&deployment.space_id)
            .await?
            .ok_or_else(|| Error::not_found("the workspace"))?;
        let spec = deployment.spec;
        let environment = self
            .db
            .environment(&spec.environment_id)
            .await?
            .filter(|environment| environment.space_id == space.id)
            .ok_or_else(|| Error::not_found("the environment"))?;

        let mut agent = self.resolve_agent(&space, &spec.agent).await?;
        if let Some(appendix) = new.system_appendix {
            let system = agent.system.take().unwrap_or_default();
            agent.system = Some(format!("{system}\n\n{appendix}").trim().to_owned());
        }
        add_tools(&mut agent, new.extra_tools)?;
        self.check_models(&agent, spec.budget.is_some()).await?;

        self.db
            .check_resources(&space.id, &new.extra_resources)
            .await?;
        let mut resources = spec.resources;
        resources.extend(new.extra_resources);
        let mut first_message = spec.initial_message;
        first_message.extend(new.first_message);
        Ok(SessionRecord {
            id: new.id,
            space_id: space.id,
            title: new.title,
            agent,
            deployment_id: Some(deployment.id),
            environment_id: environment.id,
            environment: environment.spec.config,
            vault_ids: spec.vault_ids,
            resources,
            budget: spec.budget,
            metadata: new.metadata,
            first_message,
            uploads: new.uploads,
            sender: new.sender,
        })
    }

    async fn resolve_agent(&self, space: &Space, reference: &AgentRef) -> Result<SessionAgent> {
        let agent = self.find_agent(space, reference).await?;
        let mut subagents = Vec::with_capacity(agent.spec.multiagent.subagents.len());
        for subagent in &agent.spec.multiagent.subagents {
            let subagent = self.find_agent(space, subagent).await?;
            subagents.push(self.session_agent(space, subagent, Vec::new()).await?);
        }
        self.session_agent(space, agent, subagents).await
    }

    async fn find_agent(&self, space: &Space, reference: &AgentRef) -> Result<Agent> {
        let agent = self
            .db
            .agent(&reference.id, reference.version)
            .await?
            .filter(|agent| agent.space_id == space.id)
            .ok_or_else(|| Error::not_found(format!("the agent {}", reference.id)))?;
        if agent.archived_at.is_some() {
            return Err(Error::conflict(format!(
                "the agent '{}' is archived",
                agent.spec.name
            )));
        }
        Ok(agent)
    }

    async fn session_agent(
        &self,
        space: &Space,
        agent: Agent,
        subagents: Vec<SessionAgent>,
    ) -> Result<SessionAgent> {
        // the workspace may have stopped allowing a server since the agent was saved
        for server in &agent.spec.mcp_servers {
            space.spec.check_server(&server.url)?;
        }
        let mut skills = Vec::with_capacity(agent.spec.skills.len());
        for skill in &agent.spec.skills {
            skills.push(self.resolve_skill(space, skill).await?);
        }
        Ok(SessionAgent {
            id: Some(agent.id),
            version: Some(agent.version),
            name: agent.spec.name,
            description: agent.spec.description,
            model: agent.spec.model,
            system: agent.spec.system,
            tools: agent.spec.tools,
            mcp_servers: agent.spec.mcp_servers,
            skills,
            advisor: agent.spec.multiagent.advisor,
            inline_subagents: agent.spec.multiagent.inline_subagents,
            subagents,
        })
    }

    async fn resolve_skill(&self, space: &Space, reference: &SkillRef) -> Result<SessionSkill> {
        let missing = || Error::not_found(format!("the skill {}", reference.skill_id));
        let skill = self.db.skill(&reference.skill_id).await?;
        let skill = skill
            .filter(|skill| skill.space_id == space.id)
            .ok_or_else(missing)?;
        let version = reference.version.unwrap_or(skill.latest_version);
        let (name, description) = self
            .db
            .skill_header(&reference.skill_id, version)
            .await?
            .ok_or_else(missing)?;
        Ok(SessionSkill {
            skill_id: reference.skill_id.clone(),
            version,
            name,
            description,
        })
    }

    /// Every model the session may call is deployed, and has a price when the session has a budget.
    async fn check_models(&self, agent: &SessionAgent, has_budget: bool) -> Result<()> {
        let advisors = agent.advisor.iter();
        let subagents = agent.subagents.iter().map(|subagent| &subagent.model);
        for model in std::iter::once(&agent.model)
            .chain(advisors)
            .chain(subagents)
        {
            let info = self.deployed_model(model).await?;
            if has_budget && info.price.is_none() {
                return Err(Error::invalid(format!(
                    "the model '{}' has no known price, so a budget cannot be kept: add its price to MODEL_CATALOG, \
                     or remove the budget",
                    model.id
                )));
            }
        }
        Ok(())
    }

    pub(crate) async fn deployed_model(&self, model: &ModelConfig) -> Result<ModelInfo> {
        match self.models.find(&model.id).await {
            Ok(Some(info)) => Ok(info),
            Ok(None) => Err(Error::invalid(format!(
                "the model '{}' is not deployed",
                model.id
            ))),
            Err(error @ ModelError::Unauthorized(_)) => Err(Error::internal(error)),
            Err(error) => Err(Error::internal(format!(
                "the deployed models could not be listed: {error}"
            ))),
        }
    }
}

/// Adds the tools an integration answers itself to the agent's own.
fn add_tools(agent: &mut SessionAgent, extra: Vec<Tool>) -> Result<()> {
    for tool in extra {
        let Tool::Custom { name, .. } = &tool else {
            return Err(Error::invalid(
                "only custom tools can be added to a session",
            ));
        };
        let taken = agent
            .tools
            .iter()
            .any(|other| matches!(other, Tool::Custom { name: other, .. } if other == name));
        if taken || !is_custom_tool_name(name) {
            return Err(Error::conflict(format!(
                "the tool '{name}' cannot be added: the agent '{}' has one of this name, or the name is reserved",
                agent.name
            )));
        }
        agent.tools.push(tool);
    }
    Ok(())
}

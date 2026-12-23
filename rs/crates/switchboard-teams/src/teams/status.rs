//! What `@Switchboard status` answers: who works in the channel, whether they can, and what is wrong with it.

use switchboard_core::agent::{Agent, AgentStatus};

use crate::{
    error::Result, platform::ChannelRef, store::channels::ChannelEntry, switchboard::Switchboard,
};

/// How a channel gets its agent.
pub const NOBODY_ASSIGNED: &str = "No agent is assigned to this channel.";

impl Switchboard {
    /// What people read who want something from a channel without an agent.
    pub fn nobody_assigned(&self) -> String {
        format!(
            "{NOBODY_ASSIGNED} A Switchboard admin assigns one in the [web app]({}).",
            self.config.public_url
        )
    }

    pub async fn status(&self, address: &ChannelRef, name: Option<&str>) -> Result<String> {
        let channel = self.channel_of(address, name).await?;
        // checked on the spot, so that a restored access shows at once
        self.check_access(&channel).await?;
        let channel = self.store.channel(&channel.id).await?.unwrap_or(channel);
        let agent = match &channel.agent_id {
            Some(agent_id) => self.agents.agent(agent_id).await?,
            None => None,
        };
        let mut paragraphs = vec![match &agent {
            Some(agent) => self.assigned(&channel, agent),
            None => self.nobody_assigned(),
        }];
        if let Some(problem) = &channel.problem {
            paragraphs.push(format!("⚠️ {problem}"));
        }
        Ok(paragraphs.join("\n\n"))
    }

    fn assigned(&self, channel: &ChannelEntry, agent: &Agent) -> String {
        let doing = match (agent.status, &agent.blocked) {
            (AgentStatus::Working, _) => "It is working.".to_owned(),
            (AgentStatus::Blocked, Some(block)) => {
                format!("⚠️ It cannot go on: {}", block.reason)
            }
            _ => "It is ready.".to_owned(),
        };
        let url = self.public_url(&["agents", &agent.id]);
        format!(
            "**{}** is assigned to {}. {doing}\n\n\
             Write in this channel: a new post or a reply reaches the agent, a mention of Switchboard is not needed. \
             [Open the agent in the web app]({url})",
            agent.name, channel.name
        )
    }
}

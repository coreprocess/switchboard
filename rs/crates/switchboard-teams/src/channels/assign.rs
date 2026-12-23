//! Giving a channel to an agent.

use switchboard_core::{Error as CoreError, space::Person};

use crate::{
    error::Result,
    header::Header,
    moment::iso,
    store::channels::{Assignment, ChannelEntry},
    switchboard::Switchboard,
};

/// How often an assignment is tried again because something changed meanwhile.
const ATTEMPTS: usize = 5;

impl Switchboard {
    /// See `ChannelService::assign`.
    pub async fn assign_channel(
        &self,
        channel_id: &str,
        agent_id: Option<&str>,
        by: &Person,
    ) -> Result<()> {
        for _ in 0..ATTEMPTS {
            let channel = self.store.channel(channel_id).await?;
            let channel = channel.ok_or_else(|| CoreError::not_found("the channel"))?;
            if channel.agent_id.as_deref() == agent_id {
                return Ok(());
            }
            let assigned = self
                .store
                .assign(channel_id, channel.agent_id.as_deref(), agent_id, by)
                .await?;
            if let Some(assignment) = assigned {
                tracing::info!(channel_id, agent_id, "channel assigned");
                // the channel is assigned, whatever happens to what follows from it
                self.tell_of_assignment(&channel, &assignment, agent_id, by);
                return Ok(());
            }
            if let Some(agent_id) = agent_id
                && self.agents.agent(agent_id).await?.is_none()
            {
                return Err(CoreError::not_found("the agent").into());
            }
        }
        Err(CoreError::conflict("the channel changed at the same moment; try again").into())
    }

    fn tell_of_assignment(
        &self,
        channel: &ChannelEntry,
        assignment: &Assignment,
        agent_id: Option<&str>,
        by: &Person,
    ) {
        let header = |event| {
            Header::new()
                .with("channel", &channel.place())
                .with("channel_id", &channel.id)
                .with("event", event)
                .with("by", &by.name)
                .with("at", &iso(self.now()))
        };
        if let Some(before) = &assignment.before {
            let whose = match agent_id {
                Some(agent_id) => format!("Agent {agent_id} has it now."),
                None => "Nobody has it now.".to_owned(),
            };
            let registrations = if assignment.is_same_crew {
                "It stays with your crew, and so do your registrations for its threads.".to_owned()
            } else {
                format!(
                    "The registrations of your crew for threads in it have ended ({}).",
                    assignment.ended
                )
            };
            let text =
                format!("This channel is not assigned to you any more. {whose} {registrations}");
            self.tell(before, channel, header("channel-withdrawn"), text);
        }
        if let Some(agent_id) = agent_id {
            let text = format!(
                "This channel is assigned to you now. You are told of what people write there, except in threads \
                 another agent of your crew is registered for. Threads in which people wait for an answer: {}{}.",
                assignment.waiting,
                if assignment.waiting == 0 {
                    ""
                } else {
                    "; teams_list_threads shows them"
                }
            );
            self.tell(agent_id, channel, header("channel-assigned"), text);
        }
    }
}

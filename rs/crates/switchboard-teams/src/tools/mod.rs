//! Switchboard's tools for agents whose crew has a channel. Everybody in the crew may read all threads of its channels;
//! to write in one, an agent has to be registered for it. Results say plainly what happened.

pub mod definitions;
mod inputs;
mod managing;
mod reach;
mod reading;
mod writing;

use switchboard_core::{
    Error as CoreError,
    agent::Agent,
    service::{IntegrationCall, SandboxFiles, ToolOutput},
    text::quoted,
};

use crate::{
    error::{Error, Result},
    platform::PlatformError,
    store::{channels::ChannelEntry, threads::ThreadKey},
    switchboard::Switchboard,
};
use definitions::ToolName;

const READ_ACCESS_DENIED: &str = "Switchboard is currently not allowed to read this channel's messages. It has told \
    the channel and its admins, so there is no need to report it. Posting still works.";

/// The agent that calls a tool, with the channels of its crew.
struct Caller<'a> {
    agent: &'a Agent,
    channels: Vec<ChannelEntry>,
    sandbox: &'a dyn SandboxFiles,
}

impl Caller<'_> {
    fn channel(&self, id: &str) -> Result<&ChannelEntry> {
        let found = self.channels.iter().find(|channel| channel.id == id.trim());
        found.ok_or_else(|| {
            Error::refused(format!(
                "your crew has no such channel; it has: {}",
                self.channel_list()
            ))
        })
    }

    /// The named channel, or the only one there is.
    fn channel_or_only(&self, id: Option<&str>) -> Result<&ChannelEntry> {
        match (id, self.channels.as_slice()) {
            (Some(id), _) => self.channel(id),
            (None, [only]) => Ok(only),
            (None, _) => Err(Error::refused(format!(
                "channel_id: your crew has several channels, name one: {}",
                self.channel_list()
            ))),
        }
    }

    fn thread(&self, id: &str) -> Result<(ThreadKey, &ChannelEntry)> {
        let thread = ThreadKey::parse(id).ok_or_else(|| {
            Error::refused("thread_id: use an ID as messages and teams_list_threads give it")
        })?;
        let channel = self.channel(&thread.channel_id)?;
        Ok((thread, channel))
    }

    fn channel_list(&self) -> String {
        let names = self.channels.iter();
        names
            .map(|channel| format!("{} ({})", channel.id, quoted(&channel.place())))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

impl Switchboard {
    /// Carries out a call. What the agent can solve or work around is an answer; an error is one of Switchboard's own.
    pub async fn call_tool(
        &self,
        call: IntegrationCall<'_>,
    ) -> switchboard_core::Result<ToolOutput> {
        let done = self.run_tool(&call).await;
        let (agent_id, tool) = (&call.agent.id, call.tool);
        tracing::info!(
            agent_id,
            tool,
            is_error = done.is_err(),
            "tool call carried out"
        );
        match done {
            Ok(output) => Ok(output),
            Err(error @ (Error::Database(_) | Error::Core(CoreError::Internal(_)))) => {
                Err(error.into())
            }
            Err(Error::Platform(PlatformError::ReadDenied)) => {
                Ok(ToolOutput::error(READ_ACCESS_DENIED))
            }
            Err(error) => Ok(ToolOutput::error(format!("{tool}: {}", error.reason()))),
        }
    }

    async fn run_tool(&self, call: &IntegrationCall<'_>) -> Result<ToolOutput> {
        let tool = ToolName::try_from(call.tool.to_owned()).map_err(Error::Refused)?;
        let caller = Caller {
            agent: call.agent,
            channels: self.store.crew_channels(&call.agent.crew_id).await?,
            sandbox: call.sandbox,
        };
        if caller.channels.is_empty() {
            return Err(Error::refused("your crew has no channel any more"));
        }
        let input = call.input;
        match tool {
            ToolName::Reply => self.reply(&caller, inputs::read(input)?).await,
            ToolName::OpenThread => self.open(&caller, inputs::read(input)?).await,
            ToolName::Register => self.register(&caller, inputs::read(input)?).await,
            ToolName::Release => self.release(&caller, inputs::read(input)?).await,
            ToolName::ListThreads => self.list_threads(&caller, inputs::read(input)?).await,
            ToolName::ReadThread => self.read_thread(&caller, inputs::read(input)?).await,
            ToolName::DescribeThread => self.describe(&caller, inputs::read(input)?).await,
            ToolName::React => self.react(&caller, inputs::read(input)?).await,
            ToolName::PostCard => self.show_new_card(&caller, inputs::read(input)?).await,
            ToolName::UpdateCard => self.change_card(&caller, inputs::read(input)?).await,
            ToolName::NotifyAdmins => self.notify_admins(&caller, inputs::read(input)?).await,
        }
    }
}

//! Registering for threads, describing them, and telling the admins.

use switchboard_core::{service::ToolOutput, text::quoted};

use super::{
    Caller,
    inputs::{DescribeThread, NotifyAdmins, OneThread, ReadThread, description},
    writing::{NOW_REGISTERED, not_registered, outcome},
};
use crate::{
    error::{Error, Result},
    platform::Outbound,
    store::{
        channels::ChannelEntry,
        posts::PostKind,
        threads::{ThreadKey, index::Description},
    },
    switchboard::Switchboard,
    threads::topic_of,
};

const MAX_NOTICE_CHARS: usize = 2_000;

impl Switchboard {
    pub(super) async fn register(
        &self,
        caller: &Caller<'_>,
        input: OneThread,
    ) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        let turn = self.take_for_writing(caller, channel, &thread).await?;
        let done = if turn.is_new {
            "You are registered for this thread now."
        } else {
            "You were registered for this thread already."
        };
        let latest = ReadThread {
            thread_id: input.thread_id,
            before: None,
            with_images: false,
        };
        // being registered counts, also when the messages cannot be read right now
        Ok(match self.page_of(channel, &thread, latest).await {
            Ok((page, _)) => ToolOutput::text(format!("{done} Its latest messages:\n{page}")),
            Err(error) => ToolOutput::text(format!(
                "{done} Its messages could not be read: {}.",
                error.reason()
            )),
        })
    }

    pub(super) async fn release(
        &self,
        caller: &Caller<'_>,
        input: OneThread,
    ) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        if !self.store.release(&thread, &caller.agent.id).await? {
            return Err(Error::refused("you are not registered for this thread"));
        }
        let next = match channel.agent_id.as_deref() {
            Some(agent_id) if agent_id == caller.agent.id => {
                "The channel is assigned to you, so you are still told what people write there until another agent \
                 registers."
                    .to_owned()
            }
            Some(agent_id) => {
                format!("What people write there goes to {agent_id} until another agent registers.")
            }
            None => "Nobody is told what people write there until an agent registers.".to_owned(),
        };
        Ok(ToolOutput::text(format!(
            "You are not registered for {thread} any more. {next}"
        )))
    }

    pub(super) async fn describe(
        &self,
        caller: &Caller<'_>,
        input: DescribeThread,
    ) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        let about = description(input.title.as_deref(), input.summary, input.tags.as_deref())?;
        self.check_thread(channel, &thread).await?;
        let questions = self.store.thread(&thread).await?.map(|row| row.questions);
        let settles = questions.filter(|_| input.no_answer_needed);
        let is_described = self
            .store
            .describe(&thread, &caller.agent.id, &about, settles)
            .await?;
        if !is_described {
            let row = self.store.thread(&thread).await?;
            let holder = row.and_then(|row| Some((row.agent_id?, row.agent_name?)));
            let Some((agent_id, name)) = holder else {
                return Err(Error::refused(
                    "the thread changed at the same moment; try again",
                ));
            };
            return Err(Error::refused(format!(
                "{} ({agent_id}) is registered for this thread and describes it",
                quoted(&name)
            )));
        }
        Ok(ToolOutput::text(format!("Noted for {thread}.")))
    }

    pub(super) async fn notify_admins(
        &self,
        caller: &Caller<'_>,
        input: NotifyAdmins,
    ) -> Result<ToolOutput> {
        let (channel, thread) = notice_place(caller, &input)?;
        let text = input.text.trim();
        if !(1..=MAX_NOTICE_CHARS).contains(&text.chars().count()) {
            return Err(Error::refused(format!(
                "text: 1 to {MAX_NOTICE_CHARS} characters"
            )));
        }
        let mentions = self.admin_mentions(channel).await?;
        if mentions.is_empty() {
            return Err(Error::refused("no admins are configured for this tenant"));
        }
        let content = Outbound::Text {
            text: format!("🔔 **{} needs an admin**\n\n{text}", caller.agent.name),
            mentions,
            pictures: Vec::new(),
        };
        match thread {
            Some(thread) => {
                self.notify_in_thread(caller, channel, &thread, &content)
                    .await
            }
            None => {
                self.notify_in_new_thread(caller, channel, &content, text)
                    .await
            }
        }
    }

    /// The notice is a message in the thread like any other of the agent: only the registered agent writes there.
    async fn notify_in_thread(
        &self,
        caller: &Caller<'_>,
        channel: &ChannelEntry,
        thread: &ThreadKey,
        content: &Outbound,
    ) -> Result<ToolOutput> {
        let turn = self.take_for_writing(caller, channel, thread).await?;
        let agent_id = Some(caller.agent.id.as_str());
        let posted = self
            .post(channel, thread, content, PostKind::AdminNotice, agent_id)
            .await;
        let message_id = self.written(caller, thread, &turn, posted).await?;
        self.settle(thread, &turn, false).await;
        Ok(ToolOutput::text(format!(
            "The admins are told in thread {thread} as message {message_id}.{}",
            if turn.is_new { NOW_REGISTERED } else { "" },
        )))
    }

    async fn notify_in_new_thread(
        &self,
        caller: &Caller<'_>,
        channel: &ChannelEntry,
        content: &Outbound,
        text: &str,
    ) -> Result<ToolOutput> {
        let agent_id = Some(caller.agent.id.as_str());
        let thread = self
            .open_thread(channel, content, PostKind::AdminNotice, agent_id)
            .await?;
        let topic = topic_of(None, text, &[]);
        let registered = self
            .take_opened(caller, &thread, &topic, &Description::default())
            .await;
        let done = format!("The admins are told in thread {thread}.");
        Ok(match registered {
            Ok(()) => ToolOutput::text(format!("{done} You are registered for it.")),
            Err(error) => outcome(done, Some(not_registered(&error))),
        })
    }
}

/// Where a notice to the admins goes: into the named thread, or into a new one in the channel.
fn notice_place<'a>(
    caller: &'a Caller<'_>,
    input: &NotifyAdmins,
) -> Result<(&'a ChannelEntry, Option<ThreadKey>)> {
    let channel_id = input.channel_id.as_deref();
    let Some(thread_id) = input.thread_id.as_deref() else {
        return Ok((caller.channel_or_only(channel_id)?, None));
    };
    let (thread, channel) = caller.thread(thread_id)?;
    if let Some(channel_id) = channel_id
        && caller.channel(channel_id)?.id != channel.id
    {
        return Err(Error::refused(
            "thread_id: this thread is not in the channel that channel_id names; leave channel_id out",
        ));
    }
    Ok((channel, Some(thread)))
}

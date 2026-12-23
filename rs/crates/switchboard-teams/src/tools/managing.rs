//! Registering for threads, describing them, and telling the admins.

use switchboard_core::{service::ToolOutput, text::quoted};

use super::{
    Caller,
    inputs::{DescribeThread, NotifyAdmins, OneThread, ReadThread, description},
    writing::{not_registered, outcome},
};
use crate::{
    error::{Error, Result},
    moment::utc_day,
    platform::Outbound,
    store::{
        posts::PostKind,
        seen::Once,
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
        let channel = caller.channel_or_only(input.channel_id.as_deref())?;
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
        let now = self.now();
        let key = format!("{}|{}", channel.id, utc_day(now));
        if !self.store.first_time(Once::AdminNotice, &key, now).await? {
            let midnight = now.replace_time(time::Time::MIDNIGHT);
            let told_in = self.store.admin_notice(&channel.id, midnight).await?;
            return Err(Error::refused(told_already(&channel.id, told_in)));
        }
        let content = Outbound::Text {
            text: format!("🔔 **{} needs an admin**\n\n{text}", caller.agent.name),
            mentions,
            pictures: Vec::new(),
        };
        let agent_id = Some(caller.agent.id.as_str());
        let opened = self
            .open_thread(channel, &content, PostKind::AdminNotice, agent_id)
            .await;
        let thread = match opened {
            Ok(thread) => thread,
            Err(error) => {
                self.store.forget_seen(Once::AdminNotice, &key).await?;
                return Err(error);
            }
        };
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

fn told_already(channel_id: &str, root_id: Option<String>) -> String {
    let place = root_id
        .map(|root_id| format!(" in thread {}", ThreadKey::new(channel_id, root_id)))
        .unwrap_or_default();
    format!(
        "the admins were told something today already{place}; this works once per channel and day"
    )
}

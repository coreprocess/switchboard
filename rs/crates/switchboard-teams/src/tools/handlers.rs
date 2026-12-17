//! Carries out each tool for a session.

use std::time::Duration;

use serde_json::{Value, json};
use switchboard_core::text::clip;
use time::Time;

use super::{
    Reply, ToolContext,
    definitions::ToolName,
    inputs::{
        ConvertToConversation, DescribeConversation, NotifyAdmins, SendToConversation, SendUpdate,
        ShowCard, StartNewConversation, UpdateCard, Wait, parse,
    },
    waits::MAX_WAIT_MINUTES,
};
use crate::{
    conversations::{NewThread, SessionMessage, clipped},
    error::{Error, Result},
    moment::utc_day,
    platform::ThreadSummary,
    store::{conversations::Origin, seen::Once, sessions::SessionKind, tool_calls::Watched},
    switchboard::Switchboard,
};

impl Switchboard {
    pub(super) async fn run_tool(
        &self,
        name: ToolName,
        context: &ToolContext,
        input: &Value,
    ) -> Result<Reply> {
        let value = match name {
            ToolName::SendUpdate => self.send_update(context, parse(input)?).await,
            ToolName::ShowCard => self.show_card_tool(context, parse(input)?).await,
            ToolName::UpdateCard => self.update_card_tool(context, parse(input)?).await,
            ToolName::DescribeConversation => self.describe(context, parse(input)?).await,
            ToolName::ListConversations => self.list_conversations(context, parse(input)?).await,
            ToolName::ReadConversation => self.read_conversation(context, parse(input)?).await,
            ToolName::SendToConversation => self.send_to_conversation(context, parse(input)?).await,
            ToolName::StartNewConversation => {
                self.start_new_conversation(context, parse(input)?).await
            }
            ToolName::ConvertToConversation => {
                self.convert_to_conversation(context, parse(input)?).await
            }
            ToolName::NotifyAdmins => self.notify_admins(context, parse(input)?).await,
            ToolName::Wait => return self.wait(context, parse(input)?).await,
        };
        value.map(Reply::Value)
    }

    async fn send_update(&self, context: &ToolContext, input: SendUpdate) -> Result<Value> {
        if context.entry.root_id.is_none() {
            return Err(Error::refused(
                "this session has no conversation yet; use convert_to_conversation or start_new_conversation",
            ));
        }
        let message_id = self.post_update(&context.entry, &input.text).await?;
        Ok(json!({ "message_id": message_id }))
    }

    async fn show_card_tool(&self, context: &ToolContext, input: ShowCard) -> Result<Value> {
        let card_id = self.show_card(&context.entry, input.card).await?;
        Ok(json!({ "card_id": card_id }))
    }

    async fn update_card_tool(&self, context: &ToolContext, input: UpdateCard) -> Result<Value> {
        self.update_card(&context.entry, &input.card_id, input.card)
            .await?;
        Ok(json!({ "ok": true }))
    }

    async fn describe(&self, context: &ToolContext, input: DescribeConversation) -> Result<Value> {
        let Some(root_id) = &context.entry.root_id else {
            return Err(Error::refused(
                "this session has no conversation to describe",
            ));
        };
        let description = clipped(input.into_description());
        if description == crate::store::conversations::Description::default() {
            return Err(Error::refused("give a title, a summary or tags"));
        }
        let described = self
            .store
            .describe_conversation(&context.entry.channel_id, root_id, &description)
            .await?
            .ok_or_else(|| Error::refused("your conversation is not known any more"))?;
        Ok(json!({
            "conversation_id": described.root_id,
            "title": described.title,
            "summary": described.summary,
            "tags": described.tags,
        }))
    }

    async fn send_to_conversation(
        &self,
        context: &ToolContext,
        input: SendToConversation,
    ) -> Result<Value> {
        if context.entry.root_id.as_ref() == Some(&input.conversation_id) {
            return Err(Error::refused(
                "this is your own conversation; answer in it directly",
            ));
        }
        let thread = self.own_thread(context, &input.conversation_id).await?;
        let sent = self
            .deliver_from_session(SessionMessage {
                binding: &context.binding,
                root_id: &thread.root_id,
                from: &context.entry,
                text: &input.message,
            })
            .await?;
        Ok(json!({
            "conversation_id": thread.root_id,
            "url": sent.url,
            "delivered": sent.delivered,
        }))
    }

    async fn start_new_conversation(
        &self,
        context: &ToolContext,
        input: StartNewConversation,
    ) -> Result<Value> {
        let opened = self
            .open_thread(NewThread {
                origin_session: Some(&context.entry.session_id),
                briefing: input.briefing.filter(|briefing| !briefing.is_empty()),
                description: input.description.into_description(),
                ..NewThread::new(
                    &context.binding,
                    input.message,
                    Origin::StartNewConversation,
                )
            })
            .await?;
        Ok(json!({ "conversation_id": opened.root_id, "url": opened.url }))
    }

    async fn convert_to_conversation(
        &self,
        context: &ToolContext,
        input: ConvertToConversation,
    ) -> Result<Value> {
        let entry = &context.entry;
        if entry.root_id.is_some() {
            return Err(Error::refused("this session already owns a conversation"));
        }
        if entry.kind != SessionKind::Job {
            return Err(Error::refused("only job sessions can be converted"));
        }
        let opened = self
            .open_thread(NewThread {
                owning_session: Some(&entry.session_id),
                origin_session: Some(&entry.session_id),
                description: input.description.into_description(),
                ..NewThread::new(
                    &context.binding,
                    input.message,
                    Origin::ConvertToConversation,
                )
            })
            .await?;
        self.store
            .set_session_thread(&entry.session_id, Some(&opened.root_id))
            .await?;
        self.ensure_working(&entry.session_id).await?;
        Ok(json!({ "conversation_id": opened.root_id, "url": opened.url }))
    }

    async fn wait(&self, context: &ToolContext, input: Wait) -> Result<Reply> {
        let watched = match &input.conversation_id {
            None => None,
            Some(id) if context.entry.root_id.as_ref() == Some(id) => {
                return Err(Error::refused(
                    "messages in your own conversation end a wait anyway; leave out conversation_id",
                ));
            }
            Some(id) => Some(Watched {
                channel_id: context.binding.channel_id.clone(),
                root_id: self.own_thread(context, id).await?.root_id,
            }),
        };
        let minutes = input.minutes.min(f64::from(MAX_WAIT_MINUTES));
        Ok(Reply::Wait {
            until: self.now() + Duration::from_secs_f64(minutes * 60.0),
            watched,
        })
    }

    /// A message to the admins as a thread of its own, with an @mention of each. Once per channel and (UTC) day,
    /// claimed by inserting the day's row; later calls that day get the link to the earlier message.
    async fn notify_admins(&self, context: &ToolContext, input: NotifyAdmins) -> Result<Value> {
        let binding = &context.binding;
        let now = self.now();
        let key = format!("{}|{}", binding.channel_id, utc_day(now));
        if !self.store.first_time(Once::AdminNotice, &key, now).await? {
            let midnight = now.replace_time(Time::MIDNIGHT);
            let earlier = self
                .store
                .admin_notice_since(&binding.channel_id, midnight)
                .await?;
            let mut answer = json!({
                "posted": false,
                "reason": "the admins of this channel were already notified today; nothing was posted",
            });
            if let Some(root_id) = earlier {
                let url = self
                    .platform
                    .message_url(&binding.channel(), &root_id, &root_id)
                    .await?;
                answer["conversation_id"] = root_id.into();
                answer["url"] = url.into();
            }
            return Ok(answer);
        }
        let mentions = self.admin_mentions(binding);
        let admins = mentions.len();
        let opened = self
            .open_thread(NewThread {
                mentions,
                origin_session: Some(&context.entry.session_id),
                ..NewThread::new(
                    binding,
                    format!(
                        "📣 **Message for the Switchboard admins**\n\n{}",
                        input.message
                    ),
                    Origin::AdminNotice,
                )
            })
            .await;
        match opened {
            Ok(opened) => {
                tracing::info!(
                    channel_id = binding.channel_id,
                    session_id = context.entry.session_id,
                    admins,
                    "admins notified"
                );
                Ok(json!({
                    "posted": true,
                    "conversation_id": opened.root_id,
                    "url": opened.url,
                    "admins_notified": admins,
                }))
            }
            Err(error) => {
                // not posted: a later call may try again today
                self.store.forget_seen(Once::AdminNotice, &key).await?;
                Err(error)
            }
        }
    }

    /// A thread of the session's channel; anything else (other channels, unknown IDs) is refused.
    pub(super) async fn own_thread(
        &self,
        context: &ToolContext,
        root_id: &str,
    ) -> Result<ThreadSummary> {
        let channel = context.binding.channel();
        self.read(&channel, self.platform.thread(&channel, root_id))
            .await?
            .ok_or_else(|| {
                Error::refused(format!(
                    "'{}' is not a conversation of your channel",
                    clip(root_id, 60)
                ))
            })
    }
}

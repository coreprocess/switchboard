//! Delivery: brings a message to the session that owns its thread, and starts one when the thread has none. Two
//! kinds of messages arrive in threads: a person's post, and a message another session sends with
//! `send_to_conversation`. The owning session is created only under a claim on the conversation, so concurrent
//! messages on several pods never create two sessions for one thread.

use switchboard_core::{
    content::ContentBlock,
    id::random_token,
    text::{clip, neutralise},
};
use time::OffsetDateTime;
use tokio::time::Instant;

use super::{Posting, title_of};
use crate::{
    attachments::IncomingAttachment,
    error::Result,
    moment,
    platform::Outbound,
    sessions::CreateSession,
    store::{
        bindings::Binding,
        conversations::Conversation,
        posts::PostKind,
        sessions::{SessionEntry, SessionKind},
    },
    switchboard::Switchboard,
    text::{Person, human_message, session_message_header},
    tools::waits::SeenMessage,
};

const CONFIRMATION_PENDING_NOTE: &str =
    "⚠️ The agent is waiting for a confirmation; it reads this message afterwards.";

/// A person's post in a bound channel.
#[derive(Debug, Clone)]
pub struct PersonMessage {
    pub binding: Binding,
    pub root_id: String,
    pub message_id: String,
    pub from: Person,
    pub at: OffsetDateTime,
    pub text: String,
    pub attachments: Vec<IncomingAttachment>,
}

/// A message of one session for another thread of its channel.
#[derive(Debug, Clone, Copy)]
pub struct SessionMessage<'a> {
    pub binding: &'a Binding,
    /// The target thread.
    pub root_id: &'a str,
    pub from: &'a SessionEntry,
    pub text: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentMessage {
    pub url: String,
    /// Whether it reached the thread's session; the note is in the thread in any case.
    pub delivered: bool,
}

/// A message on its way to a session: the post it arrived with, and what the session receives.
pub(super) struct Trigger {
    pub message_id: String,
    pub at: OffsetDateTime,
    /// Header line and text.
    pub text: String,
    pub images: Vec<ContentBlock>,
}

impl Switchboard {
    /// A person posted in a bound channel: a new thread or a reply. An error means that no session got the message.
    pub async fn deliver_from_person(&self, message: PersonMessage) -> Result<()> {
        let PersonMessage {
            binding,
            root_id,
            message_id,
            from,
            at,
            text,
            attachments,
        } = message;
        let channel = binding.channel();
        let seen = SeenMessage {
            from: from.name.clone().unwrap_or_else(|| "unknown".to_owned()),
            at,
            text: text.clone(),
        };
        self.end_waits_watching(&binding.channel_id, &root_id, &seen)
            .await;
        self.persistently(async || {
            let Binding {
                team_id,
                channel_id,
                ..
            } = &binding;
            let known = self
                .store
                .ensure_conversation(team_id, channel_id, &root_id, self.now());
            Ok(known.await?)
        })
        .await?;
        let prepared = self
            .prepare_attachments(&binding.channel_id, &root_id, attachments)
            .await;
        if !prepared.rejected.is_empty() {
            let names: Vec<String> = prepared
                .rejected
                .iter()
                .map(|rejected| format!("{} ({})", rejected.name, rejected.reason))
                .collect();
            let names = clip(&names.join(", "), 500);
            self.note(
                &channel,
                &root_id,
                &format!("ℹ️ Not passed to the agent: {names}."),
            )
            .await;
        }
        let lines: Vec<String> = std::iter::once(text)
            .chain(prepared.rejected.iter().map(|rejected| {
                format!(
                    "[attachment not supported] name={} type={}",
                    rejected.name, rejected.media_type
                )
            }))
            .filter(|line| !line.is_empty())
            .collect();
        let trigger = Trigger {
            message_id,
            at,
            text: human_message(&from, at, &lines.join("\n")),
            images: prepared.blocks,
        };
        let delivered = self
            .persistently(|| self.deliver(&binding, &root_id, &trigger))
            .await?;
        let Some(owner) = delivered else {
            return Ok(());
        };
        match self.store.confirmation_open(&owner).await {
            Ok(false) => {}
            Ok(true) => {
                self.note(&channel, &root_id, CONFIRMATION_PENDING_NOTE)
                    .await;
            }
            // the message is delivered; only the hint is missing
            Err(error) => tracing::warn!(%error, session_id = owner, "confirmations not read"),
        }
        Ok(())
    }

    /// A session sends a message into another thread of its channel: it appears there as a visible note and
    /// reaches the thread's session. Fire and forget: nothing comes back to the sender. Once the note is posted, a
    /// failed delivery is reported (`delivered: false`) rather than an error, so the sender does not post it twice.
    pub async fn deliver_from_session(&self, message: SessionMessage<'_>) -> Result<SentMessage> {
        let SessionMessage {
            binding,
            root_id,
            from,
            text,
        } = message;
        let channel = binding.channel();
        self.store
            .ensure_conversation(&binding.team_id, &binding.channel_id, root_id, self.now())
            .await?;
        let note = format!("🔁 **From {}:**\n\n{text}", self.sender_name(from).await?);
        let posting = Posting {
            kind: PostKind::SessionMessage,
            session_id: Some(&from.session_id),
        };
        let message_id = self
            .post_message(&channel, root_id, &Outbound::text(note), posting)
            .await?;
        let url = self
            .platform
            .message_url(&channel, root_id, &message_id)
            .await?;
        let at = self.now();
        let header = session_message_header(
            &from.session_id,
            from.kind.as_str(),
            from.root_id.as_deref().unwrap_or("none"),
            at,
        );
        let trigger = Trigger {
            message_id,
            at,
            text: format!("{header}\n{}", neutralise(text)),
            images: Vec::new(),
        };
        if let Err(error) = self.deliver(binding, root_id, &trigger).await {
            tracing::warn!(%error, channel_id = binding.channel_id, root_id, "session message not delivered");
            let reason = error.reason();
            self.note(
                &channel,
                root_id,
                &format!("⚠️ The message above could not be passed to the agent: {reason}."),
            )
            .await;
            return Ok(SentMessage {
                url,
                delivered: false,
            });
        }
        Ok(SentMessage {
            url,
            delivered: true,
        })
    }

    /// The sender as people in the target thread see it: its conversation's title, or its job.
    async fn sender_name(&self, from: &SessionEntry) -> Result<String> {
        let Some(root_id) = &from.root_id else {
            return Ok("a job of this channel".to_owned());
        };
        let conversation = self.store.conversation(&from.channel_id, root_id).await?;
        if let Some(title) = conversation.as_ref().and_then(|known| known.title.as_ref()) {
            return Ok(title.clone());
        }
        let channel = from.channel();
        let thread = self
            .read(&channel, self.platform.thread(&channel, root_id))
            .await
            .ok()
            .flatten();
        let title = title_of(
            conversation.as_ref(),
            thread.as_ref().map(|thread| &thread.root),
        );
        Ok(clip(&title, 200))
    }

    /// Gets a message to the thread's owning session, creating one (under a claim) when there is none. Returns the
    /// session that was there already and took the message. After an error no session has the message.
    async fn deliver(
        &self,
        binding: &Binding,
        root_id: &str,
        trigger: &Trigger,
    ) -> Result<Option<String>> {
        let deadline = Instant::now() + self.timing.claim_wait;
        // one claim per delivery, not per pod: two messages on the same pod must not both create a session
        let claim = format!("{}:{}", self.pod_id, random_token(16));
        loop {
            let Some(conversation) = self
                .store
                .conversation(&binding.channel_id, root_id)
                .await?
            else {
                return Ok(None);
            };
            if let Some(owner) = &conversation.owning_session {
                let entry = self.store.session_entry(owner).await?;
                if let Some(entry) = entry.as_ref().filter(|entry| entry.is_active())
                    && self.send_to_owner(entry, trigger).await?
                {
                    return Ok(Some(owner.clone()));
                }
                // `send_to_owner` ended it, so the reason is read again
                let ended = self.store.session_entry(owner).await?;
                let reason = ended.and_then(|entry| entry.end_reason);
                self.store
                    .detach_session(
                        &binding.channel_id,
                        root_id,
                        owner,
                        reason.as_deref().unwrap_or("ended"),
                    )
                    .await?;
                continue;
            }
            let now = self.now();
            let claimed = self
                .store
                .claim_conversation(
                    &binding.channel_id,
                    root_id,
                    &claim,
                    now,
                    now + self.timing.claim,
                )
                .await?;
            match claimed {
                Some(conversation) => {
                    // the claim can expire while the session is created; then another delivery won: send it there
                    if self
                        .start_conversation(binding, &conversation, &claim, trigger)
                        .await?
                    {
                        return Ok(None);
                    }
                }
                None if Instant::now() > deadline => {
                    self.note(
                        &binding.channel(),
                        root_id,
                        "⚠️ A message could not be passed on yet; please send it again.",
                    )
                    .await;
                    return Ok(None);
                }
                None => tokio::time::sleep(self.timing.claim_poll).await,
            }
        }
    }

    /// Sends to an active owner; `false` when the session turned out to have ended (then a new one starts).
    async fn send_to_owner(&self, owner: &SessionEntry, trigger: &Trigger) -> Result<bool> {
        let content = std::iter::once(ContentBlock::text(trigger.text.as_str()))
            .chain(trigger.images.iter().cloned())
            .collect();
        let Err(error) = self.send_message(owner, content).await else {
            return Ok(true);
        };
        if !error.session_took_nothing() {
            return Err(error);
        }
        let Some(reason) = self.session_over(owner).await? else {
            return Err(error);
        };
        self.end_session(&owner.session_id, reason).await?;
        Ok(false)
    }

    /// Creates the thread's session; `false` when the claim was lost meanwhile (then the delivery starts over).
    async fn start_conversation(
        &self,
        binding: &Binding,
        conversation: &Conversation,
        claim: &str,
        trigger: &Trigger,
    ) -> Result<bool> {
        let Conversation {
            channel_id,
            root_id,
            ..
        } = conversation;
        match self
            .create_conversation_session(binding, conversation, trigger)
            .await
        {
            Ok(entry) => {
                let session_id = &entry.session_id;
                let attached = self
                    .persistently(async || {
                        let attached = self
                            .store
                            .attach_session(channel_id, root_id, claim, session_id);
                        Ok(attached.await?)
                    })
                    .await;
                match attached {
                    Ok(true) => Ok(true),
                    Ok(false) => {
                        tracing::warn!(session_id, "claim lost while creating a session");
                        self.discard_session(entry).await;
                        Ok(false)
                    }
                    // it has the message and answers in the thread; the next message starts another session
                    Err(error) => {
                        tracing::error!(%error, session_id, "session not attached to its thread");
                        Ok(true)
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, channel_id, root_id, "conversation session not created");
                self.store.release_claim(channel_id, root_id, claim).await?;
                let reason = error.reason();
                self.note(
                    &binding.channel(),
                    root_id,
                    &format!(
                        "⚠️ Could not start an agent session: {reason}. Send another message to try again."
                    ),
                )
                .await;
                Ok(true)
            }
        }
    }

    async fn create_conversation_session(
        &self,
        binding: &Binding,
        conversation: &Conversation,
        trigger: &Trigger,
    ) -> Result<SessionEntry> {
        let first = self.first_message(binding, conversation, trigger).await?;
        self.create_session(CreateSession {
            binding,
            kind: SessionKind::Conversation,
            deployment_id: &binding.deployment_id,
            root_id: Some(&conversation.root_id),
            run: None,
            ordinal: conversation.session_count + 1,
            title_time: moment::of_message_id(&conversation.root_id)
                .unwrap_or(conversation.created_at),
            first_message: first.content,
            resources: first.resources,
        })
        .await
    }

    /// A session too many leaves the thread at once (nothing of it is posted) and is archived when idle.
    async fn discard_session(&self, entry: SessionEntry) {
        let session_id = entry.session_id.clone();
        let discarded = async {
            let detached = self.store.set_session_thread(&session_id, None).await?;
            self.archive_session(&detached.unwrap_or(entry), "claim_lost")
                .await
        };
        if let Err(error) = discarded.await {
            tracing::warn!(%error, session_id, "superfluous session not archived yet");
        }
    }
}

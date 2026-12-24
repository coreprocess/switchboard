//! What people write, on its way to the agent that is registered for the thread or has the channel.

use serde_json::Value;
use switchboard_core::{
    Error as CoreError,
    id::random_token,
    message::{CardAction, NewMessage, Sender},
    space::Person,
};
use time::OffsetDateTime;

use super::topic_of;
use crate::{
    attachments::{IncomingAttachment, LeftOut},
    error::{Error, Result},
    header::Header,
    moment::iso,
    store::{channels::ChannelEntry, threads::ThreadKey},
    switchboard::Switchboard,
};

/// How often a message is given to someone else because its recipient was deleted meanwhile.
const RECIPIENTS: usize = 3;
/// Names a message nobody has to recognise again.
const KEY_CHARS: usize = 24;

/// A message a person wrote in a channel.
#[derive(Debug, Clone)]
pub struct PersonMessage {
    pub channel: ChannelEntry,
    pub thread: ThreadKey,
    pub message_id: String,
    pub from: Person,
    pub at: OffsetDateTime,
    /// Markdown.
    pub text: String,
    pub attachments: Vec<IncomingAttachment>,
    /// The activity that brought the message.
    pub activity: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivered {
    ToAgent,
    /// The channel has no agent.
    ToNobody,
}

impl Switchboard {
    /// Gives a message to its agent. After an error it may be done again: the agent gets the message once.
    pub async fn deliver(&self, message: PersonMessage) -> Result<Delivered> {
        let PersonMessage {
            channel,
            thread,
            message_id,
            from,
            at,
            text,
            attachments,
            activity,
        } = message;
        if self.store.is_delivered(&activity).await? {
            return Ok(Delivered::ToAgent);
        }
        let topic = (message_id == thread.root_id).then(|| topic_of(None, &text, &[]));
        // people wait also when there is nobody yet: whoever gets the channel sees them
        let someone = self
            .store
            .person_waits(&thread, topic.as_deref(), None, at)
            .await?;
        if someone.is_none() {
            return Ok(Delivered::ToNobody);
        }
        let taken = self.take_attachments(attachments).await;
        let text = match (text.trim(), taken.file_ids.is_empty()) {
            ("", true) => "(a message without text)",
            (text, _) => text,
        };
        let header = Header::new()
            .with("from", &from.name)
            .with("person", &from.id)
            .with("message_id", &message_id)
            .with("at", &iso(at))
            .with_some("not_passed_on", LeftOut::list(&taken.left_out).as_deref());
        let is_told = self
            .notify(&Notice {
                channel: &channel,
                thread: &thread,
                person: &from,
                preferred: None,
                at,
                header,
                url: self.message_url(&channel, &thread, &message_id).await,
                text,
                file_ids: &taken.file_ids,
                card: None,
                card_content: None,
                activity: &activity,
            })
            .await?;
        if !is_told {
            return Ok(Delivered::ToNobody);
        }
        if let Some(names) = LeftOut::list(&taken.left_out) {
            let note = format!("ℹ️ Not passed to the agent: {names}");
            self.note(&channel, &thread, &note).await;
        }
        Ok(Delivered::ToAgent)
    }

    /// Tells the thread's agent of something a person did there; `false` when the channel has no agent. It may be done
    /// again after an error.
    pub async fn notify(&self, notice: &Notice<'_>) -> Result<bool> {
        let Notice {
            channel, thread, ..
        } = notice;
        for _ in 0..RECIPIENTS {
            // people may have their answer already; they do not wait again then
            if self.store.is_delivered(notice.activity).await? {
                return Ok(true);
            }
            // noted right before the agent is told, so that the one that gets the message is the one people see work
            let recipient = self
                .store
                .person_waits(thread, None, notice.preferred, notice.at)
                .await?;
            let Some(recipient) = recipient else {
                return Ok(false);
            };
            let row = self.store.thread(thread).await?;
            let title = row.as_ref().map(|row| row.shown_title());
            let line = Header::new()
                .with("channel", &channel.place())
                .with("channel_id", &channel.id)
                .with_some("thread", title.filter(|title| !title.is_empty()))
                .with("thread_id", &thread.to_string())
                .with(
                    "registered",
                    if recipient.is_registered {
                        "you"
                    } else {
                        "nobody"
                    },
                )
                .followed_by(notice.header.clone());
            let line = match &notice.url {
                Some(url) => line.with_url("url", url),
                None => line,
            };
            let from = Sender::Integration {
                person: Some(notice.person.clone()),
                place: channel.place(),
                url: notice.url.clone(),
                header: line.into_line(),
            };
            let message = NewMessage {
                file_ids: notice.file_ids.to_vec(),
                card: notice.card.clone(),
                card_content: notice.card_content.clone(),
                delivery_key: Some(notice.activity.to_owned()),
                ..NewMessage::text(from, notice.text)
            };
            match self.agents.send(&recipient.agent_id, message).await {
                Ok(_) => {
                    tracing::info!(
                        agent_id = recipient.agent_id,
                        channel_id = channel.id,
                        "agent notified"
                    );
                    return Ok(true);
                }
                // deleted meanwhile; the next one in line gets it
                Err(CoreError::NotFound(_)) => {}
                Err(error) => return Err(error.into()),
            }
        }
        Err(Error::refused("the agent could not be reached"))
    }

    /// Tells an agent something about its channel, in the background.
    pub fn tell(
        &self,
        agent_id: &str,
        channel: &ChannelEntry,
        header: Header,
        text: impl Into<String>,
    ) {
        let agent_id = agent_id.to_owned();
        let from = Sender::Integration {
            person: None,
            place: channel.place(),
            url: None,
            header: header.into_line(),
        };
        let message = NewMessage {
            delivery_key: Some(format!("teams|{}", random_token(KEY_CHARS))),
            ..NewMessage::text(from, text)
        };
        self.spawn(async move |sb| {
            let sent = sb
                .persistently(async || Ok(sb.agents.send(&agent_id, message.clone()).await?))
                .await;
            match sent {
                Ok(_) | Err(Error::Core(CoreError::NotFound(_))) => {}
                Err(error) => tracing::warn!(%error, agent_id, "an agent was not told"),
            }
        });
    }
}

/// Something a person did in a thread, for the thread's agent.
pub struct Notice<'a> {
    pub channel: &'a ChannelEntry,
    pub thread: &'a ThreadKey,
    pub person: &'a Person,
    /// Who gets it when nobody is registered for the thread, instead of the agent that has the channel.
    pub preferred: Option<&'a str>,
    pub at: OffsetDateTime,
    /// What the header says beyond channel and thread.
    pub header: Header,
    pub url: Option<String>,
    pub text: &'a str,
    pub file_ids: &'a [String],
    pub card: Option<CardAction>,
    /// The card as the person saw it.
    pub card_content: Option<Value>,
    /// The activity that brought it.
    pub activity: &'a str,
}

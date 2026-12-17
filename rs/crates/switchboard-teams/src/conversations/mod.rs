//! Conversations are threads; this is Switchboard's augmentation of them: which session owns a thread, its
//! description, its briefing, and which session posted which message. Every message Switchboard posts goes through
//! here, so it is attributed and counts as activity.

mod delivery;
mod first_message;
pub mod history;
mod history_text;

use switchboard_core::text::clip;
use time::OffsetDateTime;

pub use delivery::{PersonMessage, SessionMessage};

use crate::{
    cards::render::card_text,
    error::{Error, Result},
    platform::{ChannelRef, Mention, Outbound, PlatformResult, ThreadMessage},
    store::{
        bindings::Binding,
        conversations::{Conversation, Description, Origin},
        posts::{Post, PostKind},
    },
    switchboard::Switchboard,
    tools::waits::SeenMessage,
};

const MAX_TITLE_CHARS: usize = 200;
const MAX_SUMMARY_CHARS: usize = 2_000;

/// A thread Switchboard opens.
#[derive(Debug, Clone)]
pub struct NewThread<'a> {
    pub binding: &'a Binding,
    pub text: String,
    /// People the post notifies.
    pub mentions: Vec<Mention>,
    pub origin: Origin,
    /// The session the thread belongs to from the start.
    pub owning_session: Option<&'a str>,
    /// The session that opened the thread; Switchboard itself when absent.
    pub origin_session: Option<&'a str>,
    /// A session that ended before: the next message continues after it.
    pub previous: Option<(&'a str, &'a str)>,
    pub briefing: Option<String>,
    pub description: Description,
}

impl<'a> NewThread<'a> {
    pub fn new(binding: &'a Binding, text: impl Into<String>, origin: Origin) -> Self {
        Self {
            binding,
            text: text.into(),
            mentions: Vec::new(),
            origin,
            owning_session: None,
            origin_session: None,
            previous: None,
            briefing: None,
            description: Description::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedThread {
    pub root_id: String,
    pub url: String,
}

/// Who posts, and what kind of message it is.
#[derive(Debug, Clone, Copy)]
pub struct Posting<'a> {
    pub kind: PostKind,
    /// Absent for Switchboard's own messages.
    pub session_id: Option<&'a str>,
}

impl Posting<'_> {
    const NOTE: Self = Self {
        kind: PostKind::Note,
        session_id: None,
    };
}

/// The title people and agents see: the description's, else the post's subject, else its first line.
pub fn title_of(conversation: Option<&Conversation>, root: Option<&ThreadMessage>) -> String {
    if let Some(title) = conversation.and_then(|known| known.title.as_deref()) {
        return title.to_owned();
    }
    let Some(root) = root else {
        return "untitled".to_owned();
    };
    if let Some(subject) = &root.subject {
        return subject.clone();
    }
    root.text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map_or_else(|| "untitled".to_owned(), |line| clip(line, 100))
}

pub fn clipped(description: Description) -> Description {
    Description {
        title: description.title.map(|title| clip(&title, MAX_TITLE_CHARS)),
        summary: description
            .summary
            .map(|summary| clip(&summary, MAX_SUMMARY_CHARS)),
        tags: description.tags,
    }
}

impl Switchboard {
    /// Posts a new message into a thread for a session or for Switchboard itself: attributed, counted as activity
    /// (except Switchboard's notes), and seen by sessions waiting for a message in this conversation.
    pub async fn post_message(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        content: &Outbound,
        posting: Posting<'_>,
    ) -> Result<String> {
        let message_id = self.platform.reply(channel, root_id, content).await?;
        self.arrived(channel, root_id, &message_id, content, posting)
            .await;
        Ok(message_id)
    }

    /// Turns a message Switchboard showed before (the "working…" message) into a new message, like `post_message`.
    pub async fn publish_message(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        content: &Outbound,
        posting: Posting<'_>,
    ) -> Result<()> {
        self.platform
            .update(channel, root_id, message_id, content)
            .await?;
        self.arrived(channel, root_id, message_id, content, posting)
            .await;
        Ok(())
    }

    /// The message is in the thread. What cannot be recorded about it is logged only: an error would have the
    /// message posted again.
    async fn arrived(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        content: &Outbound,
        posting: Posting<'_>,
    ) {
        let now = self.now();
        let recorded = async {
            self.record_post(channel, root_id, message_id, posting)
                .await?;
            if posting.kind != PostKind::Note {
                self.touch(&channel.channel_id, root_id).await?;
            }
            Ok::<_, Error>(())
        };
        if let Err(error) = recorded.await {
            tracing::warn!(%error, channel_id = channel.channel_id, message_id, "post not recorded");
        }
        let text = match content {
            Outbound::Text { text, .. } => text.clone(),
            Outbound::Card(card) => card_text(card),
        };
        let from = posting.session_id.map_or_else(
            || "Switchboard".to_owned(),
            |session_id| format!("agent (session {session_id})"),
        );
        self.end_waits_watching(
            &channel.channel_id,
            root_id,
            &SeenMessage {
                from,
                at: now,
                text,
            },
        )
        .await;
    }

    pub async fn record_post(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        posting: Posting<'_>,
    ) -> Result<()> {
        let post = Post {
            channel_id: channel.channel_id.clone(),
            message_id: message_id.to_owned(),
            root_id: root_id.to_owned(),
            kind: posting.kind,
            session_id: posting.session_id.map(str::to_owned),
        };
        Ok(self.store.record_post(&post, self.now()).await?)
    }

    /// Something happened in the conversation that counts as activity (archive and retention count from it).
    pub async fn touch(&self, channel_id: &str, root_id: &str) -> Result<()> {
        Ok(self
            .store
            .touch_conversation(channel_id, root_id, self.now())
            .await?)
    }

    /// Opens a new thread in the binding's channel and records it as a conversation.
    pub async fn open_thread(&self, thread: NewThread<'_>) -> Result<OpenedThread> {
        let channel = thread.binding.channel();
        let content = Outbound::Text {
            text: thread.text,
            mentions: thread.mentions,
        };
        let posted = self.platform.post_thread(&channel, &content).await?;
        let posting = Posting {
            kind: PostKind::Opening,
            session_id: thread.origin_session,
        };
        self.record_post(&channel, &posted.root_id, &posted.root_id, posting)
            .await?;
        let now: OffsetDateTime = self.now();
        let description = clipped(thread.description);
        let conversation = Conversation {
            channel_id: channel.channel_id,
            root_id: posted.root_id.clone(),
            team_id: channel.team_id,
            origin: thread.origin,
            owning_session: thread.owning_session.map(str::to_owned),
            session_count: i32::from(thread.owning_session.is_some()),
            previous_session: thread.previous.map(|(session, _)| session.to_owned()),
            previous_reason: thread.previous.map(|(_, reason)| reason.to_owned()),
            title: description.title,
            summary: description.summary,
            tags: description.tags.unwrap_or_default(),
            briefing: thread.briefing,
            origin_session: thread.origin_session.map(str::to_owned),
            created_at: now,
            last_activity: now,
        };
        self.store.open_conversation(&conversation).await?;
        Ok(OpenedThread {
            root_id: posted.root_id,
            url: posted.url,
        })
    }

    /// The admins of the binding's tenant (`SWITCHBOARD_ADMINS`), as people a post notifies.
    pub fn admin_mentions(&self, binding: &Binding) -> Vec<Mention> {
        self.config
            .admins
            .iter()
            .filter(|admin| admin.tenant.eq_ignore_ascii_case(&binding.tenant_id))
            .map(|admin| Mention {
                id: admin.object_id.clone(),
                name: admin
                    .label
                    .clone()
                    .unwrap_or_else(|| "Switchboard admin".to_owned()),
            })
            .collect()
    }

    /// A notice from Switchboard to the whole channel, as a thread of its own (a reply there reaches an agent).
    pub async fn channel_notice(&self, binding: &Binding, text: &str) -> Result<()> {
        self.open_thread(NewThread::new(binding, text, Origin::Notice))
            .await?;
        Ok(())
    }

    /// A note from Switchboard in a thread; one that cannot be posted is logged only.
    pub async fn note(&self, channel: &ChannelRef, root_id: &str, text: &str) {
        let posted = self
            .post_message(channel, root_id, &Outbound::text(text), Posting::NOTE)
            .await;
        if let Err(error) = posted {
            tracing::warn!(%error, channel_id = channel.channel_id, root_id, "note not posted");
        }
    }

    /// Runs a read of the platform; one that is refused counts as a check of the channel's read access.
    pub async fn read<T>(
        &self,
        channel: &ChannelRef,
        read: impl Future<Output = PlatformResult<T>>,
    ) -> PlatformResult<T> {
        let result = read.await;
        if matches!(result, Err(crate::platform::PlatformError::ReadDenied)) {
            self.read_refused(channel).await;
        }
        result
    }
}

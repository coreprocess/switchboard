//! A conversation's history: the thread as people see it (the truth), annotated with what only Switchboard knows:
//! which session posted Switchboard's messages, card states and clicks, briefings, and when sessions started and
//! ended. Continuations get it as text (`history_text`); `read_conversation` as entries.

use std::collections::HashMap;

use time::OffsetDateTime;

use crate::{
    cards::render::card_text,
    error::Result,
    platform::{Author, ChannelRef, ImageRef, ThreadMessage},
    store::{
        cards::{Card, CardState},
        posts::{Post, PostKind},
        sessions::SessionEntry,
    },
    switchboard::Switchboard,
};

/// At most this many messages of a thread are read.
pub const HISTORY_MESSAGES: usize = 500;
/// A continuation brings the images of this many of the latest messages.
const IMAGE_MESSAGES: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// A person's message.
    Message,
    /// Something Switchboard posted.
    Posted(PostKind),
    /// Another app's message.
    App,
    SessionChange,
}

impl EntryKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Message => "message",
            Self::Posted(kind) => kind.as_str(),
            Self::App => "app",
            Self::SessionChange => "session-change",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Click {
    pub verb: String,
    pub by: String,
    pub aad: String,
    pub at: OffsetDateTime,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardNote {
    pub card_id: String,
    pub state: CardState,
    pub last_click: Option<Click>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// Absent for session changes.
    pub message_id: Option<String>,
    pub at: OffsetDateTime,
    pub kind: EntryKind,
    /// Who wrote it, as people would say it.
    pub from: String,
    pub aad: Option<String>,
    pub session: Option<String>,
    pub text: String,
    pub card: Option<CardNote>,
    pub briefing: Option<String>,
    pub images: Vec<ImageRef>,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct History {
    /// Oldest first.
    pub entries: Vec<HistoryEntry>,
    /// The thread is longer than what was read.
    pub truncated: bool,
}

impl History {
    pub fn latest_images(&self) -> impl Iterator<Item = &ImageRef> {
        let messages: Vec<&HistoryEntry> = self
            .entries
            .iter()
            .filter(|entry| entry.message_id.is_some())
            .collect();
        let skipped = messages.len().saturating_sub(IMAGE_MESSAGES);
        messages
            .into_iter()
            .skip(skipped)
            .flat_map(|entry| &entry.images)
    }
}

impl From<&Card> for CardNote {
    fn from(card: &Card) -> Self {
        let last_click = card
            .last_click_verb
            .as_ref()
            .zip(card.last_click_at)
            .map(|(verb, at)| Click {
                verb: verb.clone(),
                by: card
                    .last_click_by
                    .clone()
                    .unwrap_or_else(|| "unknown".to_owned()),
                aad: card.last_click_aad.clone().unwrap_or_default(),
                at,
                data: card
                    .last_click_data
                    .clone()
                    .unwrap_or_else(|| "{}".to_owned()),
            });
        Self {
            card_id: card.card_id.clone(),
            state: card.state,
            last_click,
        }
    }
}

impl Switchboard {
    /// The thread's history: its latest messages and the session changes since the first of them.
    pub async fn thread_history(&self, channel: &ChannelRef, root_id: &str) -> Result<History> {
        let thread = self
            .read(
                channel,
                self.platform
                    .read_thread(channel, root_id, HISTORY_MESSAGES),
            )
            .await?;
        let channel_id = &channel.channel_id;
        let posts: HashMap<String, Post> = self
            .store
            .posts(channel_id, root_id)
            .await?
            .into_iter()
            .map(|post| (post.message_id.clone(), post))
            .collect();
        let cards: HashMap<String, CardNote> = self
            .store
            .thread_cards(channel_id, root_id)
            .await?
            .iter()
            .filter_map(|card| Some((card.message_id.clone()?, CardNote::from(card))))
            .collect();
        let briefing = self
            .store
            .conversation(channel_id, root_id)
            .await?
            .and_then(|conversation| conversation.briefing);
        let mut entries: Vec<HistoryEntry> = thread
            .messages
            .into_iter()
            .map(|message| {
                let post = posts.get(&message.message_id);
                let card = cards.get(&message.message_id).cloned();
                entry_of(message, post, card, briefing.as_deref())
            })
            .collect();
        let first = entries.first().map(|entry| entry.at);
        let sessions = self.store.thread_sessions(channel_id, root_id).await?;
        entries.extend(
            sessions
                .iter()
                .flat_map(session_changes)
                .filter(|change| first.is_none_or(|first| change.at >= first)),
        );
        entries.sort_by_key(|entry| entry.at);
        Ok(History {
            entries,
            truncated: thread.truncated,
        })
    }
}

fn entry_of(
    message: ThreadMessage,
    post: Option<&Post>,
    card: Option<CardNote>,
    briefing: Option<&str>,
) -> HistoryEntry {
    let text: Vec<String> = std::iter::once(message.text)
        .chain(message.cards.iter().map(card_text))
        .filter(|text| !text.is_empty())
        .collect();
    let (kind, from, aad, session) = match (post, message.author) {
        (Some(post), _) => {
            let from = if post.session_id.is_some() {
                "agent"
            } else {
                "Switchboard"
            };
            (
                EntryKind::Posted(post.kind),
                from.to_owned(),
                None,
                post.session_id.clone(),
            )
        }
        (None, Author::App { name }) => (EntryKind::App, name, None, None),
        (
            None,
            Author::Person {
                name,
                aad_object_id,
            },
        ) => (EntryKind::Message, name, aad_object_id, None),
    };
    let is_opening = kind == EntryKind::Posted(PostKind::Opening);
    HistoryEntry {
        message_id: Some(message.message_id),
        at: message.at,
        kind,
        from,
        aad,
        session,
        text: text.join("\n"),
        card,
        briefing: briefing.filter(|_| is_opening).map(str::to_owned),
        images: message.images,
        files: message.files,
    }
}

fn session_changes(session: &SessionEntry) -> Vec<HistoryEntry> {
    let id = &session.session_id;
    let change = |at, text| HistoryEntry {
        message_id: None,
        at,
        kind: EntryKind::SessionChange,
        from: "Switchboard".to_owned(),
        aad: None,
        session: Some(id.clone()),
        text,
        card: None,
        briefing: None,
        images: Vec::new(),
        files: Vec::new(),
    };
    let started = change(
        session.created_at,
        format!("session {id} started (#{})", session.ordinal),
    );
    let ended = session.ended_at.map(|at| {
        let reason = session.end_reason.as_deref().unwrap_or("ended");
        change(at, format!("session {id} ended: {reason}"))
    });
    std::iter::once(started).chain(ended).collect()
}

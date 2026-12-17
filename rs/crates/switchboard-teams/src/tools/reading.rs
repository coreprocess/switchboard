//! `list_conversations` and `read_conversation`: the channel as the platform shows it, with what Switchboard knows
//! about it. Agents write descriptions too, so every string an agent reads back is neutralised like people's text.

use std::collections::HashMap;

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use switchboard_core::text::{clip, neutralise};

use super::{
    ToolContext,
    inputs::{ListConversations, ReadConversation},
};
use crate::{
    conversations::{
        history::{CardNote, HistoryEntry},
        title_of,
    },
    error::{Error, Result},
    moment::iso,
    platform::{PlatformError, ThreadSummary},
    store::conversations::Conversation,
    switchboard::Switchboard,
};

/// Threads per `list_conversations` result, and the platform's pages read at most to fill one.
const LIST_SIZE: usize = 20;
const LIST_PAGES: usize = 5;
/// Entries per `read_conversation` result.
const READ_SIZE: usize = 30;
const OPENING_CHARS: usize = 500;
const ENTRY_CHARS: usize = 4_000;

impl Switchboard {
    pub(super) async fn list_conversations(
        &self,
        context: &ToolContext,
        input: ListConversations,
    ) -> Result<Value> {
        let since = input.active_since()?;
        let wanted: Vec<String> = input
            .tags
            .iter()
            .flatten()
            .map(|tag| tag.trim().to_lowercase())
            .collect();
        let channel = context.binding.channel();
        let mut listed = Vec::new();
        let mut cursor = input.cursor;
        for _ in 0..LIST_PAGES {
            let page = self
                .read(
                    &channel,
                    self.platform.list_threads(&channel, cursor.as_deref()),
                )
                .await?;
            let read = page.threads.len();
            let mut threads = page.threads;
            // the platform lists threads by latest activity: once one is older, all that follow are
            threads.retain(|thread| since.is_none_or(|since| thread.last_activity >= since));
            let ids: Vec<String> = threads
                .iter()
                .map(|thread| thread.root_id.clone())
                .collect();
            let known: HashMap<String, Conversation> = self
                .store
                .conversations(&channel.channel_id, &ids)
                .await?
                .into_iter()
                .map(|conversation| (conversation.root_id.clone(), conversation))
                .collect();
            for thread in &threads {
                let conversation = known.get(&thread.root_id);
                let active = conversation.is_some_and(|known| known.owning_session.is_some());
                if (input.active_only == Some(true) && !active) || !has_tags(conversation, &wanted)
                {
                    continue;
                }
                let own = context.entry.root_id.as_ref() == Some(&thread.root_id);
                listed.push(summary(thread, conversation, own));
            }
            cursor = page.cursor.filter(|_| threads.len() == read);
            if cursor.is_none() || listed.len() >= LIST_SIZE {
                break;
            }
        }
        let mut result = json!({ "conversations": listed });
        if let Some(cursor) = cursor {
            result["cursor"] = cursor.into();
        }
        Ok(result)
    }

    pub(super) async fn read_conversation(
        &self,
        context: &ToolContext,
        input: ReadConversation,
    ) -> Result<Value> {
        let before = input.cursor.as_deref().map(decode_cursor).transpose()?;
        let thread = self.own_thread(context, &input.conversation_id).await?;
        let history = self
            .thread_history(&context.binding.channel(), &thread.root_id)
            .await?;
        let mut newest_first: Vec<(String, &HistoryEntry)> = history
            .entries
            .iter()
            .map(|entry| (entry_key(entry), entry))
            .filter(|(key, _)| before.as_ref().is_none_or(|before| key < before))
            .collect();
        newest_first.sort_by(|(a, _), (b, _)| b.cmp(a));
        let more = newest_first.len() > READ_SIZE;
        newest_first.truncate(READ_SIZE);
        let entries: Vec<Value> = newest_first
            .iter()
            .map(|(_, entry)| describe_entry(entry))
            .collect();
        let mut result = json!({
            "conversation_id": thread.root_id,
            "url": thread.url,
            "entries": entries,
        });
        match newest_first.last() {
            Some((key, _)) if more => {
                result["cursor"] = BASE64_URL_SAFE_NO_PAD.encode(key).into();
            }
            _ if history.truncated => result["older_messages_not_read"] = true.into(),
            _ => {}
        }
        Ok(result)
    }
}

/// Orders entries and pages through them stably, also when new messages arrive.
fn entry_key(entry: &HistoryEntry) -> String {
    let id = entry.message_id.clone().unwrap_or_else(|| {
        format!(
            "{}:{}",
            entry.kind.as_str(),
            entry.session.as_deref().unwrap_or_default()
        )
    });
    format!("{}|{id}", iso(entry.at))
}

fn decode_cursor(cursor: &str) -> Result<String> {
    BASE64_URL_SAFE_NO_PAD
        .decode(cursor)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or(Error::Platform(PlatformError::InvalidCursor))
}

fn has_tags(conversation: Option<&Conversation>, wanted: &[String]) -> bool {
    let tags: Vec<String> = conversation
        .iter()
        .flat_map(|known| &known.tags)
        .map(|tag| tag.to_lowercase())
        .collect();
    wanted.iter().all(|tag| tags.contains(tag))
}

fn summary(thread: &ThreadSummary, conversation: Option<&Conversation>, own: bool) -> Value {
    let summary = conversation.and_then(|known| known.summary.as_deref());
    let tags: Vec<String> = conversation
        .iter()
        .flat_map(|known| &known.tags)
        .map(|tag| neutralise(tag))
        .collect();
    let mut described = json!({
        "conversation_id": thread.root_id,
        "url": thread.url,
        "title": neutralise(&title_of(conversation, Some(&thread.root))),
        "summary": summary.map(neutralise),
        "tags": tags,
        "opening_post": clip(&neutralise(&thread.root.text), OPENING_CHARS),
        "created": iso(thread.root.at),
        "last_activity": iso(thread.last_activity),
        "replies": thread.reply_count,
        "has_active_session": conversation.is_some_and(|known| known.owning_session.is_some()),
    });
    if own {
        described["own"] = true.into();
    }
    described
}

fn describe_entry(entry: &HistoryEntry) -> Value {
    let mut described = serde_json::Map::new();
    let mut set = |key: &str, value: Value| {
        described.insert(key.to_owned(), value);
    };
    if let Some(message_id) = &entry.message_id {
        set("message_id", json!(message_id));
    }
    set("at", json!(iso(entry.at)));
    set("kind", json!(entry.kind.as_str()));
    set("from", json!(neutralise(&entry.from)));
    if let Some(aad) = &entry.aad {
        set("aad", json!(aad));
    }
    if let Some(session) = &entry.session {
        set("session", json!(session));
    }
    set("text", json!(clip(&neutralise(&entry.text), ENTRY_CHARS)));
    if let Some(card) = &entry.card {
        set("card", describe_card(card));
    }
    if let Some(briefing) = &entry.briefing {
        set("briefing", json!(neutralise(briefing)));
    }
    if !entry.images.is_empty() {
        let names = entry.images.iter().map(|image| neutralise(&image.name));
        set("images", names.collect());
    }
    if !entry.files.is_empty() {
        set(
            "files",
            entry.files.iter().map(|name| neutralise(name)).collect(),
        );
    }
    Value::Object(described)
}

fn describe_card(card: &CardNote) -> Value {
    let mut described = json!({ "card_id": card.card_id, "state": card.state.as_str() });
    if let Some(click) = &card.last_click {
        described["last_click"] = json!({
            "verb": neutralise(&click.verb),
            "by": neutralise(&click.by),
            "aad": click.aad,
            "at": iso(click.at),
            "data": neutralise(&click.data),
        });
    }
    described
}

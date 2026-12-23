//! Listing and reading threads. Everything people and agents wrote is made neutral before an agent sees it.

use std::collections::HashMap;

use serde_json::{Value, json};
use switchboard_core::{
    service::ToolOutput,
    text::{cut_bytes, neutralise_json},
};

use super::{
    Caller,
    inputs::{ListThreads, ReadThread, clean_tags},
};
use crate::{
    attachments::file_name,
    cards::render::card_text,
    error::{Error, Result},
    moment::iso,
    platform::{Author, ImageRef, ThreadMessage},
    store::{
        channels::ChannelEntry,
        posts::Post,
        threads::{
            ThreadKey,
            index::{ThreadFilter, ThreadRow},
        },
    },
    switchboard::Switchboard,
};

const THREADS_PER_PAGE: i64 = 20;
const MESSAGES_PER_PAGE: usize = 30;
const MAX_MESSAGE_BYTES: usize = 20_000;
/// Pictures put into the sandbox at once.
const MAX_IMAGES: usize = 10;

impl Switchboard {
    pub(super) async fn list_threads(
        &self,
        caller: &Caller<'_>,
        input: ListThreads,
    ) -> Result<ToolOutput> {
        let channels: Vec<&ChannelEntry> = match input.channel_id.as_deref() {
            Some(id) => vec![caller.channel(id)?],
            None => caller.channels.iter().collect(),
        };
        let mut filter = ThreadFilter {
            channel_ids: channels.iter().map(|channel| channel.id.clone()).collect(),
            is_waiting: input.waiting,
            tags: clean_tags(&input.tags)?,
            text: input.text.filter(|text| !text.trim().is_empty()),
            ..ThreadFilter::default()
        };
        match input.registered.as_deref().map(str::trim) {
            None | Some("") => {}
            Some("anyone") => filter.is_registered = Some(true),
            Some("nobody") => filter.is_registered = Some(false),
            Some("me") => filter.agent_id = Some(caller.agent.id.clone()),
            Some(agent_id) => filter.agent_id = Some(agent_id.to_owned()),
        }
        let mut notes = Vec::new();
        for channel in &channels {
            match self.refresh_index(channel).await {
                Ok(true) => {}
                Ok(false) => notes.push(format!(
                    "Older threads of {} are not in the list yet; every call adds some, so call again if you need them.",
                    channel.place()
                )),
                Err(error) => notes.push(format!(
                    "Threads of {} may be missing or out of date: {}.",
                    channel.place(),
                    error.reason()
                )),
            }
        }
        let page = i64::from(input.page.max(1));
        let offset = (page - 1) * THREADS_PER_PAGE;
        let (rows, total) = self
            .store
            .threads(&filter, THREADS_PER_PAGE, offset)
            .await?;
        let mut threads = Vec::with_capacity(rows.len());
        for row in &rows {
            threads.push(self.shown_thread(&channels, row).await);
        }
        let mut list = json!({
            "threads": threads,
            "page": page,
            "pages": (total + THREADS_PER_PAGE - 1) / THREADS_PER_PAGE,
            "total": total,
        });
        if !notes.is_empty() {
            list["notes"] = notes.into();
        }
        Ok(ToolOutput::text(neutral(&list)))
    }

    async fn shown_thread(&self, channels: &[&ChannelEntry], row: &ThreadRow) -> Value {
        let mut shown = json!({
            "thread_id": row.key().to_string(),
            "channel": row.channel_name,
            "title": row.shown_title(),
            "registered": registrant(row),
            "last_activity": iso(row.last_activity),
            "waiting_since": row.waiting_since.map(iso),
        });
        if let Some(summary) = &row.summary {
            shown["summary"] = summary.as_str().into();
        }
        if !row.tags.is_empty() {
            shown["tags"] = row.tags.clone().into();
        }
        let channel = channels.iter().find(|channel| channel.id == row.channel_id);
        if let Some(channel) = channel {
            let url = self.message_url(channel, &row.key(), &row.root_id).await;
            shown["url"] = url.into();
        }
        shown
    }

    pub(super) async fn read_thread(
        &self,
        caller: &Caller<'_>,
        input: ReadThread,
    ) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        let (page, file_ids) = self.page_of(channel, &thread, input).await?;
        Ok(ToolOutput {
            file_ids,
            ..ToolOutput::text(page)
        })
    }

    /// A page of a thread as text, with the files of its pictures when they were asked for.
    pub(super) async fn page_of(
        &self,
        channel: &ChannelEntry,
        thread: &ThreadKey,
        input: ReadThread,
    ) -> Result<(String, Vec<String>)> {
        let read = self
            .platform
            .read_thread(
                &channel.address(),
                &thread.root_id,
                input.before.as_deref().map(str::trim),
                MESSAGES_PER_PAGE,
            )
            .await;
        let Some(read) = self.noticing_denial(channel, read).await? else {
            return Err(no_thread(thread));
        };
        let posts = self.store.posts(thread).await?;
        let posts: HashMap<&str, &Post> = posts
            .iter()
            .map(|post| (post.message_id.as_str(), post))
            .collect();
        let row = self.store.thread(thread).await?;
        let mut page = json!({
            "thread_id": thread.to_string(),
            "title": row.as_ref().map(|row| row.shown_title()),
            "registered": row.as_ref().map(registrant),
            "messages": read
                .messages
                .iter()
                .map(|message| shown_message(message, posts.get(message.message_id.as_str()).copied()))
                .collect::<Vec<_>>(),
        });
        let first = read.messages.first().filter(|_| read.has_earlier);
        if let Some(first) = first {
            page["earlier_messages_before"] = first.message_id.as_str().into();
        }
        let mut file_ids = Vec::new();
        if input.with_images {
            let (stored, notes) = self.take_images(channel, &read.messages).await;
            file_ids = stored;
            if !notes.is_empty() {
                page["notes"] = notes.into();
            }
        }
        Ok((neutral(&page), file_ids))
    }

    async fn take_images(
        &self,
        channel: &ChannelEntry,
        messages: &[ThreadMessage],
    ) -> (Vec<String>, Vec<String>) {
        // the latest ones first: they are what is talked about
        let images: Vec<&ImageRef> = messages
            .iter()
            .rev()
            .flat_map(|message| &message.images)
            .collect();
        let (mut file_ids, mut notes) = (Vec::new(), Vec::new());
        if images.len() > MAX_IMAGES {
            notes.push(format!(
                "Only the latest {MAX_IMAGES} of {} pictures are in your sandbox.",
                images.len()
            ));
        }
        for image in images.into_iter().take(MAX_IMAGES) {
            match self.take_image(channel, image).await {
                Ok(file_id) => file_ids.push(file_id),
                Err(reason) => notes.push(format!("{}: {reason}", image.name)),
            }
        }
        (file_ids, notes)
    }

    async fn take_image(&self, channel: &ChannelEntry, image: &ImageRef) -> Result<String> {
        let max_bytes = self.config.attachment_max_bytes;
        let fetched = self
            .platform
            .fetch_image(&channel.address(), image, max_bytes)
            .await;
        let fetched = self.noticing_denial(channel, fetched).await?;
        // whatever the platform says about it, only an image is stored as one
        self.store_file(&file_name(&image.name), "image/png", fetched.data)
            .await
            .map_err(Error::refused)
    }

    /// Refuses a thread the channel does not have. One the index does not know is looked up.
    pub(super) async fn check_thread(
        &self,
        channel: &ChannelEntry,
        thread: &ThreadKey,
    ) -> Result<()> {
        if self.store.thread(thread).await?.is_some() {
            return Ok(());
        }
        let read = self
            .platform
            .read_thread(&channel.address(), &thread.root_id, None, 1)
            .await;
        let found = self.noticing_denial(channel, read).await?;
        let last = found.and_then(|mut found| found.messages.pop());
        let last = last.ok_or_else(|| no_thread(thread))?;
        Ok(self.store.index_thread(thread, "", last.at).await?)
    }
}

fn no_thread(thread: &ThreadKey) -> Error {
    Error::refused(format!(
        "there is no thread {thread} any more, or there never was"
    ))
}

fn neutral(value: &Value) -> String {
    format!("{:#}", neutralise_json(value))
}

fn registrant(row: &ThreadRow) -> Value {
    match &row.agent_id {
        Some(agent_id) => json!({ "agent_id": agent_id, "name": row.agent_name }),
        None => Value::Null,
    }
}

fn shown_message(message: &ThreadMessage, post: Option<&Post>) -> Value {
    let agent = post.and_then(|post| Some((post.agent_id.as_ref()?, post.agent_name.as_ref()?)));
    let from = match (agent, &message.author) {
        (Some((agent_id, name)), _) => json!({ "agent_id": agent_id, "name": name }),
        (
            None,
            Author::Person {
                name,
                aad_object_id,
            },
        ) => {
            json!({ "person": aad_object_id, "name": name })
        }
        (None, Author::App { name }) => json!({ "app": name }),
    };
    let mut shown = json!({
        "message_id": message.message_id,
        "at": iso(message.at),
        "from": from,
    });
    if let Some(subject) = &message.subject {
        shown["subject"] = subject.as_str().into();
    }
    if !message.text.is_empty() {
        let text = cut_bytes(&message.text, MAX_MESSAGE_BYTES);
        shown["text"] = if text.len() < message.text.len() {
            format!("{text}… (the message goes on)").into()
        } else {
            text.into()
        };
    }
    let cards: Vec<String> = message.cards.iter().map(card_text).collect();
    if !cards.is_empty() {
        shown["cards"] = cards.into();
    }
    let images: Vec<&str> = message
        .images
        .iter()
        .map(|image| image.name.as_str())
        .collect();
    if !images.is_empty() {
        shown["images"] = images.into();
    }
    if !message.files.is_empty() {
        shown["files_in_sharepoint"] = message.files.clone().into();
    }
    shown
}

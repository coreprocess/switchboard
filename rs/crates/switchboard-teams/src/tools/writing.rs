//! Writing in threads: messages with pictures and mentions, new threads, cards, and reactions.

use serde_json::Value;
use switchboard_core::{
    Error as CoreError,
    service::ToolOutput,
    text::{quoted, texts_in},
};

use super::{
    Caller,
    inputs::{
        Draft, OpenThread, PostCard, React, Reply, UpdateCard, description, message_id, reaction,
    },
};
use crate::{
    attachments::{file_name, picture},
    error::{Error, Result},
    platform::{Outbound, Picture, PlatformError},
    store::{
        channels::ChannelEntry,
        posts::PostKind,
        threads::{Taken, ThreadKey, index::Description},
    },
    switchboard::Switchboard,
    threads::topic_of,
};

pub(super) const NOW_REGISTERED: &str = " You are registered for this thread now.";

/// The right to write in a thread, and what it was like when the agent got it.
pub(super) struct Turn {
    /// The agent registered for it just now.
    pub is_new: bool,
    /// How many questions of people what it writes can answer.
    questions: i64,
}

/// A draft as Teams takes it.
struct Ready {
    parts: Vec<Outbound>,
    /// The pictures that show smaller than they are.
    smaller: Vec<String>,
}

/// How far posting a message of several parts came.
struct Posted {
    first_id: String,
    failure: Option<String>,
}

impl Switchboard {
    pub(super) async fn reply(&self, caller: &Caller<'_>, input: Reply) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        let draft = Draft::new(input.text, &input.mentions, input.pictures)?;
        // a picture that cannot be shown stops everything before anything is done
        let ready = self.make_ready(caller, &draft).await?;
        let turn = self.take_for_writing(caller, channel, &thread).await?;
        let first = ready.parts.first();
        let first = first.ok_or_else(|| Error::refused("text: nothing to post"))?;
        let agent_id = Some(caller.agent.id.as_str());
        let first_id = self
            .post(channel, &thread, first, PostKind::Message, agent_id)
            .await;
        let first_id = self.written(caller, &thread, &turn, first_id).await?;
        let posted = self
            .post_rest(caller, channel, &thread, &ready, first_id)
            .await;
        self.settle(&thread, &turn, input.more_follows).await;
        let url = self.message_url(channel, &thread, &posted.first_id).await;
        let notes = self.notes(caller, channel, &draft, &ready).await;
        Ok(outcome(
            format!(
                "Posted in {thread} as message {}.{}{}{notes}",
                posted.first_id,
                if turn.is_new { NOW_REGISTERED } else { "" },
                url.map(|url| format!(" Link: {url}")).unwrap_or_default(),
            ),
            posted.failure,
        ))
    }

    pub(super) async fn open(&self, caller: &Caller<'_>, input: OpenThread) -> Result<ToolOutput> {
        let channel = caller.channel_or_only(input.channel_id.as_deref())?;
        let about = description(input.title.as_deref(), input.summary, input.tags.as_deref())?;
        let draft = Draft::new(input.text, &input.mentions, input.pictures)?;
        let topic = topic_of(None, &draft.text, &[]);
        let ready = self.make_ready(caller, &draft).await?;
        let first = ready.parts.first();
        let first = first.ok_or_else(|| Error::refused("text: nothing to post"))?;
        let agent_id = Some(caller.agent.id.as_str());
        let thread = self
            .open_thread(channel, first, PostKind::Message, agent_id)
            .await?;
        let registered = self.take_opened(caller, &thread, &topic, &about).await;
        let (registered, failure) = match registered {
            Ok(()) => {
                let first_id = thread.root_id.clone();
                let posted = self
                    .post_rest(caller, channel, &thread, &ready, first_id)
                    .await;
                (NOW_REGISTERED, posted.failure)
            }
            // whoever has the thread now is the only one that writes there
            Err(error) => {
                let failure = match ready.parts.len() {
                    1 => not_registered(&error),
                    parts => format!(
                        "{} The text was split into {parts} messages, and only the first one was posted.",
                        not_registered(&error)
                    ),
                };
                ("", Some(failure))
            }
        };
        let url = self.message_url(channel, &thread, &thread.root_id).await;
        let notes = self.notes(caller, channel, &draft, &ready).await;
        Ok(outcome(
            format!(
                "Opened thread {thread}.{registered}{}{notes}",
                url.map(|url| format!(" Link: {url}")).unwrap_or_default(),
            ),
            failure,
        ))
    }

    /// Registers an agent for the thread it opened, and notes what the thread is about. The thread is in Teams already:
    /// after an error the agent has to know that.
    pub(super) async fn take_opened(
        &self,
        caller: &Caller<'_>,
        thread: &ThreadKey,
        topic: &str,
        about: &Description,
    ) -> Result<()> {
        self.persistently(async || {
            self.store.index_thread(thread, topic, self.now()).await?;
            self.take(caller, thread).await?;
            self.store
                .describe(thread, &caller.agent.id, about, None)
                .await?;
            Ok(())
        })
        .await
    }

    pub(super) async fn show_new_card(
        &self,
        caller: &Caller<'_>,
        input: PostCard,
    ) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        // a card that cannot be shown stops everything before anything is done
        let text = texts_in(&Value::Object(input.card.clone()));
        let card = self.new_card(input.card)?;
        let card_id = card.card_id.clone();
        let turn = self.take_for_writing(caller, channel, &thread).await?;
        let posted = self
            .post_card(channel, &thread, &caller.agent.id, card)
            .await;
        let can_be_changed = self.written(caller, &thread, &turn, posted).await?;
        self.settle(&thread, &turn, false).await;
        let reach = self.reach_note(caller, channel, &text, &[]).await;
        Ok(ToolOutput::text(format!(
            "Posted card {card_id} in {thread}.{} The first click on it comes to you as a message.{}{reach}",
            if turn.is_new { NOW_REGISTERED } else { "" },
            if can_be_changed {
                ""
            } else {
                " Switchboard could not note which message shows it, so the card cannot be updated."
            },
        )))
    }

    pub(super) async fn change_card(
        &self,
        caller: &Caller<'_>,
        input: UpdateCard,
    ) -> Result<ToolOutput> {
        let card_id = input.card_id.trim();
        let card = self.store.card(card_id).await?;
        let card = card.ok_or_else(|| Error::refused(format!("there is no card '{card_id}'")))?;
        let thread = card.thread();
        let channel = caller.channel(&thread.channel_id)?;
        let text = texts_in(&Value::Object(input.card.clone()));
        let ready = self.card_instead_of(card.card_id.clone(), input.card)?;
        let turn = self.take_for_writing(caller, channel, &thread).await?;
        let updated = self.update_card(channel, &caller.agent.id, &ready).await;
        self.written(caller, &thread, &turn, updated).await?;
        self.settle(&thread, &turn, false).await;
        let reach = self.reach_note(caller, channel, &text, &[]).await;
        Ok(ToolOutput::text(format!(
            "Card {} is updated and takes a click again.{}{reach}",
            card.card_id,
            if turn.is_new { NOW_REGISTERED } else { "" },
        )))
    }

    /// Only the registered agent writes in a thread; a free one is taken.
    pub(super) async fn take_for_writing(
        &self,
        caller: &Caller<'_>,
        channel: &ChannelEntry,
        thread: &ThreadKey,
    ) -> Result<Turn> {
        self.check_thread(channel, thread).await?;
        let is_new = self.take(caller, thread).await?;
        let row = self.store.thread(thread).await?;
        Ok(Turn {
            is_new,
            questions: row.map_or(0, |row| row.questions),
        })
    }

    /// Registers the agent; `false` when it was registered before.
    async fn take(&self, caller: &Caller<'_>, thread: &ThreadKey) -> Result<bool> {
        match self.store.register(thread, &caller.agent.id).await? {
            Taken::Now => Ok(true),
            Taken::Before => Ok(false),
            Taken::ByOther { agent_id, name } => Err(held_by(&agent_id, &name)),
            Taken::NotAllowed => Err(Error::refused(
                "your crew does not have this channel any more",
            )),
        }
    }

    /// What came of writing in a thread. One that was deleted in Teams is forgotten here, too. An agent that took the
    /// thread for something that was refused does not keep it. Where nobody can tell whether the message was posted, it
    /// does, and has to know that.
    pub(super) async fn written<T>(
        &self,
        caller: &Caller<'_>,
        thread: &ThreadKey,
        turn: &Turn,
        done: Result<T>,
    ) -> Result<T> {
        match done {
            Err(Error::Platform(PlatformError::MessageGone)) => {
                let root_id = [thread.root_id.clone()];
                self.store
                    .forget_threads(&thread.channel_id, &root_id)
                    .await?;
                Err(Error::refused("this thread was deleted in Teams"))
            }
            Err(error @ (Error::Platform(PlatformError::Rejected(_)) | Error::Refused(_)))
                if turn.is_new =>
            {
                self.store.release(thread, &caller.agent.id).await?;
                Err(error)
            }
            Err(error @ Error::Platform(_)) if turn.is_new => Err(Error::refused(format!(
                "{}.{NOW_REGISTERED}",
                error.reason()
            ))),
            done => done,
        }
    }

    /// The people in the thread have their answer, or an interim one. The message is in Teams already, so nothing here
    /// may fail the call.
    pub(super) async fn settle(&self, thread: &ThreadKey, turn: &Turn, goes_on: bool) {
        let settled = self
            .store
            .answered(thread, turn.questions, self.now(), goes_on)
            .await;
        if let Err(error) = settled {
            let channel_id = &thread.channel_id;
            tracing::warn!(%error, channel_id, "a thread was not noted as answered");
        }
    }

    /// Adds a reaction to a message, or takes the agent's away. It is no message: it registers nobody and answers
    /// nothing.
    pub(super) async fn react(&self, caller: &Caller<'_>, input: React) -> Result<ToolOutput> {
        let (thread, channel) = caller.thread(&input.thread_id)?;
        let message_id = message_id(&input.message_id)?;
        let reaction = reaction(&input.reaction)?;
        self.check_thread(channel, &thread).await?;
        let row = self.store.thread(&thread).await?;
        let holder = row.and_then(|row| Some((row.agent_id?, row.agent_name?)));
        if let Some((agent_id, name)) = holder
            && agent_id != caller.agent.id
        {
            return Err(held_by(&agent_id, &name));
        }
        let address = channel.address();
        let done = self
            .platform
            .react(
                &address,
                &thread.root_id,
                message_id,
                reaction,
                input.remove,
            )
            .await;
        match done {
            Ok(()) => {}
            Err(PlatformError::MessageGone) => {
                return Err(Error::refused(format!(
                    "there is no message {message_id} in {thread} any more, or there never was"
                )));
            }
            Err(PlatformError::Rejected(reason)) => {
                return Err(Error::refused(format!(
                    "{reason}; Teams may not know the reaction '{reaction}'"
                )));
            }
            Err(error) => return Err(error.into()),
        }
        Ok(ToolOutput::text(if input.remove {
            format!("Took {reaction} off message {message_id}.")
        } else {
            format!("Added {reaction} to message {message_id}.")
        }))
    }

    /// Reads the pictures and splits the text into messages. Pictures and mentions come with the last one.
    async fn make_ready(&self, caller: &Caller<'_>, draft: &Draft) -> Result<Ready> {
        let mut pictures = Vec::new();
        let mut smaller = Vec::new();
        for path in &draft.pictures {
            let (picture, is_smaller) = self.read_picture(caller, path).await?;
            smaller.extend(is_smaller.then(|| picture.name.clone()));
            pictures.push(picture);
        }
        let mut parts: Vec<Outbound> = self
            .platform
            .split_text(draft.text.trim())
            .into_iter()
            .map(Outbound::text)
            .collect();
        if parts.is_empty() {
            parts.push(Outbound::text(""));
        }
        if let Some(Outbound::Text {
            mentions,
            pictures: shown,
            ..
        }) = parts.last_mut()
        {
            mentions.clone_from(&draft.mentions);
            *shown = pictures;
        }
        Ok(Ready { parts, smaller })
    }

    /// A picture as the message shows it, and whether it had to be made smaller.
    async fn read_picture(&self, caller: &Caller<'_>, path: &str) -> Result<(Picture, bool)> {
        let read = caller
            .sandbox
            .read(path, self.config.attachment_max_bytes)
            .await;
        let data = read.map_err(|error| match error {
            CoreError::Internal(_) => error.into(),
            error => Error::refused(format!("pictures: {path}: {error}")),
        })?;
        let name = file_name(path.rsplit('/').next().unwrap_or_default());
        let limits = self.platform.picture_limits();
        let shown = tokio::task::spawn_blocking(move || {
            let shown = picture(&name, data.clone(), limits);
            shown.map(|shown| {
                let is_smaller = shown.data != data;
                (shown, is_smaller)
            })
        });
        let shown = shown.await.map_err(CoreError::internal)?;
        shown.ok_or_else(|| {
            Error::refused(format!(
                "pictures: {path} is no picture Teams can show{}",
                self.artifact_hint(
                    "; put the file into an artifact and write its address into the text"
                )
            ))
        })
    }

    /// What the agent is told after its message was posted.
    async fn notes(
        &self,
        caller: &Caller<'_>,
        channel: &ChannelEntry,
        draft: &Draft,
        ready: &Ready,
    ) -> String {
        let mut notes = String::new();
        if !ready.smaller.is_empty() {
            notes = format!(
                " Made smaller to fit into the message: {}{}.",
                ready.smaller.join(", "),
                self.artifact_hint("; the originals can go into an artifact")
            );
        }
        notes.push_str(
            &self
                .reach_note(caller, channel, &draft.text, &draft.mentions)
                .await,
        );
        notes
    }

    /// The hint, where agents have artifacts.
    fn artifact_hint<'a>(&self, hint: &'a str) -> &'a str {
        if self.artifacts.is_some() { hint } else { "" }
    }

    /// Posts what follows the first part.
    async fn post_rest(
        &self,
        caller: &Caller<'_>,
        channel: &ChannelEntry,
        thread: &ThreadKey,
        ready: &Ready,
        first_id: String,
    ) -> Posted {
        let agent_id = Some(caller.agent.id.as_str());
        for (index, part) in ready.parts.iter().enumerate().skip(1) {
            let posted = self
                .post(channel, thread, part, PostKind::Message, agent_id)
                .await;
            if let Err(error) = posted {
                return Posted {
                    first_id,
                    failure: Some(format!(
                        "The text was split into {} messages, and only the first {index} were posted: {}. Post the \
                         rest again.",
                        ready.parts.len(),
                        error.reason()
                    )),
                };
            }
        }
        Posted {
            first_id,
            failure: None,
        }
    }
}

fn held_by(agent_id: &str, name: &str) -> Error {
    Error::refused(format!(
        "{} ({agent_id}) is registered for this thread, so only that agent can write there; send it a message, or ask \
         it to release the thread",
        quoted(name)
    ))
}

/// Why an agent has no right to write in the thread it opened.
pub(super) fn not_registered(error: &Error) -> String {
    format!("You are not registered for it: {}.", error.reason())
}

pub(super) fn outcome(done: String, failure: Option<String>) -> ToolOutput {
    match failure {
        None => ToolOutput::text(done),
        Some(failure) => ToolOutput::error(format!("{done} {failure}")),
    }
}

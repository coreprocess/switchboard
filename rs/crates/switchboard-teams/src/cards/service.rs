//! Showing and updating cards, and clicks: the first one wins and reaches one agent.

use serde_json::{Map, Value};
use switchboard_core::{
    id::{Kind, new_id},
    message::CardAction,
    space::Person,
};

use super::render::{
    ButtonId, CARD_DATA_KEY, button_name, new_version, prepare_agent_card, render,
};
use crate::{
    error::{Error, Result},
    header::Header,
    moment::iso,
    platform::{CardJson, ChannelRef, Outbound, PlatformError},
    store::{
        cards::{Card, CardState},
        channels::ChannelEntry,
        posts::PostKind,
        threads::ThreadKey,
    },
    switchboard::Switchboard,
    threads::Notice,
};

const UNKNOWN_CARD: &str = "This card is no longer known.";
const FOREIGN_CLICK: &str = "This click does not come from the card’s thread.";
const NOBODY_THERE: &str = "No agent is assigned to this channel any more.";
const NOT_REACHED: &str = "The agent could not be reached; please try again.";

/// How often a change is tried again because someone clicked or changed the card meanwhile.
const ATTEMPTS: usize = 5;

/// A click, with what the platform verified: who clicked, and where.
#[derive(Debug, Clone)]
pub struct CardClick {
    pub button: ButtonId,
    pub verb: String,
    /// The action's data with the input values.
    pub data: Map<String, Value>,
    pub by: Person,
    pub channel: ChannelRef,
    pub root_id: Option<String>,
    /// The activity that brought the click.
    pub activity: String,
}

impl CardClick {
    /// What the agent gets: the data without Switchboard's own, and the verb.
    fn action(&self) -> CardAction {
        let mut data = self.data.clone();
        data.shift_remove(CARD_DATA_KEY);
        if !self.verb.is_empty() && !data.contains_key("verb") {
            data.insert("verb".to_owned(), self.verb.clone().into());
        }
        CardAction {
            card_id: self.button.card_id.clone(),
            data: Value::Object(data),
        }
    }
}

/// An agent's card that was checked and whose buttons say which ones they are.
#[derive(Debug, Clone)]
pub struct ReadyCard {
    pub card_id: String,
    version: String,
    content: CardJson,
}

/// What the clicker sees at once.
#[derive(Debug, Clone, PartialEq)]
pub enum ClickAnswer {
    Card(CardJson),
    Message(String),
}

impl ClickAnswer {
    pub fn message(text: impl Into<String>) -> Self {
        Self::Message(text.into())
    }
}

impl Switchboard {
    pub fn new_card(&self, json: CardJson) -> Result<ReadyCard> {
        self.card_instead_of(new_id(Kind::Card), json)
    }

    /// One that replaces the card with this ID.
    pub fn card_instead_of(&self, card_id: String, json: CardJson) -> Result<ReadyCard> {
        let version = new_version();
        let content = prepare_agent_card(json, &card_id, &version).map_err(Error::Refused)?;
        self.platform.check_card(&content).map_err(Error::Refused)?;
        Ok(ReadyCard {
            card_id,
            version,
            content,
        })
    }

    /// Posts an agent's card in a thread. `false` when it shows, but Switchboard could not note where, so that it cannot
    /// be changed any more.
    pub async fn post_card(
        &self,
        channel: &ChannelEntry,
        thread: &ThreadKey,
        agent_id: &str,
        card: ReadyCard,
    ) -> Result<bool> {
        let ReadyCard {
            card_id,
            version,
            content,
        } = card;
        // recorded first: someone may click as soon as it shows
        self.store
            .insert_card(&card_id, thread, agent_id, &version, &content)
            .await?;
        let content = Outbound::Card(content);
        let posted = self
            .post(channel, thread, &content, PostKind::Card, Some(agent_id))
            .await;
        let message_id = match posted {
            Ok(message_id) => message_id,
            Err(error) => {
                self.store.delete_card(&card_id).await?;
                return Err(error);
            }
        };
        let noted = self
            .persistently(async || Ok(self.store.set_card_message(&card_id, &message_id).await?))
            .await;
        match noted {
            Ok(card) => {
                // whoever clicked that early could not be shown to the others
                if card.is_some_and(|card| card.state == CardState::Locked) {
                    self.show_as_it_is(channel, &card_id);
                }
                Ok(true)
            }
            Err(error) => {
                tracing::warn!(%error, card_id, "the message of a card was not noted");
                Ok(false)
            }
        }
    }

    /// Replaces a card in place, which opens it for clicks again.
    pub async fn update_card(
        &self,
        channel: &ChannelEntry,
        agent_id: &str,
        ready: &ReadyCard,
    ) -> Result<()> {
        let gone = || Error::refused("the card is gone; post a new one with teams_post_card");
        for _ in 0..ATTEMPTS {
            let before = self.store.card(&ready.card_id).await?.ok_or_else(gone)?;
            if before.message_id.is_none() {
                return Err(Error::refused(
                    "Switchboard does not know which message shows the card, so it cannot be changed; post a new one",
                ));
            }
            if let Some(activity) = &before.locked_with
                && self.store.is_on_its_way(activity).await?
            {
                return Err(Error::refused(
                    "someone has just clicked the card, and the click is on its way to you; update the card when you \
                     have it",
                ));
            }
            let ReadyCard {
                version, content, ..
            } = ready;
            let replaced = self
                .store
                .replace_card(&before, agent_id, version, content)
                .await?;
            // clicked or changed since it was read: what counts then is that state, also if this change fails
            let Some(updated) = replaced else { continue };
            return match self.show_card(channel, &updated).await {
                Err(Error::Platform(PlatformError::MessageGone)) => {
                    self.store.delete_card(&updated.card_id).await?;
                    Err(gone())
                }
                Err(error) => {
                    // people still see the old card, so its old state has to count
                    self.store.restore_card(&before, updated.revision).await?;
                    Err(error)
                }
                Ok(()) => Ok(()),
            };
        }
        Err(Error::refused(
            "the card changed again and again; try again",
        ))
    }

    /// Shows the card's current state in its message.
    async fn show_card(&self, channel: &ChannelEntry, card: &Card) -> Result<()> {
        let Some(message_id) = &card.message_id else {
            return Ok(());
        };
        let content = Outbound::Card(render(card));
        Ok(self
            .platform
            .update(&channel.address(), &card.root_id, message_id, &content)
            .await?)
    }

    /// Brings the message in line with the card, in the background. What it shows is a help for people; what counts
    /// stands in the database.
    fn show_as_it_is(&self, channel: &ChannelEntry, card_id: &str) {
        let (channel, card_id) = (channel.clone(), card_id.to_owned());
        self.spawn(async move |sb| {
            if let Err(error) = sb.show_latest(&channel, &card_id).await {
                tracing::warn!(%error, card_id, "the state of a card is not shown");
            }
        });
    }

    /// Changes of a message can overtake each other, so it is shown again when the card changed meanwhile.
    async fn show_latest(&self, channel: &ChannelEntry, card_id: &str) -> Result<()> {
        let mut shown = None;
        while let Some(card) = self.store.card(card_id).await? {
            if shown == Some(card.revision) {
                break;
            }
            self.show_card(channel, &card).await?;
            shown = Some(card.revision);
        }
        Ok(())
    }

    /// The card of a click with its channel, or what the clicker is told instead.
    async fn clicked_card(
        &self,
        click: &CardClick,
    ) -> Result<std::result::Result<(Card, ChannelEntry), ClickAnswer>> {
        let Some(card) = self.store.card(&click.button.card_id).await? else {
            return Ok(Err(ClickAnswer::message(UNKNOWN_CARD)));
        };
        let channel = self.store.channel(&card.channel_id).await?;
        // only clicks in the card's own thread count, whatever card they name
        let from_here = |channel: &ChannelEntry| {
            channel.address() == click.channel && click.root_id.as_ref() == Some(&card.root_id)
        };
        Ok(match channel.filter(from_here) {
            Some(channel) => Ok((card, channel)),
            None => Err(ClickAnswer::message(FOREIGN_CLICK)),
        })
    }

    /// What the clicker sees when the click changes nothing: the card as it is.
    pub async fn card_as_it_is(&self, click: &CardClick) -> Result<ClickAnswer> {
        Ok(match self.clicked_card(click).await? {
            Ok((card, _)) => ClickAnswer::Card(render(&card)),
            Err(answer) => answer,
        })
    }

    /// The first click on the current content locks the card (conditional write) and reaches an agent once; every other
    /// click gets the card as it is. Handling the click of the same activity again goes on where it ended. After an error
    /// that passes the card stays locked, since the click is still to be delivered.
    pub async fn click_card(&self, click: &CardClick) -> Result<ClickAnswer> {
        let (card, channel) = match self.clicked_card(click).await? {
            Ok(found) => found,
            Err(answer) => return Ok(answer),
        };
        let locked = if card.locked_with.as_ref() == Some(&click.activity) {
            Some(card)
        } else if card.state == CardState::Open && card.version == click.button.version {
            let choice = button_name(&card.content, &click.button);
            self.store
                .lock_card(&card, &click.by, choice.as_deref(), &click.activity)
                .await?
        } else {
            None
        };
        let Some(locked) = locked else {
            return self.card_as_it_is(click).await;
        };
        // the clicker gets the locked card as the answer, everyone else sees it in the message
        self.show_as_it_is(&channel, &locked.card_id);
        let failed = match self.pass_on_click(&channel, &locked, click).await {
            Ok(true) => return Ok(ClickAnswer::Card(render(&locked))),
            Ok(false) => NOBODY_THERE,
            Err(error) if error.is_passing() => return Err(error),
            Err(error) => {
                tracing::warn!(%error, card_id = locked.card_id, "card click not delivered");
                NOT_REACHED
            }
        };
        self.take_back_click(click).await?;
        Ok(ClickAnswer::message(failed))
    }

    /// The click reaches nobody: if it locked the card, the card takes one again.
    pub async fn take_back_click(&self, click: &CardClick) -> Result<()> {
        let reopened = self
            .store
            .reopen_card(&click.button.card_id, &click.activity)
            .await?;
        if let Some(card) = reopened
            && let Some(channel) = self.store.channel(&card.channel_id).await?
        {
            self.show_as_it_is(&channel, &card.card_id);
        }
        Ok(())
    }

    /// The agent that is registered for the thread gets the click, else the one whose card it is, else the one that
    /// has the channel. `false` when the channel has no agent.
    async fn pass_on_click(
        &self,
        channel: &ChannelEntry,
        card: &Card,
        click: &CardClick,
    ) -> Result<bool> {
        let at = self.now();
        let thread = card.thread();
        let url = match &card.message_id {
            Some(message_id) => self.message_url(channel, &thread, message_id).await,
            None => None,
        };
        let header = Header::new()
            .with("from", &click.by.name)
            .with("person", &click.by.id)
            .with("card", &card.card_id)
            .with("at", &iso(at));
        self.notify(&Notice {
            channel,
            thread: &thread,
            person: &click.by,
            preferred: card.agent_id.as_deref(),
            at,
            header,
            url,
            text: "",
            file_ids: &[],
            card: Some(click.action()),
            card_content: Some(Value::Object(card.content.0.clone())),
            activity: &click.activity,
        })
        .await
    }
}

//! Agent cards and tool confirmations: showing, updating, the first click wins, closing when the session ends.

use serde_json::{Map, Value};
use switchboard_core::{
    content::ContentBlock,
    event::{Confirmation, EventBody, IncomingEvent, SessionEvent},
    id::random_token,
    text::neutralise_json,
};
use time::OffsetDateTime;

use super::render::{
    CHOICE_ALLOW, CHOICE_DENY, VERB_ALLOW, VERB_DENY, button_title, prepare_agent_card, render,
    summarise_input,
};
use crate::{
    conversations::Posting,
    error::{Error, Result},
    platform::{CardJson, ChannelRef, Outbound, PlatformError},
    store::{
        cards::{Card, CardKind, CardState, Lock},
        posts::PostKind,
        sessions::SessionEntry,
    },
    switchboard::Switchboard,
    text::{Person, card_header, denial},
};

const UNKNOWN_CARD: &str = "This card is no longer known.";
const FOREIGN_CLICK: &str = "This click does not come from the card’s channel.";
const NOT_REACHED: &str = "The agent could not be reached; please try again.";
/// Shown when a confirmation was given outside the chat platform, where nobody is named.
const DECIDED_ELSEWHERE: &str = "someone";

/// A click, with what the platform verified: who clicked, and where.
#[derive(Debug, Clone)]
pub struct CardClick {
    pub card_id: String,
    pub verb: String,
    /// The action's data with the input values.
    pub data: Map<String, Value>,
    pub by: Person,
    pub channel: ChannelRef,
    pub root_id: Option<String>,
}

impl CardClick {
    fn name(&self) -> &str {
        self.by.name.as_deref().unwrap_or("Someone")
    }

    fn lock(&self, choice: String, data: String, at: OffsetDateTime) -> Lock {
        Lock {
            by: self.name().to_owned(),
            aad: self.by.aad_object_id.clone(),
            choice,
            verb: self.verb.clone(),
            data,
            at,
        }
    }

    /// Only clicks in the card's own thread count, whatever card ID they name.
    fn comes_from(&self, card: &Card) -> bool {
        card.channel() == self.channel
            && self
                .root_id
                .as_ref()
                .is_none_or(|root_id| *root_id == card.root_id)
    }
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
    /// Shows the card's current state in its message.
    async fn refresh_card(&self, card: &Card) -> Result<()> {
        let Some(message_id) = &card.message_id else {
            return Ok(());
        };
        let content = Outbound::Card(render(card));
        Ok(self
            .platform
            .update(&card.channel(), &card.root_id, message_id, &content)
            .await?)
    }

    /// Posts a card that is recorded already and remembers the message that shows it.
    async fn post_card(&self, card: &Card) -> Result<()> {
        let posting = Posting {
            kind: PostKind::Card,
            session_id: Some(&card.session_id),
        };
        let content = Outbound::Card(render(card));
        let message_id = self
            .post_message(&card.channel(), &card.root_id, &content, posting)
            .await?;
        self.store
            .set_card_message(&card.card_id, &message_id)
            .await?;
        Ok(())
    }

    /// `show_card`: posts the card in the session's thread and returns its ID.
    pub async fn show_card(&self, entry: &SessionEntry, json: CardJson) -> Result<String> {
        let Some(root_id) = &entry.root_id else {
            return Err(Error::refused(
                "this session has no conversation yet; use convert_to_conversation first",
            ));
        };
        let card_id = format!("card_{}", random_token(16));
        let content = prepare_agent_card(json, &card_id).map_err(Error::Refused)?;
        let card = Card {
            content: Some(sqlx::types::Json(content)),
            ..self.new_card(card_id, CardKind::Agent, entry, root_id)
        };
        self.store.insert_card(&card).await?;
        self.post_card(&card).await?;
        Ok(card.card_id)
    }

    fn new_card(
        &self,
        card_id: String,
        kind: CardKind,
        entry: &SessionEntry,
        root_id: &str,
    ) -> Card {
        Card {
            card_id,
            kind,
            session_id: entry.session_id.clone(),
            team_id: entry.team_id.clone(),
            channel_id: entry.channel_id.clone(),
            root_id: root_id.to_owned(),
            message_id: None,
            revision: 1,
            state: CardState::Open,
            content: None,
            tool_use_id: None,
            tool_name: None,
            tool_input: None,
            locked_by: None,
            locked_choice: None,
            last_click_verb: None,
            last_click_by: None,
            last_click_aad: None,
            last_click_at: None,
            last_click_data: None,
            created_at: self.now(),
        }
    }

    /// `update_card`: replaces the card in place and unlocks it.
    pub async fn update_card(
        &self,
        entry: &SessionEntry,
        card_id: &str,
        json: CardJson,
    ) -> Result<()> {
        let content = prepare_agent_card(json, card_id).map_err(Error::Refused)?;
        let updated = self
            .store
            .replace_card(card_id, &entry.session_id, &content)
            .await?;
        let Some(card) = updated else {
            let known = self.store.card(card_id).await?;
            return Err(Error::refused(match known {
                None => format!("unknown card '{card_id}'"),
                Some(card)
                    if card.session_id != entry.session_id || card.kind != CardKind::Agent =>
                {
                    "this card belongs to another session".to_owned()
                }
                Some(_) => "card is closed".to_owned(),
            }));
        };
        match self.refresh_card(&card).await {
            Err(Error::Platform(PlatformError::MessageGone)) => {
                return Err(Error::refused("the card was deleted in Teams"));
            }
            refreshed => refreshed?,
        }
        self.touch(&card.channel_id, &card.root_id).await
    }

    /// The card as it is now, for a click that came too late.
    async fn current_card(&self, card_id: &str) -> Result<ClickAnswer> {
        let card = self.store.card(card_id).await?;
        Ok(card.map_or_else(
            || ClickAnswer::message(UNKNOWN_CARD),
            |card| ClickAnswer::Card(render(&card)),
        ))
    }

    /// A click on an agent card. The first click locks the card (conditional write) and reaches the session once;
    /// every other click gets the card's current state.
    pub async fn click_card(&self, click: CardClick) -> Result<ClickAnswer> {
        let stored = self.store.card(&click.card_id).await?;
        let Some(card) = stored.filter(|card| card.kind == CardKind::Agent) else {
            return Ok(ClickAnswer::message(UNKNOWN_CARD));
        };
        if !click.comes_from(&card) {
            return Ok(ClickAnswer::message(FOREIGN_CLICK));
        }
        if card.state != CardState::Open {
            return Ok(ClickAnswer::Card(render(&card)));
        }
        let at = self.now();
        let data = format!("{:#}", neutralise_json(&Value::Object(click.data.clone())));
        let choice = card.content.as_ref().map_or_else(
            || click.verb.clone(),
            |json| button_title(json, &click.verb),
        );
        let lock = click.lock(choice, data, at);
        let text = format!(
            "{}\n{}",
            card_header(&card.card_id, &click.verb, &click.by, at),
            lock.data
        );
        let message = IncomingEvent::Message {
            content: vec![ContentBlock::text(text)],
        };
        self.decide(&card, &lock, message).await
    }

    /// A click on a confirmation card: the first decision is sent to the session as a tool confirmation.
    pub async fn click_confirmation(&self, click: CardClick) -> Result<ClickAnswer> {
        let stored = self.store.card(&click.card_id).await?;
        let Some(card) = stored.filter(|card| card.kind == CardKind::Confirmation) else {
            return Ok(ClickAnswer::message(UNKNOWN_CARD));
        };
        if !click.comes_from(&card) {
            return Ok(ClickAnswer::message(FOREIGN_CLICK));
        }
        let decision = match click.verb.as_str() {
            VERB_ALLOW => Confirmation::Allow,
            VERB_DENY => Confirmation::Deny,
            _ => return Ok(ClickAnswer::Card(render(&card))),
        };
        let Some(tool_use_id) = card
            .tool_use_id
            .clone()
            .filter(|_| card.state == CardState::Open)
        else {
            return Ok(ClickAnswer::Card(render(&card)));
        };
        let lock = click.lock(choice_of(decision).to_owned(), "{}".to_owned(), self.now());
        let confirmation = confirmation_event(tool_use_id, decision, &click.by);
        self.decide(&card, &lock, confirmation).await
    }

    /// Locks the card with the first click and tells the session; a click that did not reach it can be repeated. A
    /// decision the pod could not pass on (it died) is sent by the sweep.
    async fn decide(&self, card: &Card, lock: &Lock, event: IncomingEvent) -> Result<ClickAnswer> {
        self.touch(&card.channel_id, &card.root_id).await?;
        let Some(locked) = self.store.lock_card(card, lock).await? else {
            return self.current_card(&card.card_id).await;
        };
        let session = self.store.session_entry(&card.session_id).await?;
        let Some(session) = session.filter(SessionEntry::is_active) else {
            return Ok(ClickAnswer::Card(render(&locked)));
        };
        if let Err(error) = self.send_event(&session, event).await {
            tracing::warn!(%error, card_id = card.card_id, "card click not delivered");
            // the call does not wait any more: the turn was stopped, or someone decided elsewhere
            if card.kind == CardKind::Confirmation && error.session_took_nothing() {
                self.store
                    .unlock_card(&locked, card, CardState::Closed)
                    .await?;
                return self.current_card(&card.card_id).await;
            }
            self.store
                .unlock_card(&locked, card, CardState::Open)
                .await?;
            return Ok(ClickAnswer::message(NOT_REACHED));
        }
        self.decision_delivered(&card.card_id).await;
        Ok(ClickAnswer::Card(render(&locked)))
    }

    /// One that is not noted is sent again by the sweep, and the session refuses it.
    async fn decision_delivered(&self, card_id: &str) {
        if let Err(error) = self.store.set_decision_delivered(card_id).await {
            tracing::warn!(%error, card_id, "delivery of a decision not noted");
        }
    }

    /// Sends the decisions whose pod died between the click and the session. A session takes the decision about a
    /// call once, so one that did arrive changes nothing.
    pub async fn send_undelivered_decisions(&self) -> Result<()> {
        let before = self.now() - self.timing.lease;
        for card in self.store.undelivered_decisions(before).await? {
            if let Err(error) = self.send_decision(&card).await {
                tracing::warn!(%error, card_id = card.card_id, "decision not delivered");
            }
        }
        Ok(())
    }

    async fn send_decision(&self, card: &Card) -> Result<()> {
        let session = self.store.session_entry(&card.session_id).await?;
        let (Some(session), Some(tool_use_id)) = (session, card.tool_use_id.clone()) else {
            return Ok(());
        };
        let decision = match card.locked_choice.as_deref() {
            Some(CHOICE_ALLOW) => Confirmation::Allow,
            _ => Confirmation::Deny,
        };
        let by = Person {
            name: card.last_click_by.clone(),
            aad_object_id: card.last_click_aad.clone().unwrap_or_default(),
        };
        let event = confirmation_event(tool_use_id, decision, &by);
        match self.send_event(&session, event).await {
            Err(error) if !error.session_took_nothing() => return Err(error),
            _ => {}
        }
        self.decision_delivered(&card.card_id).await;
        Ok(())
    }

    /// A tool set to "always ask" waits for a person: posts the confirmation card, once per call.
    pub async fn ask_confirmation(&self, entry: &SessionEntry, event: &SessionEvent) -> Result<()> {
        let Some(root_id) = &entry.root_id else {
            return Ok(());
        };
        let (tool_name, input) = match &event.body {
            EventBody::AgentToolUse { name, input, .. } => (name.clone(), input),
            EventBody::AgentMcpToolUse {
                mcp_server_name,
                name,
                input,
                ..
            } => (format!("{mcp_server_name} / {name}"), input),
            _ => return Ok(()),
        };
        let card_id = confirmation_card_id(&event.id);
        let card = Card {
            tool_use_id: Some(event.id.clone()),
            tool_name: Some(tool_name),
            tool_input: Some(summarise_input(input)),
            ..self.new_card(card_id, CardKind::Confirmation, entry, root_id)
        };
        if self.store.insert_card(&card).await? {
            return self.post_card(&card).await;
        }
        // a card recorded before but never posted (the post failed, or its pod died) is posted now
        match self.store.card(&card.card_id).await? {
            Some(known) if known.message_id.is_none() => self.post_card(&known).await,
            _ => Ok(()),
        }
    }

    /// A confirmation reached the session, from Teams or from elsewhere; its card shows the decision.
    pub async fn confirmation_given(
        &self,
        tool_use_id: &str,
        decision: Confirmation,
    ) -> Result<()> {
        let card_id = confirmation_card_id(tool_use_id);
        let decided = self
            .store
            .decide_card(&card_id, choice_of(decision), DECIDED_ELSEWHERE)
            .await?;
        if let Some(card) = decided {
            self.refresh_quietly(&card).await;
        }
        Ok(())
    }

    /// The turn is over, so no call of it waits for a person any more (it was stopped, for example).
    pub async fn close_confirmations(&self, session_id: &str) -> Result<()> {
        for card in self.store.close_confirmations(session_id).await? {
            self.refresh_quietly(&card).await;
        }
        Ok(())
    }

    /// The session ended: its open cards close for good (decided confirmations keep their decision).
    pub async fn close_cards(&self, session_id: &str) -> Result<()> {
        for card in self.store.close_cards(session_id).await? {
            self.refresh_quietly(&card).await;
        }
        Ok(())
    }

    /// Shows a change nobody waits for; the card's state counts, not its looks.
    async fn refresh_quietly(&self, card: &Card) {
        match self.refresh_card(card).await {
            Ok(()) | Err(Error::Platform(PlatformError::MessageGone)) => {}
            Err(error) => tracing::warn!(%error, card_id = card.card_id, "card not updated"),
        }
    }
}

fn confirmation_event(tool_use_id: String, decision: Confirmation, by: &Person) -> IncomingEvent {
    IncomingEvent::ToolConfirmation {
        tool_use_id,
        result: decision,
        deny_message: (decision == Confirmation::Deny).then(|| denial(by)),
    }
}

fn confirmation_card_id(tool_use_id: &str) -> String {
    format!("conf_{tool_use_id}")
}

const fn choice_of(decision: Confirmation) -> &'static str {
    match decision {
        Confirmation::Allow => CHOICE_ALLOW,
        Confirmation::Deny => CHOICE_DENY,
    }
}

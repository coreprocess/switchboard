//! Addresses of artifacts in what people write to agents. Such an address works like an attached file: the crew that
//! gets the message may use the artifact as far as its sender can. Nothing here keeps a message from arriving.

use std::time::Duration;

use serde_json::Value;
use switchboard_core::{
    Result,
    agent::{Agent, Source},
    artifact::{Address, Outcome, Passed},
    id::{Kind, new_id},
    message::{CardAction, MessageArtifact, NewMessage},
    service::NewLead,
    space::Person,
    text::{texts_in, texts_of},
};
use switchboard_db::agents::By;

use crate::Engine;

/// People wait while their message is sent.
const TIME_LIMIT: Duration = Duration::from_secs(10);
/// Of one message; the others can be sent with another one.
const MOST: usize = 50;

struct Crew<'a> {
    id: &'a str,
    name: &'a str,
}

impl Engine {
    pub(crate) async fn start_crew(&self, mut new: NewLead) -> Result<Agent> {
        let sender = new.message.from.person().cloned();
        let addresses = self.addresses(&new.message);
        if let Some(sender) = sender
            && !addresses.is_empty()
        {
            let crew_id = new_id(Kind::Crew);
            let name = self.name_of(&new).await?;
            self.db.expect_crew(&crew_id).await?;
            let crew = Crew {
                id: &crew_id,
                name: &name,
            };
            new.message.artifacts = self.pass(&sender, &crew, addresses).await;
            return self.db.start_expected_crew(&crew_id, &new).await;
        }
        self.db.start_lead(&new).await
    }

    pub(crate) async fn deliver(&self, agent_id: &str, mut message: NewMessage) -> Result<String> {
        let addresses = self.addresses(&message);
        let sender = message.from.person().cloned();
        let is_known = match &message.delivery_key {
            Some(key) if !addresses.is_empty() => self.db.is_delivered(key).await?,
            _ => false,
        };
        if let Some(sender) = sender
            && !is_known
        {
            message.artifacts = self.pass_to(agent_id, &sender, addresses).await?;
        }
        self.db.send(agent_id, &message, By::Outside).await
    }

    /// Hands a click on a card of the agent's conversation to the agent. The first one counts, until the agent changes
    /// the card.
    pub async fn click_card(
        &self,
        agent_id: &str,
        action: CardAction,
        version: i32,
        by: &Person,
    ) -> Result<String> {
        let cards = self.db.cards(agent_id).await?;
        let shown = cards.into_iter().find(|card| {
            card.id == action.card_id && card.version == version && card.answered_by.is_none()
        });
        // a click that does not count passes nothing on
        let addresses = shown.map_or_else(Vec::new, |card| self.entered(&action, &card.content));
        let artifacts = self.pass_to(agent_id, by, addresses).await?;
        self.db
            .click_card(agent_id, action, version, by, artifacts)
            .await
    }

    fn addresses(&self, message: &NewMessage) -> Vec<Address> {
        match (&message.card, &message.card_content) {
            (Some(action), Some(content)) => self.entered(action, content),
            _ => self.addresses_in(&without_quotes(&message.text)),
        }
    }

    /// The addresses in what a person entered on a card. Those that stand on the card itself, also in the data of its
    /// buttons and the values its inputs begin with, are the agent's and give it nothing.
    fn entered(&self, action: &CardAction, content: &Value) -> Vec<Address> {
        let mut texts = texts_in(content);
        // an input of one line drops the line breaks in the value it begins with, and sends what is left
        for text in texts_of(content) {
            texts.push('\n');
            texts.extend(text.split_whitespace());
        }
        let shown = self.addresses_in(&texts);
        let is_shown = |address: &Address| {
            let mut shown = shown.iter();
            shown.any(|own| own.id == address.id && own.right >= address.right)
        };
        let mut addresses = self.addresses_in(&texts_in(&action.data));
        addresses.retain(|address| !is_shown(address));
        addresses
    }

    fn addresses_in(&self, text: &str) -> Vec<Address> {
        let artifacts = self.artifacts.as_deref();
        artifacts.map_or_else(Vec::new, |artifacts| artifacts.addresses(text))
    }

    async fn pass_to(
        &self,
        agent_id: &str,
        sender: &Person,
        addresses: Vec<Address>,
    ) -> Result<Vec<MessageArtifact>> {
        if addresses.is_empty() {
            return Ok(Vec::new());
        }
        // that somebody is missing is said by what comes next
        let Some(agent) = self.db.agent(agent_id).await? else {
            return Ok(Vec::new());
        };
        let Some(crew) = self.db.crew(&agent.crew_id).await? else {
            return Ok(Vec::new());
        };
        let lead = self.db.agent(&crew.lead_id).await?;
        let crew = Crew {
            id: &crew.id,
            name: lead.as_ref().map_or(&crew.id, |lead| &lead.name),
        };
        Ok(self.pass(sender, &crew, addresses).await)
    }

    async fn pass(
        &self,
        sender: &Person,
        crew: &Crew<'_>,
        mut addresses: Vec<Address>,
    ) -> Vec<MessageArtifact> {
        let Some(artifacts) = &self.artifacts else {
            return Vec::new();
        };
        let beyond = addresses.split_off(addresses.len().min(MOST));
        let passing = artifacts.pass(sender, crew.id, crew.name, &addresses);
        let reason = match tokio::time::timeout(TIME_LIMIT, passing).await {
            Ok(Ok(passed)) => {
                let passed = passed.into_iter().map(MessageArtifact::from);
                return passed.chain(not_passed(beyond)).collect();
            }
            Ok(Err(error)) => error.to_string(),
            Err(_) => "it took too long".to_owned(),
        };
        tracing::warn!(
            crew = crew.id,
            reason,
            "artifacts of a message were not passed on"
        );
        not_passed(addresses).chain(not_passed(beyond)).collect()
    }

    /// The name the crew's lead gets.
    async fn name_of(&self, new: &NewLead) -> Result<String> {
        if let Some(name) = &new.name {
            return Ok(name.clone());
        }
        let profession = match &new.source {
            Source::Profession { profession_id } => self.db.profession(profession_id).await?,
            Source::Caller | Source::Own => None,
        };
        Ok(profession.map_or_else(
            || "a new crew".to_owned(),
            |profession| profession.spec.name,
        ))
    }
}

/// What the sender wrote: a quote may be of the agent, whose addresses give it nothing.
fn without_quotes(text: &str) -> String {
    let lines = text.lines();
    let own = lines.filter(|line| !line.trim_start().starts_with('>'));
    own.collect::<Vec<_>>().join("\n")
}

fn not_passed(addresses: Vec<Address>) -> impl Iterator<Item = MessageArtifact> {
    addresses.into_iter().map(|address| {
        MessageArtifact::from(Passed {
            address,
            outcome: Outcome::Unavailable,
            given: None,
        })
    })
}

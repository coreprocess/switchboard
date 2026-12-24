//! Whether the people a message is for can open the artifacts it links to. The agent learns it with the result of
//! posting; what to do about it is up to the agent.

use std::time::Duration;

use switchboard_core::{
    artifact::{Actor, CrewActor, Outcome, Reach},
    text::quoted,
};

use super::Caller;
use crate::{platform::Mention, store::channels::ChannelEntry, switchboard::Switchboard};

/// The message is posted already; the agent does not wait long to learn more about it.
const TIME_LIMIT: Duration = Duration::from_secs(5);
/// As many as the service takes in one request.
const MOST: usize = 50;

/// Whom the message is for.
struct Readers<'a> {
    /// The Microsoft 365 group everyone in the channel belongs to; `None` when that cannot be said, as for private and
    /// shared channels.
    group_id: Option<String>,
    mentions: &'a [Mention],
    /// How many artifacts the message links to beyond those that are looked at.
    unchecked: usize,
}

impl Switchboard {
    /// What to add to the result of posting this text; empty when there is nothing to say.
    pub(super) async fn reach_note(
        &self,
        caller: &Caller<'_>,
        channel: &ChannelEntry,
        text: &str,
        mentions: &[Mention],
    ) -> String {
        let Some(artifacts) = &self.artifacts else {
            return String::new();
        };
        let addresses = artifacts.addresses(text).into_iter();
        let mut ids: Vec<String> = addresses.map(|address| address.id).collect();
        let beyond = ids.split_off(ids.len().min(MOST));
        if ids.is_empty() {
            return String::new();
        }
        let readers = Readers {
            group_id: self.group_of(channel).await,
            mentions,
            unchecked: beyond.len(),
        };
        let by = Actor::Crew(CrewActor {
            id: caller.agent.crew_id.clone(),
            name: caller.agent.name.clone(),
            started_by: None,
        });
        let people: Vec<String> = mentions.iter().map(|person| person.id.clone()).collect();
        let groups = readers.group_id.as_slice();
        let asked = artifacts.reach(&by, &ids, &people, groups);
        let reason = match tokio::time::timeout(TIME_LIMIT, asked).await {
            Ok(Ok(reached)) => return readers.note(&reached),
            Ok(Err(error)) => error.to_string(),
            Err(_) => "it took too long".to_owned(),
        };
        tracing::warn!(reason, "who can open artifacts of a message is not known");
        " Whether people can open the artifacts it links to could not be found out.".to_owned()
    }

    async fn group_of(&self, channel: &ChannelEntry) -> Option<String> {
        if !channel.is_listed {
            return None;
        }
        match self.store.team(&channel.team_id).await {
            Ok(team) => team?.group_id,
            Err(error) => {
                tracing::warn!(%error, "the team of a channel was not read");
                None
            }
        }
    }
}

impl Readers<'_> {
    fn note(&self, reached: &[Reach]) -> String {
        let mut notes: Vec<String> = reached.iter().filter_map(|one| self.about(one)).collect();
        if self.unchecked > 0 {
            notes.push(format!(
                "for {} more artifacts it links to this was not checked",
                self.unchecked
            ));
        }
        if notes.is_empty() && self.group_id.is_some() {
            return String::new();
        }
        if self.group_id.is_none() {
            notes.push(
                "whether everyone in this channel can open the artifacts cannot be checked"
                    .to_owned(),
            );
        }
        format!(" Note: {}.", notes.join("; "))
    }

    /// Who is known not to be able to open the artifact.
    fn about(&self, reach: &Reach) -> Option<String> {
        match reach.outcome {
            Outcome::Given => {}
            Outcome::Unavailable => {
                return Some(format!("who can open {} is not known", reach.id));
            }
            Outcome::NoAccess | Outcome::Ended | Outcome::Unknown => {
                return Some(format!("{} is no artifact your crew can open", reach.id));
            }
        }
        let people = self
            .mentions
            .iter()
            .filter(|person| reach.people_without_access.contains(&person.id))
            .map(|person| quoted(&person.name));
        let channel = (!reach.groups_without_access.is_empty())
            .then(|| "the channel's team as a whole".to_owned());
        let without: Vec<String> = channel.into_iter().chain(people).collect();
        let title = reach.title.as_deref().map(quoted).unwrap_or_default();
        (!without.is_empty()).then(|| {
            format!(
                "the artifact {title} ({}) is not shared with {}",
                reach.id,
                without.join(", ")
            )
        })
    }
}

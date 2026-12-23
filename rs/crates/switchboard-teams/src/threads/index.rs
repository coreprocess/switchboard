//! Keeps the index of a channel's threads in line with the platform. Activities bring most news at once; what they do
//! not bring (threads from before, messages the bot did not get) is read when agents list threads.

use std::time::Duration;

use switchboard_core::text::clip;
use time::OffsetDateTime;

use crate::{
    cards::render::card_text,
    error::{Error, Result},
    platform::{CardJson, PlatformError},
    store::{
        channels::{ChannelEntry, Rest},
        threads::ThreadKey,
    },
    switchboard::Switchboard,
    text::one_line,
};

const MAX_TOPIC_CHARS: usize = 100;
/// How much one look at a channel reads, in pages of the platform.
const MAX_PAGES: usize = 10;
/// The platform may show a message a little later than its time says.
const LATE_BY: Duration = Duration::from_secs(5 * 60);

/// How a thread begins: its subject, else its first words.
pub fn topic_of(subject: Option<&str>, text: &str, cards: &[CardJson]) -> String {
    let from_cards = cards.iter().map(card_text).collect::<Vec<_>>().join(" ");
    let candidates = [subject.unwrap_or_default(), text, &from_cards];
    candidates
        .iter()
        .map(|candidate| {
            let line = candidate
                .lines()
                .map(|line| one_line(&line.replace("**", ""), usize::MAX))
                .map(|line| line.trim_matches(['*', '#', '_', '>', ' ']).to_owned())
                .find(|line| !line.is_empty());
            clip(&line.unwrap_or_default(), MAX_TOPIC_CHARS)
        })
        .find(|topic| !topic.is_empty())
        .unwrap_or_default()
}

impl Switchboard {
    /// Reads the channel's threads, latest activity first: the news since the last time, then what is left of the older
    /// ones. `false` when some are left for the next time.
    pub async fn refresh_index(&self, channel: &ChannelEntry) -> Result<bool> {
        let began_at = OffsetDateTime::now_utc();
        let known_until = channel.indexed_at.map(|read_at| read_at - LATE_BY);
        let mut pages = MAX_PAGES;
        let next = self
            .read_threads(channel, None, known_until, &mut pages)
            .await?;
        let rest = match (next, channel.rest()) {
            // reaches down to where the older rest ends, so one is enough
            (Some(cursor), older) => Some(Rest {
                cursor,
                until: older.map_or(known_until, |older| older.until),
            }),
            (None, Some(older)) => {
                let read = self
                    .read_threads(channel, Some(older.cursor), older.until, &mut pages)
                    .await;
                match read {
                    Ok(next) => next.map(|cursor| Rest {
                        cursor,
                        until: older.until,
                    }),
                    Err(error) => {
                        // a place the platform does not know any more: from the start again, as if there were no index yet
                        if matches!(error, Error::Platform(PlatformError::Rejected(_))) {
                            self.store
                                .set_indexed(&channel.id, older.until, None)
                                .await?;
                        }
                        return Err(error);
                    }
                }
            }
            (None, None) => None,
        };
        self.store
            .set_indexed(&channel.id, Some(began_at), rest.as_ref())
            .await?;
        Ok(rest.is_none())
    }

    /// Reads on from a place, or from the latest thread, back to a moment, or to the first thread. Returns where to go on
    /// when the pages were not enough.
    async fn read_threads(
        &self,
        channel: &ChannelEntry,
        from: Option<String>,
        until: Option<OffsetDateTime>,
        pages: &mut usize,
    ) -> Result<Option<String>> {
        let mut cursor = from;
        while *pages > 0 {
            *pages -= 1;
            let read = self
                .platform
                .list_threads(&channel.address(), cursor.as_deref())
                .await;
            let page = self.noticing_denial(channel, read).await?;
            self.store.forget_threads(&channel.id, &page.gone).await?;
            for thread in &page.threads {
                let root = &thread.root;
                let topic = topic_of(root.subject.as_deref(), &root.text, &root.cards);
                let key = ThreadKey::new(&channel.id, &thread.root_id);
                self.store
                    .index_thread(&key, &topic, thread.last_activity)
                    .await?;
            }
            // a page can be without threads, which says nothing about its time
            let oldest = page.threads.last().map(|thread| thread.last_activity);
            let is_known = oldest
                .zip(until)
                .is_some_and(|(oldest, until)| oldest < until);
            cursor = page.cursor;
            if is_known || cursor.is_none() {
                return Ok(None);
            }
        }
        Ok(cursor)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_topic_is_the_subject_or_the_first_words() {
        assert_eq!(topic_of(Some("Outage"), "Hi", &[]), "Outage");
        assert_eq!(topic_of(None, "\n**Logs** are\nmissing", &[]), "Logs are");
        assert_eq!(topic_of(None, &"x".repeat(200), &[]).chars().count(), 100);
        let card =
            json!({"type": "AdaptiveCard", "body": [{"type": "TextBlock", "text": "Restart?"}]});
        let card = card.as_object().expect("an object").clone();
        assert_eq!(topic_of(None, "", &[card]), "Restart?");
        assert_eq!(topic_of(None, " ", &[]), "");
    }
}

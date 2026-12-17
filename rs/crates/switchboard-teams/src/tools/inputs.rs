//! The inputs of the tools, checked before anything is carried out: agents are untrusted.

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;

use crate::{
    error::{Error, Result},
    moment::parse_iso,
    platform::CardJson,
    store::conversations::Description,
};

/// At most this many characters per `notify_admins` message.
pub const ADMIN_MESSAGE_CHARS: usize = 2_000;
/// Leaves room for the note's sender line within one message.
const MESSAGE_CHARS: usize = 10_000;
const ID_CHARS: usize = 200;
const TITLE_CHARS: usize = 200;
const SUMMARY_CHARS: usize = 2_000;
const TAG_CHARS: usize = 100;
const TAGS: usize = 20;

#[derive(Debug, Deserialize)]
pub struct SendUpdate {
    pub text: String,
}

#[derive(Debug, Deserialize)]
pub struct ShowCard {
    pub card: CardJson,
}

#[derive(Debug, Deserialize)]
pub struct UpdateCard {
    pub card_id: String,
    pub card: CardJson,
}

#[derive(Debug, Deserialize)]
pub struct DescribeConversation {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
pub struct ListConversations {
    #[serde(default)]
    pub active_only: Option<bool>,
    activity_since: Option<String>,
    pub tags: Option<Vec<String>>,
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ReadConversation {
    pub conversation_id: String,
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct SendToConversation {
    pub conversation_id: String,
    pub message: String,
}

#[derive(Debug, Deserialize)]
pub struct StartNewConversation {
    pub message: String,
    pub briefing: Option<String>,
    #[serde(flatten)]
    pub description: DescribeConversation,
}

#[derive(Debug, Deserialize)]
pub struct ConvertToConversation {
    pub message: String,
    #[serde(flatten)]
    pub description: DescribeConversation,
}

#[derive(Debug, Deserialize)]
pub struct Wait {
    pub minutes: f64,
    pub conversation_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct NotifyAdmins {
    pub message: String,
}

fn invalid(what: &str) -> Error {
    Error::refused(format!("invalid input: {what}"))
}

pub fn parse<T: DeserializeOwned + Checked>(input: &Value) -> Result<T> {
    let parsed = T::deserialize(input).map_err(|error| invalid(&error.to_string()))?;
    parsed.check()?;
    Ok(parsed)
}

/// The rules a type alone does not express.
pub trait Checked {
    fn check(&self) -> Result<()>;
}

fn filled(name: &str, text: &str, max: usize) -> Result<()> {
    let length = text.chars().count();
    if (1..=max).contains(&length) {
        Ok(())
    } else {
        Err(invalid(&format!("{name}: 1 to {max} characters")))
    }
}

impl Checked for SendUpdate {
    fn check(&self) -> Result<()> {
        filled("text", &self.text, usize::MAX)
    }
}

impl Checked for ShowCard {
    fn check(&self) -> Result<()> {
        Ok(())
    }
}

impl Checked for UpdateCard {
    fn check(&self) -> Result<()> {
        filled("card_id", &self.card_id, ID_CHARS)
    }
}

impl Checked for DescribeConversation {
    fn check(&self) -> Result<()> {
        if let Some(title) = &self.title {
            filled("title", title, TITLE_CHARS)?;
        }
        if let Some(summary) = &self.summary
            && summary.chars().count() > SUMMARY_CHARS
        {
            return Err(invalid(&format!(
                "summary: at most {SUMMARY_CHARS} characters"
            )));
        }
        let tags = self.tags.as_deref().unwrap_or_default();
        if tags.len() > TAGS {
            return Err(invalid(&format!("tags: at most {TAGS}")));
        }
        tags.iter()
            .try_for_each(|tag| filled("tags", tag.trim(), TAG_CHARS))
    }
}

impl DescribeConversation {
    pub fn into_description(self) -> Description {
        let tags = self
            .tags
            .map(|tags| tags.iter().map(|tag| tag.trim().to_owned()).collect());
        Description {
            title: self.title,
            summary: self.summary,
            tags,
        }
    }
}

impl Checked for ListConversations {
    fn check(&self) -> Result<()> {
        self.active_since()?;
        for tag in self.tags.iter().flatten() {
            filled("tags", tag.trim(), usize::MAX)?;
        }
        Ok(())
    }
}

impl ListConversations {
    pub fn active_since(&self) -> Result<Option<OffsetDateTime>> {
        self.activity_since
            .as_deref()
            .map(|text| {
                parse_iso(text).ok_or_else(|| {
                    invalid("activity_since: an ISO 8601 time such as 2026-10-31T10:00:00Z")
                })
            })
            .transpose()
    }
}

impl Checked for ReadConversation {
    fn check(&self) -> Result<()> {
        filled("conversation_id", &self.conversation_id, ID_CHARS)
    }
}

impl Checked for SendToConversation {
    fn check(&self) -> Result<()> {
        filled("conversation_id", &self.conversation_id, ID_CHARS)?;
        filled("message", &self.message, MESSAGE_CHARS)
    }
}

impl Checked for StartNewConversation {
    fn check(&self) -> Result<()> {
        filled("message", &self.message, MESSAGE_CHARS)?;
        self.description.check()
    }
}

impl Checked for ConvertToConversation {
    fn check(&self) -> Result<()> {
        filled("message", &self.message, MESSAGE_CHARS)?;
        self.description.check()
    }
}

impl Checked for Wait {
    fn check(&self) -> Result<()> {
        // also refuses what is no number
        if self.minutes.is_finite() && self.minutes > 0.0 {
            return self
                .conversation_id
                .as_ref()
                .map_or(Ok(()), |id| filled("conversation_id", id, ID_CHARS));
        }
        Err(invalid("minutes: more than 0"))
    }
}

impl Checked for NotifyAdmins {
    fn check(&self) -> Result<()> {
        filled("message", &self.message, ADMIN_MESSAGE_CHARS)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn inputs_out_of_bounds_are_refused() {
        assert!(parse::<SendUpdate>(&json!({ "text": "" })).is_err());
        assert!(parse::<SendUpdate>(&json!({ "text": 1 })).is_err());
        assert!(parse::<SendUpdate>(&json!("text")).is_err());
        assert!(parse::<ShowCard>(&json!({ "card": "{}" })).is_err());
        assert!(parse::<Wait>(&json!({ "minutes": 0 })).is_err());
        assert!(parse::<Wait>(&json!({ "minutes": 2, "conversation_id": "1" })).is_ok());
        assert!(parse::<NotifyAdmins>(&json!({ "message": "x".repeat(2_001) })).is_err());
        assert!(parse::<DescribeConversation>(&json!({ "tags": [" "] })).is_err());
        assert!(parse::<DescribeConversation>(&json!({ "tags": vec!["a"; 21] })).is_err());
        assert!(parse::<ListConversations>(&json!({ "activity_since": "yesterday" })).is_err());
        assert!(
            parse::<StartNewConversation>(&json!({ "message": "Hi", "title": "x".repeat(201) }))
                .is_err()
        );
    }

    #[test]
    fn tags_are_trimmed() {
        let input: DescribeConversation = parse(&json!({ "tags": [" a ", "b"] })).expect("valid");
        assert_eq!(
            input.into_description().tags,
            Some(vec!["a".to_owned(), "b".to_owned()])
        );
    }
}

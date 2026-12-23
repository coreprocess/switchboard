//! Cards an agent places in its own conversation, where people see them in the web app.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp, space::Person};

const MAX_CARD_BYTES: usize = 100 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Card {
    pub id: String,
    pub agent_id: String,
    /// An Adaptive Card, as the agent wrote it.
    pub content: Value,
    /// Grows whenever the agent changes the card. A click names the version it was made on.
    pub version: i32,
    /// Who clicked last. The card takes no other click until the agent changes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered_by: Option<Person>,
    pub created_at: Timestamp,
}

/// A card is an Adaptive Card of a sensible size; what is on it is the agent's business.
pub fn check_card(content: &Value) -> Result<()> {
    if content.get("type").and_then(Value::as_str) != Some("AdaptiveCard") {
        return Err(Error::invalid(
            "card: a JSON object with \"type\": \"AdaptiveCard\"",
        ));
    }
    if content.to_string().len() > MAX_CARD_BYTES {
        return Err(Error::invalid(format!(
            "card: at most {} kB",
            MAX_CARD_BYTES / 1024
        )));
    }
    Ok(())
}

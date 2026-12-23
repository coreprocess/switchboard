//! Adaptive Cards in the agent's own conversation.

use serde::Deserialize;
use serde_json::{Value, json};
use switchboard_core::{card::check_card, model::ToolSpec};

use super::Said;
use crate::{
    crew::Member,
    tools::{ToolError, refused},
    transcript::storable_value,
};

pub(super) fn specs() -> Vec<ToolSpec> {
    let card = json!({"type": "object", "description": "An Adaptive Card: JSON with \"type\": \"AdaptiveCard\"."});
    vec![
        super::spec(
            "show_card",
            "Places an Adaptive Card in your conversation, where people see it in the web app. What someone chooses on it \
             comes to you as a message with the card's ID; the card then takes no other click until you change it.",
            json!({"card": card}),
            &["card"],
        ),
        super::spec(
            "update_card",
            "Replaces a card you placed, for example to show what was chosen. It takes a click again.",
            json!({"card_id": {"type": "string"}, "card": card}),
            &["card_id", "card"],
        ),
    ]
}

#[derive(Deserialize)]
pub(super) struct ShowInput {
    card: Value,
}

#[derive(Deserialize)]
pub(super) struct UpdateInput {
    card_id: String,
    card: Value,
}

/// Models also send the card as JSON text.
fn read_card(card: Value) -> Result<Value, ToolError> {
    let card = match card {
        Value::String(text) => serde_json::from_str(&text)
            .map_err(|error| refused(format!("The card is not JSON: {error}.")))?,
        card => card,
    };
    check_card(&card)?;
    Ok(storable_value(card))
}

impl Member {
    pub(super) async fn show_card(&self, input: ShowInput) -> Said {
        let card = read_card(input.card)?;
        let mut step = self.step().await?;
        let id = step.put_card(&card).await?;
        step.commit().await?;
        Ok(format!("The card {id} is in your conversation."))
    }

    pub(super) async fn update_card(&self, input: UpdateInput) -> Said {
        let card = read_card(input.card)?;
        let mut step = self.step().await?;
        step.update_card(input.card_id.trim(), &card).await?;
        step.commit().await?;
        Ok("The card was changed.".to_owned())
    }
}

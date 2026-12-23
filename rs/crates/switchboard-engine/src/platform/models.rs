//! `list_models`.

use std::fmt::Write as _;

use serde_json::json;
use switchboard_core::{
    model::{Price, ToolSpec},
    money::Usd,
    text::neutralise,
};

use super::Said;
use crate::{crew::Member, tools::refused};

pub(super) fn spec() -> ToolSpec {
    super::spec(
        "list_models",
        "Shows the models agents can run on, with the league and the strengths the administrators see in them, their \
         context and their list price.",
        json!({}),
        &[],
    )
}

impl Member {
    pub(super) async fn list_models(&self) -> Said {
        let engine = self.engine();
        let models = engine.models.list().await;
        let models =
            models.map_err(|error| refused(format!("The models cannot be looked up: {error}.")))?;
        let own = engine.db.setup(&self.id).await?.model.id;
        let notes = engine.db.model_notes().await?;
        let mut text = String::new();
        for model in models {
            let you = if model.id == own { " (yours)" } else { "" };
            let _ = write!(text, "- {}{you}: ", model.id);
            let note = notes.get(&model.id);
            if let Some(league) = note.and_then(|note| note.league) {
                let _ = write!(text, "league {league}; ");
            }
            let _ = write!(
                text,
                "context {} tokens; {}",
                model.context_window,
                describe_price(model.price.as_ref())
            );
            if let Some(strengths) = note.and_then(|note| note.strengths.as_deref()) {
                let _ = write!(text, "\n  {}", neutralise(strengths));
            }
            text.push('\n');
        }
        text.push_str("League 1 is the strongest.");
        Ok(text)
    }
}

fn describe_price(price: Option<&Price>) -> String {
    match price {
        Some(price) => format!(
            "${} in, ${} out per million tokens",
            dollars(price.input),
            dollars(price.output)
        ),
        None => "price unknown, so not for crews with a budget".to_owned(),
    }
}

fn dollars(amount: Usd) -> String {
    let cents = amount.micros() / 10_000;
    format!("{}.{:02}", cents / 100, cents % 100)
}

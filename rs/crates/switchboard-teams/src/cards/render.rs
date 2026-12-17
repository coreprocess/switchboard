//! What cards look like. An agent's Adaptive Card passes through unchanged, except that every `Action.Execute`
//! gets `switchboard_card: <card id>` in its data, so clicks reach Switchboard. Switchboard renders the locked and
//! closed states itself, and the card for tools set to "always ask".

use serde_json::{Value, json};
use switchboard_core::text::clip;

use crate::{
    platform::CardJson,
    store::cards::{Card, CardKind, CardState},
};

/// Adaptive Card versions Teams renders.
const SUPPORTED_VERSIONS: [&str; 6] = ["1.0", "1.1", "1.2", "1.3", "1.4", "1.5"];

/// Teams accepts about 28 KB per message; the card has to fit with its envelope.
const MAX_CARD_BYTES: usize = 25_000;
const MAX_NAME_CHARS: usize = 80;

pub const CARD_DATA_KEY: &str = "switchboard_card";
pub const CONFIRMATION_DATA_KEY: &str = "switchboard_confirmation";
pub const VERB_ALLOW: &str = "switchboard.allow";
pub const VERB_DENY: &str = "switchboard.deny";

pub const CHOICE_ALLOW: &str = "allow";
pub const CHOICE_DENY: &str = "deny";

const CLOSED_STATUS: &str = "Closed – the session ended";
const UNDECIDED_STATUS: &str = "Closed – no decision is needed any more";

/// Calls `visit` for every object, inner ones first. It may replace the object, or remove it with `None`.
fn transform(
    value: Value,
    visit: &mut impl FnMut(CardJson) -> Result<Option<CardJson>, String>,
) -> Result<Option<Value>, String> {
    match value {
        Value::Array(items) => {
            let mut kept = Vec::with_capacity(items.len());
            for item in items {
                kept.extend(transform(item, visit)?);
            }
            Ok(Some(Value::Array(kept)))
        }
        Value::Object(object) => {
            let mut children = CardJson::with_capacity(object.len());
            for (key, child) in object {
                if let Some(child) = transform(child, visit)? {
                    children.insert(key, child);
                }
            }
            Ok(visit(children)?.map(Value::Object))
        }
        plain => Ok(Some(plain)),
    }
}

/// Calls `visit` for every object, inner ones first.
fn for_each_object(value: &Value, visit: &mut impl FnMut(&CardJson)) {
    match value {
        Value::Array(items) => {
            for item in items {
                for_each_object(item, visit);
            }
        }
        Value::Object(object) => {
            for child in object.values() {
                for_each_object(child, visit);
            }
            visit(object);
        }
        _ => {}
    }
}

fn type_of(object: &CardJson) -> Option<&str> {
    object.get("type").and_then(Value::as_str)
}

/// Checks an agent's card and returns it with Switchboard's card ID in every `Action.Execute`; an error says what
/// the agent has to change.
pub fn prepare_agent_card(card: CardJson, card_id: &str) -> Result<CardJson, String> {
    if type_of(&card) != Some("AdaptiveCard") {
        return Err("card must be an object with \"type\": \"AdaptiveCard\"".to_owned());
    }
    let version = card.get("version").and_then(Value::as_str);
    if !version.is_some_and(|version| SUPPORTED_VERSIONS.contains(&version)) {
        return Err(format!(
            "card \"version\" must be one of {}",
            SUPPORTED_VERSIONS.join(", ")
        ));
    }
    let prepared = transform(Value::Object(card), &mut |mut object| {
        match type_of(&object) {
            Some("Action.Submit") => {
                return Err("Action.Submit is not supported, use Action.Execute".to_owned());
            }
            Some("Action.Execute") => {}
            _ => return Ok(Some(object)),
        }
        let data = object.entry("data").or_insert_with(|| json!({}));
        let Value::Object(data) = data else {
            return Err("the \"data\" of an Action.Execute must be an object".to_owned());
        };
        data.insert(CARD_DATA_KEY.to_owned(), card_id.into());
        Ok(Some(object))
    })?;
    let Some(Value::Object(prepared)) = prepared else {
        return Err("card must be an object".to_owned());
    };
    let bytes = Value::Object(prepared.clone()).to_string().len();
    if bytes > MAX_CARD_BYTES {
        return Err(format!(
            "card is {bytes} bytes; Teams allows at most {MAX_CARD_BYTES}"
        ));
    }
    Ok(prepared)
}

/// The title of the button that was clicked: the first `Action.Execute` with that verb.
pub fn button_title(card: &CardJson, verb: &str) -> String {
    let mut title = None;
    for_each_object(&Value::Object(card.clone()), &mut |object| {
        if title.is_none()
            && type_of(object) == Some("Action.Execute")
            && object.get("verb").and_then(Value::as_str) == Some(verb)
        {
            title = object
                .get("title")
                .and_then(Value::as_str)
                .map(str::to_owned);
        }
    });
    title.unwrap_or_else(|| verb.to_owned())
}

fn status_line(text: &str) -> Value {
    json!({ "type": "TextBlock", "text": text, "wrap": true, "isSubtle": true, "separator": true })
}

/// The card without its `Action.Execute` buttons (and action sets left empty), with a status line at the end.
fn without_buttons(card: &CardJson, status: &str) -> CardJson {
    let stripped = transform(Value::Object(card.clone()), &mut |mut object| {
        if type_of(&object) == Some("Action.Execute") {
            return Ok(None);
        }
        let no_actions = object
            .get("actions")
            .and_then(Value::as_array)
            .is_some_and(Vec::is_empty);
        if no_actions {
            if type_of(&object) == Some("ActionSet") {
                return Ok(None);
            }
            object.shift_remove("actions");
        }
        Ok(Some(object))
    });
    let mut stripped = match stripped {
        Ok(Some(Value::Object(stripped))) => stripped,
        _ => CardJson::new(),
    };
    let mut body = match stripped.shift_remove("body") {
        Some(Value::Array(body)) => body,
        _ => Vec::new(),
    };
    body.push(status_line(status));
    stripped.insert("body".to_owned(), Value::Array(body));
    stripped
}

fn locked_status(name: Option<&str>, choice: &str) -> String {
    format!(
        "⏳ {} chose \"{}\" – waiting for the agent",
        clip(name.unwrap_or("Someone"), MAX_NAME_CHARS),
        clip(choice, MAX_NAME_CHARS)
    )
}

/// A short, readable summary of a tool's input for the confirmation card.
pub fn summarise_input(input: &Value) -> String {
    clip(&format!("{input:#}"), 2_000)
}

fn confirmation(card: &Card) -> CardJson {
    let by = clip(
        card.locked_by.as_deref().unwrap_or("someone"),
        MAX_NAME_CHARS,
    );
    let status = match card.locked_choice.as_deref() {
        Some(CHOICE_ALLOW) => Some(format!("✅ Approved by {by}")),
        Some(CHOICE_DENY) => Some(format!("❌ Denied by {by}")),
        _ if card.state == CardState::Closed => Some(UNDECIDED_STATUS.to_owned()),
        _ => None,
    };
    let tool = clip(card.tool_name.as_deref().unwrap_or_default(), 200);
    let input = clip(card.tool_input.as_deref().unwrap_or_default(), 2_000);
    let mut body = vec![
        json!({
            "type": "TextBlock",
            "text": "The agent asks to use a tool",
            "weight": "Bolder",
            "size": "Medium",
            "wrap": true,
        }),
        json!({ "type": "FactSet", "facts": [{ "title": "Tool", "value": tool }] }),
        json!({ "type": "TextBlock", "text": input, "wrap": true, "fontType": "Monospace", "size": "Small" }),
    ];
    let open = status.is_none();
    body.extend(status.map(|status| status_line(&status)));
    let mut rendered = CardJson::from_iter([
        ("type".to_owned(), json!("AdaptiveCard")),
        (
            "$schema".to_owned(),
            json!("http://adaptivecards.io/schemas/adaptive-card.json"),
        ),
        ("version".to_owned(), json!("1.5")),
        ("body".to_owned(), Value::Array(body)),
    ]);
    if open {
        let data = json!({ CONFIRMATION_DATA_KEY: card.card_id });
        rendered.insert(
            "actions".to_owned(),
            json!([
                { "type": "Action.Execute", "title": "Approve", "verb": VERB_ALLOW, "style": "positive",
                  "data": data },
                { "type": "Action.Execute", "title": "Deny", "verb": VERB_DENY, "style": "destructive",
                  "data": data },
            ]),
        );
    }
    rendered
}

/// What the card shows now.
pub fn render(card: &Card) -> CardJson {
    if card.kind == CardKind::Confirmation {
        return confirmation(card);
    }
    let content = card
        .content
        .as_ref()
        .map(|content| content.0.clone())
        .unwrap_or_default();
    match card.state {
        CardState::Open => content,
        CardState::Locked => without_buttons(
            &content,
            &locked_status(
                card.locked_by.as_deref(),
                card.locked_choice.as_deref().unwrap_or_default(),
            ),
        ),
        CardState::Closed => without_buttons(&content, CLOSED_STATUS),
    }
}

/// The text a card shows (its text blocks and facts), for histories and summaries.
pub fn card_text(card: &CardJson) -> String {
    let mut lines = Vec::new();
    for_each_object(
        &Value::Object(card.clone()),
        &mut |object| match type_of(object) {
            Some("TextBlock") => {
                lines.extend(
                    object
                        .get("text")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                );
            }
            Some("FactSet") => {
                let facts = object.get("facts").and_then(Value::as_array);
                for fact in facts.into_iter().flatten().filter_map(Value::as_object) {
                    lines.push(format!(
                        "{}: {}",
                        shown(fact.get("title")),
                        shown(fact.get("value"))
                    ));
                }
            }
            _ => {}
        },
    );
    lines.join("\n")
}

fn shown(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(value: Value) -> CardJson {
        match value {
            Value::Object(object) => object,
            _ => panic!("not an object"),
        }
    }

    fn sample() -> CardJson {
        object(json!({
            "type": "AdaptiveCard",
            "version": "1.5",
            "body": [
                { "type": "TextBlock", "text": "Restart the service?" },
                { "type": "FactSet", "facts": [{ "title": "Service", "value": "web" }, { "title": "Pods", "value": 3 }] },
                { "type": "ActionSet", "actions": [
                    { "type": "Action.Execute", "title": "Yes", "verb": "restart", "data": { "service": "web" } },
                ] },
                { "type": "Container", "items": [], "selectAction": { "type": "Action.Execute", "verb": "open" } },
            ],
            "actions": [
                { "type": "Action.Execute", "title": "No", "verb": "cancel" },
                { "type": "Action.OpenUrl", "title": "Docs", "url": "https://example.com" },
            ],
        }))
    }

    #[test]
    fn every_execute_action_gets_the_card_id() {
        let prepared = prepare_agent_card(sample(), "card_1").expect("a valid card");
        let text = Value::Object(prepared.clone()).to_string();
        assert_eq!(text.matches("\"switchboard_card\":\"card_1\"").count(), 3);
        assert_eq!(
            prepared["body"][2]["actions"][0]["data"],
            json!({ "service": "web", "switchboard_card": "card_1" })
        );
        assert_eq!(prepared["actions"][1], sample()["actions"][1]);
    }

    #[test]
    fn cards_teams_cannot_show_are_refused() {
        let refused =
            |card: Value| prepare_agent_card(object(card), "card_1").expect_err("refused");
        assert!(refused(json!({ "type": "Card" })).contains("AdaptiveCard"));
        assert!(refused(json!({ "type": "AdaptiveCard", "version": "2.0" })).contains("version"));
        assert!(
            refused(json!({ "type": "AdaptiveCard", "version": "1.5",
                "actions": [{ "type": "Action.Submit" }] }))
            .contains("Action.Submit is not supported")
        );
        assert!(
            refused(json!({ "type": "AdaptiveCard", "version": "1.5",
                "actions": [{ "type": "Action.Execute", "data": "x" }] }))
            .contains("must be an object")
        );
        assert!(
            refused(json!({ "type": "AdaptiveCard", "version": "1.5",
                "body": [{ "type": "TextBlock", "text": "x".repeat(25_000) }] }))
            .contains("bytes; Teams allows at most 25000")
        );
    }

    #[test]
    fn a_locked_card_has_no_buttons_but_keeps_its_links() {
        let locked = without_buttons(&sample(), &locked_status(Some("Jane"), "Yes"));
        let text = Value::Object(locked.clone()).to_string();
        assert!(
            !text.contains("Action.Execute") && !text.contains("ActionSet"),
            "{text}"
        );
        assert_eq!(locked["actions"].as_array().map(Vec::len), Some(1));
        assert!(text.contains("⏳ Jane chose \\\"Yes\\\" – waiting for the agent"));
    }

    #[test]
    fn the_clicked_button_is_named_by_its_title() {
        assert_eq!(button_title(&sample(), "restart"), "Yes");
        assert_eq!(button_title(&sample(), "unknown"), "unknown");
    }

    #[test]
    fn card_text_has_text_blocks_and_facts() {
        assert_eq!(
            card_text(&sample()),
            "Restart the service?\nService: web\nPods: 3"
        );
    }
}

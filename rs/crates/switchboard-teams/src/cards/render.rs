//! What cards look like. An agent's Adaptive Card passes through unchanged, except that every `Action.Execute`
//! gets a `switchboard_card` in its data, so clicks reach Switchboard. Once a card is answered, its `Action.Execute`
//! buttons are disabled, and a line at the end says who chose what.

use serde_json::{Value, json};
use switchboard_core::{
    card::check_card,
    id::{Kind, is_id, random_token},
    text::clip,
};

use crate::{
    platform::CardJson,
    store::cards::{Card, CardState},
};

const MAX_NAME_CHARS: usize = 80;
const VERSION_CHARS: usize = 8;
pub const CARD_DATA_KEY: &str = "switchboard_card";
/// The first version of Adaptive Cards whose actions can be disabled.
const DISABLES_SINCE: &str = "1.5";

/// A name for the content of a card, never used again: also a content that people never saw, or no longer see, keeps its
/// own.
pub fn new_version() -> String {
    random_token(VERSION_CHARS)
}

/// What a button says about itself in `switchboard_card`: its card, which content of the card it belongs to, and which
/// button it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ButtonId {
    pub card_id: String,
    pub version: String,
    pub number: usize,
}

impl ButtonId {
    /// Reads what came with a click, which nobody vouches for.
    pub fn of_click(data: &CardJson) -> Option<Self> {
        let mut parts = data.get(CARD_DATA_KEY)?.as_str()?.split('.');
        let (Some(card_id), Some(version), Some(number), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        is_id(Kind::Card, card_id).then_some(())?;
        Some(Self {
            card_id: card_id.to_owned(),
            version: version.to_owned(),
            number: number.parse().ok()?,
        })
    }
}

impl std::fmt::Display for ButtonId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}.{}.{}",
            self.card_id, self.version, self.number
        )
    }
}

/// Whether this is the data of an action. It belongs to the agent: whatever it looks like, nothing in it is a part of the
/// card.
fn is_action_data(key: &str, type_name: Option<&str>) -> bool {
    key == "data" && type_name.is_some_and(|name| name.starts_with("Action."))
}

/// Calls `visit` for every part of the card, inner ones first. It may change the part.
fn transform(
    value: Value,
    visit: &mut impl FnMut(CardJson) -> Result<CardJson, String>,
) -> Result<Value, String> {
    match value {
        Value::Array(items) => {
            let items = items.into_iter().map(|item| transform(item, visit));
            Ok(Value::Array(items.collect::<Result<_, _>>()?))
        }
        Value::Object(object) => {
            let mut children = CardJson::with_capacity(object.len());
            let type_name = type_of(&object).map(str::to_owned);
            for (key, child) in object {
                let child = if is_action_data(&key, type_name.as_deref()) {
                    child
                } else {
                    transform(child, visit)?
                };
                children.insert(key, child);
            }
            Ok(Value::Object(visit(children)?))
        }
        plain => Ok(plain),
    }
}

/// Calls `visit` for every part of the card, inner ones first.
fn for_each_part(value: &Value, visit: &mut impl FnMut(&CardJson)) {
    match value {
        Value::Array(items) => {
            for item in items {
                for_each_part(item, visit);
            }
        }
        Value::Object(object) => {
            for (key, child) in object {
                if !is_action_data(key, type_of(object)) {
                    for_each_part(child, visit);
                }
            }
            visit(object);
        }
        _ => {}
    }
}

fn type_of(object: &CardJson) -> Option<&str> {
    object.get("type").and_then(Value::as_str)
}

/// Checks an agent's card and returns it with a `ButtonId` in every `Action.Execute`; an error says what the agent has
/// to change.
pub fn prepare_agent_card(
    card: CardJson,
    card_id: &str,
    version: &str,
) -> Result<CardJson, String> {
    let card = Value::Object(card);
    check_card(&card).map_err(|error| error.to_string())?;
    let mut buttons = 0;
    let prepared = transform(card, &mut |mut object| {
        match type_of(&object) {
            Some("Action.Submit") => {
                return Err("Action.Submit is not supported, use Action.Execute".to_owned());
            }
            Some("Action.Execute") => {}
            _ => return Ok(object),
        }
        let data = object.entry("data").or_insert_with(|| json!({}));
        let Value::Object(data) = data else {
            return Err("the \"data\" of an Action.Execute must be an object".to_owned());
        };
        let id = ButtonId {
            card_id: card_id.to_owned(),
            version: version.to_owned(),
            number: buttons,
        };
        buttons += 1;
        data.insert(CARD_DATA_KEY.to_owned(), id.to_string().into());
        Ok(object)
    })?;
    match prepared {
        Value::Object(prepared) => Ok(prepared),
        _ => Err("card must be an object".to_owned()),
    }
}

/// What the button is called: its title, else its verb. `None` when it has neither, or the card has no such button.
pub fn button_name(card: &CardJson, button: &ButtonId) -> Option<String> {
    let id = Value::from(button.to_string());
    let mut name = None;
    for_each_part(&Value::Object(card.clone()), &mut |part| {
        let its_id = part.get("data").and_then(|data| data.get(CARD_DATA_KEY));
        if type_of(part) == Some("Action.Execute") && its_id == Some(&id) {
            let text = |key: &str| part.get(key).and_then(Value::as_str);
            let texts = [text("title"), text("verb")];
            let found = texts.into_iter().flatten().find(|text| !text.is_empty());
            name = found.map(str::to_owned);
        }
    });
    name
}

fn status_line(text: &str) -> Value {
    json!({ "type": "TextBlock", "text": text, "wrap": true, "isSubtle": true, "separator": true })
}

/// The card with its `Action.Execute` buttons disabled and a status line at the end.
fn answered(card: &CardJson, status: &str) -> CardJson {
    let disabled = transform(Value::Object(card.clone()), &mut |mut object| {
        if type_of(&object) == Some("Action.Execute") {
            object.insert("isEnabled".to_owned(), false.into());
        }
        Ok(object)
    });
    let mut answered = match disabled {
        Ok(Value::Object(answered)) => answered,
        _ => CardJson::new(),
    };
    let version = answered.get("version").and_then(Value::as_str);
    if version.is_some_and(|version| version < DISABLES_SINCE) {
        answered.insert("version".to_owned(), DISABLES_SINCE.into());
    }
    let mut body = match answered.shift_remove("body") {
        Some(Value::Array(body)) => body,
        _ => Vec::new(),
    };
    body.push(status_line(status));
    answered.insert("body".to_owned(), Value::Array(body));
    answered
}

fn locked_status(name: Option<&str>, choice: Option<&str>) -> String {
    let name = clip(name.unwrap_or("Someone"), MAX_NAME_CHARS);
    match choice {
        Some(choice) => format!("✅ {name} chose \"{}\"", clip(choice, MAX_NAME_CHARS)),
        None => format!("✅ {name} answered"),
    }
}

/// What the card shows now.
pub fn render(card: &Card) -> CardJson {
    if card.state == CardState::Open {
        return card.content.0.clone();
    }
    let status = locked_status(
        card.locked_by.as_ref().map(|by| by.name.as_str()),
        card.locked_choice.as_deref(),
    );
    answered(&card.content, &status)
}

/// The text a card shows (its text blocks and facts), for reading and for titles.
pub fn card_text(card: &CardJson) -> String {
    let mut lines = Vec::new();
    for_each_part(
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

    const CARD: &str = "card_00000001";

    fn prepared(card: CardJson) -> Result<CardJson, String> {
        prepare_agent_card(card, CARD, "v1")
    }

    #[test]
    fn every_execute_action_says_which_one_it_is() {
        let prepared = prepared(sample()).expect("a valid card");
        assert_eq!(
            prepared["body"][2]["actions"][0]["data"],
            json!({ "service": "web", "switchboard_card": "card_00000001.v1.0" })
        );
        let open = &prepared["body"][3]["selectAction"]["data"];
        assert_eq!(*open, json!({ "switchboard_card": "card_00000001.v1.1" }));
        let no = &prepared["actions"][0]["data"];
        assert_eq!(*no, json!({ "switchboard_card": "card_00000001.v1.2" }));
        assert_eq!(prepared["actions"][1], sample()["actions"][1]);
    }

    #[test]
    fn the_id_of_a_button_is_read_only_as_it_was_written() {
        let read = |id: Value| ButtonId::of_click(&object(json!({ "switchboard_card": id })));
        let id = read("card_00000001.v1.2".into()).expect("an ID");
        assert_eq!((id.version.as_str(), id.number), ("v1", 2));
        assert_eq!(id.to_string(), "card_00000001.v1.2");
        for wrong in [
            "card_00000001",
            "card_00000001.v1",
            "card_00000001.v1.x",
            "card_00000001.v1.2.3",
            "../x.v1.2",
        ] {
            assert_eq!(read(wrong.into()), None, "{wrong}");
        }
        assert_eq!(read(json!(5)), None);
    }

    #[test]
    fn what_the_agent_puts_into_a_button_is_no_part_of_the_card() {
        let order = json!({ "type": "Action.Submit", "steps": [{ "type": "Action.Execute", "title": "x" }],
            "actions": [], "note": { "type": "TextBlock", "text": "hidden" } });
        let card = object(json!({
            "type": "AdaptiveCard", "version": "1.5",
            "actions": [
                { "type": "Action.Execute", "title": "Yes", "data": { "order": order } },
                { "type": "Action.OpenUrl", "url": "https://example.com", "data": order },
            ],
        }));
        let prepared = prepared(card).expect("a valid card");
        assert_eq!(prepared["actions"][0]["data"]["order"], order);
        assert_eq!(prepared["actions"][1]["data"], order);
        assert_eq!(card_text(&prepared), "");
        let answered = answered(&prepared, "done");
        assert_eq!(answered["actions"][0]["data"]["order"], order);
        assert_eq!(answered["actions"][1], prepared["actions"][1]);
    }

    #[test]
    fn cards_without_working_buttons_are_refused() {
        let refused = |card: Value| prepared(object(card)).expect_err("refused");
        assert!(refused(json!({ "type": "Card" })).contains("AdaptiveCard"));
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
    }

    #[test]
    fn an_answered_card_keeps_everything_but_its_buttons_do_not_work() {
        let mut card = sample();
        card.insert("version".to_owned(), "1.4".into());
        let mut answered = answered(&card, &locked_status(Some("Jane"), Some("Yes")));
        let status = answered["body"].as_array_mut().and_then(Vec::pop);
        assert_eq!(status.expect("a line")["text"], "✅ Jane chose \"Yes\"");
        let mut expected = sample();
        for button in ["/body/2/actions/0", "/body/3/selectAction", "/actions/0"] {
            let mut whole = Value::Object(expected);
            whole.pointer_mut(button).expect("a button")["isEnabled"] = false.into();
            expected = object(whole);
        }
        assert_eq!(answered, expected);
    }

    #[test]
    fn the_clicked_button_is_named_by_its_title() {
        let card = object(json!({
            "type": "AdaptiveCard", "version": "1.5",
            "actions": [
                { "type": "Action.Execute", "title": "Yes", "verb": "vote", "data": { "yes": true } },
                { "type": "Action.Execute", "title": "No", "verb": "vote", "data": { "yes": false } },
                { "type": "Action.Execute", "verb": "skip" },
                { "type": "Action.Execute" },
            ],
        }));
        let card = prepared(card).expect("a valid card");
        let name = |number| {
            let (card_id, version) = (CARD.to_owned(), "v1".to_owned());
            button_name(
                &card,
                &ButtonId {
                    card_id,
                    version,
                    number,
                },
            )
        };
        let names = [0, 1, 2, 3, 4].map(name);
        let names = names.each_ref().map(Option::as_deref);
        assert_eq!(names, [Some("Yes"), Some("No"), Some("skip"), None, None]);
        assert_eq!(locked_status(Some("Jane"), None), "✅ Jane answered");
    }

    #[test]
    fn card_text_has_text_blocks_and_facts() {
        assert_eq!(
            card_text(&sample()),
            "Restart the service?\nService: web\nPods: 3"
        );
    }
}

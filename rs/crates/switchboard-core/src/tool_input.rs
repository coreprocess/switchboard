//! Tool calls whose arguments a model got wrong.
//!
//! The input of a tool call is always a JSON object. When a model writes something else (a cut or misspelt JSON text,
//! or a bare value), the call is still handed on, so that the rest of the answer is not lost and the model learns of
//! its mistake: the input is then an object with the model's text under [`UNREADABLE`] and nothing else. Whoever runs
//! tools checks [`unreadable_text`] first and answers such a call with an error.

use serde_json::{Map, Value, json};

/// The only key of an input that stands for unreadable arguments.
pub const UNREADABLE: &str = "__unreadable_arguments__";

/// The arguments a model wrote; an empty text is an empty object, since some calls have no arguments.
pub fn parse(arguments: &str) -> Value {
    if arguments.trim().is_empty() {
        return Value::Object(Map::new());
    }
    match serde_json::from_str(arguments) {
        Ok(Value::Object(object)) => Value::Object(object),
        _ => json!({ UNREADABLE: arguments }),
    }
}

/// The model's text, if the input stands for unreadable arguments.
pub fn unreadable_text(input: &Value) -> Option<&str> {
    let object = input.as_object().filter(|object| object.len() == 1)?;
    object.get(UNREADABLE)?.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_objects_are_readable() {
        assert_eq!(parse(r#"{"b": 1, "a": 2}"#).to_string(), r#"{"b":1,"a":2}"#);
        assert_eq!(parse(""), json!({}));
        for text in [r#"{"a": "#, "3", "nothing"] {
            assert_eq!(unreadable_text(&parse(text)), Some(text));
        }
        assert_eq!(unreadable_text(&json!({"a": 1})), None);
    }
}

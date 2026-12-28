//! The configuration of an MCP server that brings its own configuration page (`spec/mcp-configuration.md`): a value
//! of the server's choosing that Switchboard keeps per workspace without reading it, and sends with every request.

use serde::{Deserialize, Serialize};
use serde_json::{Value, value::RawValue};
use utoipa::ToSchema;

use crate::{Error, Result, Timestamp, space::Person};

/// The name of the extension, in a server's capabilities and in the `_meta` of a request.
pub const EXTENSION: &str = "io.github.coreprocess/configuration";
/// The extension a configuration page is shown with (MCP Apps).
pub const PAGE_EXTENSION: &str = "io.modelcontextprotocol/ui";
pub const PAGE_MIME_TYPE: &str = "text/html;profile=mcp-app";

/// A configuration as text. The database's own limit in `db/migrations` is the same.
pub const MAX_VALUE_BYTES: usize = 256_000;
pub const MAX_SUMMARY_CHARS: usize = 200;
pub const MAX_PAGE_BYTES: usize = 5_000_000;
/// What a tool of a configuration page may answer; the browser gets all of it.
pub const MAX_RESULT_BYTES: usize = 5_000_000;
const MAX_TOOL_NAME_CHARS: usize = 128;

/// What a server says about its configuration when a session with it is opened.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Declaration {
    /// The tool that tells what can be configured; the configuration page is its view.
    pub options: String,
    /// The tool that checks what a person chose.
    pub validate: String,
    /// The server offers nothing without a configuration.
    #[serde(default)]
    pub required: bool,
}

impl Declaration {
    /// Reads what stands under the extension's name in a server's capabilities.
    pub fn read(declared: &Value) -> Result<Self> {
        let unreadable = "the server's declaration of its configuration is not readable";
        let declaration: Self =
            serde_json::from_value(declared.clone()).map_err(|_| Error::invalid(unreadable))?;
        let is_name = |name: &str| (1..=MAX_TOOL_NAME_CHARS).contains(&name.chars().count());
        if !is_name(&declaration.options) || !is_name(&declaration.validate) {
            return Err(Error::invalid(unreadable));
        }
        Ok(declaration)
    }
}

/// Whether a server's declaration says that it offers nothing without a configuration. Who asks for an agent needs
/// only this of a declaration, and takes it also from one whose tools cannot be read: such a server answers with
/// empty lists all the same.
pub fn is_required(declared: &Value) -> bool {
    declared.get("required").and_then(Value::as_bool) == Some(true)
}

/// What is stored for a server, without the configuration itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct McpConfiguration {
    /// The server's address, without a slash at its end.
    pub server: String,
    /// What the server says about the configuration in one line.
    pub summary: String,
    /// What a change is based on. A configuration that is stored again never gets a revision it had before.
    pub revision: i64,
    pub saved_by: Person,
    pub saved_at: Timestamp,
}

/// A configuration its server has checked: what the tool named by `validate` answered with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    /// The JSON value to keep: the text the server wrote, character for character.
    pub value: String,
    pub summary: String,
}

/// The members of a tool's result that say what to keep. The configuration is taken as text and never read: a number
/// of any size and precision stays what the server wrote.
#[derive(Deserialize)]
struct Answered<'a> {
    #[serde(borrow, default, rename = "structuredContent")]
    structured: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Kept<'a> {
    #[serde(borrow, default)]
    configuration: Option<&'a RawValue>,
    #[serde(default)]
    summary: Option<Value>,
}

/// The members of a JSON object; nothing for any other value, and for an object that names a member twice. A list
/// is no object, although it could be read as one, member for member.
fn members_of<'a, T: Deserialize<'a>>(object: &'a RawValue) -> Option<T> {
    if !object.get().starts_with('{') {
        return None;
    }
    serde_json::from_str(object.get()).ok()
}

impl Checked {
    /// Reads the result of a successful check, as the server wrote it. The value is not looked at, only its size.
    pub fn read(result: &RawValue) -> Result<Self> {
        let answered: Option<Answered> = members_of(result);
        let answered = answered.and_then(|answered| answered.structured);
        let answered: Option<Kept> = answered.and_then(members_of);
        let Some(value) = answered.as_ref().and_then(|kept| kept.configuration) else {
            return Err(Error::invalid(
                "the server checked the configuration, but did not return one to keep",
            ));
        };
        let summary = answered.as_ref().and_then(|kept| kept.summary.as_ref());
        let Some(summary) = summary.and_then(Value::as_str).map(str::trim) else {
            return Err(Error::invalid(
                "the server checked the configuration, but did not return a summary of it",
            ));
        };
        if summary.chars().count() > MAX_SUMMARY_CHARS || summary.contains(char::is_control) {
            return Err(Error::invalid(format!(
                "the server's summary of the configuration is not one line of at most {MAX_SUMMARY_CHARS} characters"
            )));
        }
        let value = value.get();
        if value.len() > MAX_VALUE_BYTES {
            return Err(Error::invalid(format!(
                "the configuration is larger than {},{:03} bytes",
                MAX_VALUE_BYTES / 1000,
                MAX_VALUE_BYTES % 1000
            )));
        }
        Ok(Self {
            value: value.to_owned(),
            summary: summary.to_owned(),
        })
    }
}

/// Whether the result of a tool reports an error (`isError`). A result that does not say so readably is refused: one
/// that is no object, that names `isError` twice, or that has anything but `true` or `false` there. Read leniently,
/// it would be kept although its server or its page takes it for an error.
pub fn is_error_result(result: &RawValue) -> Result<bool> {
    #[derive(Deserialize)]
    struct Reported {
        #[serde(default, rename = "isError")]
        is_error: bool,
    }
    let reported: Option<Reported> = members_of(result);
    let Some(reported) = reported else {
        return Err(Error::invalid(
            "the server's answer does not say readably whether it is an error",
        ));
    };
    Ok(reported.is_error)
}

/// A tool's result as a configuration page gets it: an object of a size a browser takes.
pub fn check_result(result: &RawValue) -> Result<()> {
    if !result.get().starts_with('{') {
        return Err(Error::invalid(
            "the server gave an answer that is not a tool result",
        ));
    }
    if result.get().len() > MAX_RESULT_BYTES {
        return Err(Error::invalid(format!(
            "the server's answer is larger than {} MB",
            MAX_RESULT_BYTES / 1_000_000
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_declaration_names_both_tools() {
        let declared = json!({"options": "get_options", "validate": "check", "required": true});
        let declaration = Declaration::read(&declared).expect("readable");
        assert!(declaration.required);
        assert_eq!(declaration.options, "get_options");
        let optional = json!({"options": "get_options", "validate": "check", "more": 1});
        assert!(!Declaration::read(&optional).expect("readable").required);
        for unreadable in [
            json!({}),
            json!({"options": "get_options"}),
            json!({"options": "", "validate": "check"}),
            json!({"options": 1, "validate": "check"}),
            json!({"options": "get_options", "validate": "x".repeat(200)}),
            json!("yes"),
        ] {
            assert!(Declaration::read(&unreadable).is_err(), "{unreadable}");
        }
        // an agent's side asks only whether the server requires a configuration, whatever else is declared
        assert!(is_required(&declared));
        assert!(is_required(&json!({"required": true})));
        for optional in [
            optional,
            json!({}),
            json!({"required": false}),
            json!({"required": "true"}),
            json!({"required": 1}),
            json!([true]),
            json!(true),
        ] {
            assert!(!is_required(&optional), "{optional}");
        }
    }

    /// A result as a server writes it.
    fn written(text: &str) -> Box<RawValue> {
        RawValue::from_string(text.to_owned()).expect("JSON")
    }

    fn result_of(result: &Value) -> Box<RawValue> {
        written(&result.to_string())
    }

    #[test]
    fn a_checked_configuration_is_kept_as_it_came() {
        let result = json!({
            "content": [{"type": "text", "text": "fine"}],
            "structuredContent": {"configuration": {"b": [1, 2.5, "x"], "a": null}, "summary": " 2 groups "},
        });
        let checked = Checked::read(&result_of(&result)).expect("readable");
        assert_eq!(checked.value, r#"{"b":[1,2.5,"x"],"a":null}"#);
        assert_eq!(checked.summary, "2 groups");
        // any value but none at all
        for value in [json!(0), json!(false), json!("x"), json!([])] {
            let result = json!({"structuredContent": {"configuration": value, "summary": ""}});
            assert!(Checked::read(&result_of(&result)).is_ok(), "{value}");
        }
    }

    #[test]
    fn a_configuration_stays_the_text_its_server_wrote() {
        // doubles that a quick reader changes in their last digit, an integer no machine number holds, a number
        // beyond every double, the same name twice, and the server's own way of writing it all
        let values = [
            "0.9073038322028689",
            "[0.1, 0.30000000000000004, 5e-324, 1.7976931348623157e308, 1E400, -0.0, 1.0, 100e-2]",
            "12345678901234567890123",
            r#"{"limit": 18446744073709551616, "exact": 0.12345678901234567890123456789}"#,
            r#"{"a": 1, "a": 2}"#,
            "{\n  \"groups\" : [ \"alpha\" ],\t\"name\": \"\\u00fc\\ud83d\\ude00\"\n}",
        ];
        for value in values {
            let result = format!(
                r#"{{"content": [], "structuredContent": {{"summary": "some", "configuration": {value} }}, "isError": false}}"#
            );
            let checked = Checked::read(&written(&result)).expect("readable");
            assert_eq!(checked.value, value);
        }
    }

    #[test]
    fn what_a_server_returns_is_checked() {
        let with = |configuration: Value, summary: Value| {
            let result =
                json!({"structuredContent": {"configuration": configuration, "summary": summary}});
            Checked::read(&result_of(&result)).map_err(|error| error.to_string())
        };
        assert!(with(json!({}), json!("x".repeat(MAX_SUMMARY_CHARS))).is_ok());
        let long = with(json!({}), json!("x".repeat(MAX_SUMMARY_CHARS + 1)));
        assert!(long.expect_err("too long").contains("summary"));
        assert!(with(json!({}), json!("two\nlines")).is_err());
        assert!(with(json!({}), json!(3)).is_err());
        assert!(with(Value::Null, json!("none")).is_err());
        for missing in [
            json!({}),
            json!({"structuredContent": {"summary": "x"}}),
            json!({"structuredContent": {"configuration": {}}}),
            json!({"structuredContent": "{\"configuration\": {}, \"summary\": \"x\"}"}),
            json!({"structuredContent": [{}, "x"]}),
            json!({"content": [{"type": "text", "text": "{\"configuration\": {}}"}]}),
            json!([{"configuration": {}, "summary": "x"}]),
        ] {
            assert!(Checked::read(&result_of(&missing)).is_err(), "{missing}");
        }
        // a result that says twice what to keep says nothing
        let twice =
            r#"{"structuredContent": {"configuration": 1, "summary": "", "configuration": 2}}"#;
        assert!(Checked::read(&written(twice)).is_err());
        // the quotes and the brackets count, too, and so does the space a server writes into the value
        let fits = "x".repeat(MAX_VALUE_BYTES - 2);
        assert!(with(json!(fits), json!("")).is_ok());
        let large = with(json!(format!("{fits}x")), json!(""));
        assert!(
            large
                .expect_err("too large")
                .contains("larger than 256,000 bytes")
        );
        let spaced = format!(
            r#"{{"structuredContent": {{"summary": "", "configuration": [{}1]}}}}"#,
            " ".repeat(MAX_VALUE_BYTES)
        );
        let large = Checked::read(&written(&spaced)).map_err(|error| error.to_string());
        assert!(
            large
                .expect_err("too large")
                .contains("larger than 256,000 bytes")
        );
    }

    #[test]
    fn results_for_a_page_are_objects() {
        assert!(check_result(&written(r#"{"content": []}"#)).is_ok());
        assert!(check_result(&written(r#""text""#)).is_err());
        assert!(check_result(&written("[{}]")).is_err());
        let large = json!({"content": [{"type": "text", "text": "x".repeat(MAX_RESULT_BYTES)}]});
        let large = check_result(&result_of(&large)).map_err(|error| error.to_string());
        assert!(large.expect_err("too large").contains("larger than 5 MB"));
    }

    #[test]
    fn a_result_says_readably_whether_it_is_an_error() {
        let reports =
            |result: &str| is_error_result(&written(result)).map_err(|error| error.to_string());
        for fine in [
            "{}",
            r#"{"isError": false}"#,
            r#"{"content": [], "structuredContent": {"isError": true, "isError": 1}, "isError": false}"#,
        ] {
            assert_eq!(reports(fine), Ok(false), "{fine}");
        }
        for error in [
            r#"{"isError": true}"#,
            r#"{"content": [], "isError": true, "structuredContent": {"isError": false}}"#,
        ] {
            assert_eq!(reports(error), Ok(true), "{error}");
        }
        for unreadable in [
            // said twice, whatever it says, in whatever order and however the name is written
            r#"{"isError": true, "isError": false}"#,
            r#"{"isError": false, "isError": true}"#,
            r#"{"isError": true, "isError": true}"#,
            r#"{"isError": false, "isError": false}"#,
            r#"{"isError": true, "isError": "no"}"#,
            r#"{"isError": "no", "isError": true}"#,
            r#"{"isError": false, "structuredContent": {}, "isError": null}"#,
            r#"{"isError": false, "isErro\u0072": true}"#,
            // anything but a boolean
            r#"{"isError": "true"}"#,
            r#"{"isError": "false"}"#,
            r#"{"isError": null}"#,
            r#"{"isError": 0}"#,
            r#"{"isError": 1}"#,
            r#"{"isError": []}"#,
            r#"{"isError": {}}"#,
            // no object
            "[true]",
            "[]",
            r#"[{"isError": false}]"#,
            r#""text""#,
            "null",
            "false",
            "0",
        ] {
            let refused = reports(unreadable).expect_err(unreadable);
            assert!(refused.contains("whether it is an error"), "{refused}");
        }
    }
}

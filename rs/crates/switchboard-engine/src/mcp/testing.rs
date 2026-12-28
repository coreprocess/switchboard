//! An MCP server that brings a configuration page, for tests (`spec/mcp-configuration.md`). A configuration names
//! groups; each group is a tool. The server keeps no session and no configuration: every answer follows from the
//! request and from what a test set the server up with.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use axum::{
    Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json, value::RawValue};
use switchboard_core::mcp_configuration::{EXTENSION, PAGE_EXTENSION, PAGE_MIME_TYPE};

pub const OPTIONS_TOOL: &str = "get_configuration_options";
pub const VALIDATE_TOOL: &str = "validate_configuration";
pub const PAGE_URI: &str = "ui://demo/configuration";
pub const PAGE: &str = "<!doctype html><title>Demo</title><p>Configure the demo</p>";
/// The groups that can be chosen.
pub const GROUPS: [&str; 3] = ["alpha", "beta", "gamma"];
/// The tool of a server that works without a configuration and has none.
pub const UNCONFIGURED_TOOL: &str = "everything";
/// A tool only pages may call, and one whose visibility cannot be read: no model may get either.
pub const PAGE_ONLY_TOOL: &str = "refresh_view";
pub const UNREADABLE_TOOL: &str = "odd";

const INVALID_PARAMS: i64 = -32602;

/// A request as it reached the server.
#[derive(Debug, Clone, PartialEq)]
pub struct Seen {
    pub method: String,
    /// The tool of a call.
    pub tool: Option<String>,
    /// What the request says about the configuration: the extension's member of its `_meta`.
    pub field: Option<Value>,
    /// The same as the client wrote it, character for character.
    pub field_text: Option<String>,
    /// The input of a call as the client wrote it.
    pub arguments_text: Option<String>,
    /// What the client declared, for `initialize`.
    pub capabilities: Option<Value>,
    /// What the client signed in with (`Authorization`).
    pub authorization: Option<String>,
}

#[derive(Default)]
struct Inner {
    is_required: bool,
    /// The server reads no configuration any more, as after a change of its format.
    is_outdated: bool,
    /// How long a call of a tool takes.
    delay: Duration,
    /// JSON text the server adds as `exact` to every configuration it checks.
    exact: Option<Box<RawValue>>,
    /// The server answers nothing but an error of its own.
    is_down: bool,
    /// What the server answers every check with, instead of checking.
    check_result: Option<Box<RawValue>>,
    seen: Vec<Seen>,
}

/// The parts of a request that are kept as the client wrote them.
#[derive(Deserialize)]
struct Written<'a> {
    #[serde(borrow, default)]
    params: Option<WrittenParams<'a>>,
}

#[derive(Deserialize)]
struct WrittenParams<'a> {
    #[serde(borrow, default)]
    arguments: Option<&'a RawValue>,
    #[serde(borrow, default, rename = "_meta")]
    meta: Option<BTreeMap<&'a str, &'a RawValue>>,
}

/// The configuration a check returns: no group twice, in a fixed order.
#[derive(Serialize)]
struct Kept<'a> {
    groups: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    for_pages: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    filling: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exact: Option<&'a RawValue>,
}

#[derive(Serialize)]
struct Checked<'a> {
    configuration: Kept<'a>,
    summary: Value,
}

/// An answer as it is written.
#[derive(Serialize)]
struct Answered<'a> {
    jsonrpc: &'static str,
    id: &'a Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<&'a RawValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a Value>,
}

#[derive(Clone)]
pub struct ConfiguredServer {
    /// The address of its MCP endpoint.
    pub url: String,
    inner: Arc<Mutex<Inner>>,
}

/// What a configuration chooses.
struct Chosen {
    groups: Vec<String>,
    /// The groups whose tools the server keeps for its pages.
    for_pages: Vec<String>,
}

/// What a request asks for, by its field.
enum Mode {
    Unconfigured,
    Groups(Chosen),
    Configuring,
}

impl ConfiguredServer {
    /// Starts a server on a port of this machine. One that is `required` offers nothing without a configuration.
    pub async fn start(is_required: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a port");
        let address = listener.local_addr().expect("an address");
        let inner = Arc::new(Mutex::new(Inner {
            is_required,
            ..Inner::default()
        }));
        let router = Router::new()
            .route("/mcp", post(answer))
            // tests reach the limits of the host, which are far above what a server takes by default
            .layer(DefaultBodyLimit::disable())
            .with_state(inner.clone());
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self {
            url: format!("http://{address}/mcp"),
            inner,
        }
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Every request so far.
    pub fn seen(&self) -> Vec<Seen> {
        self.inner().seen.clone()
    }

    /// From now on the server answers every request with status 503, or works again.
    pub fn break_down(&self, is_down: bool) {
        self.inner().is_down = is_down;
    }

    /// From now on the server requires a configuration, or does not, whatever it was started as.
    pub fn require(&self, is_required: bool) {
        self.inner().is_required = is_required;
    }

    /// From now on the server reads no configuration any more, as after a change of its format: every request that
    /// carries one is refused as `invalid`.
    pub fn stop_reading(&self) {
        self.inner().is_outdated = true;
    }

    /// From now on a call of a tool takes this long.
    pub fn take(&self, delay: Duration) {
        self.inner().delay = delay;
    }

    /// From now on every configuration the server checks comes back with this JSON text as its member `exact`,
    /// written as it stands here.
    pub fn keep_exactly(&self, text: &str) {
        let text = RawValue::from_string(text.to_owned()).expect("JSON");
        self.inner().exact = Some(text);
    }

    /// From now on the server answers every check with this result, written as it stands here.
    pub fn answer_checks_with(&self, result: &str) {
        let result = RawValue::from_string(result.to_owned()).expect("JSON");
        self.inner().check_result = Some(result);
    }

    /// The requests of one method.
    pub fn seen_of(&self, method: &str) -> Vec<Seen> {
        let seen = self.seen().into_iter();
        seen.filter(|request| request.method == method).collect()
    }
}

fn error(code: i64, message: &str, marker: Option<&str>) -> Value {
    let mut error = json!({"code": code, "message": message});
    if let Some(marker) = marker {
        error["data"] = json!({EXTENSION: marker});
    }
    error
}

fn text_result(text: &str, structured: Option<&impl Serialize>, is_error: bool) -> Box<RawValue> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct ToolResult<'a, S> {
        content: Value,
        is_error: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        structured_content: Option<&'a S>,
    }
    written(&ToolResult {
        content: json!([{"type": "text", "text": text}]),
        is_error,
        structured_content: structured,
    })
}

/// A result as the server writes it.
fn written(result: &impl Serialize) -> Box<RawValue> {
    serde_json::value::to_raw_value(result).expect("JSON")
}

const NOTHING: Option<&Value> = None;

fn tool(name: &str, description: &str, meta: Option<Value>) -> Value {
    let schema = json!({"type": "object", "properties": {"text": {"type": "string"}}});
    let mut tool = json!({"name": name, "description": description, "inputSchema": schema});
    if let Some(meta) = meta {
        tool["_meta"] = meta;
    }
    tool
}

/// The groups a list names; none when it is no list of groups of this server.
fn groups_in(listed: &Value) -> Option<Vec<String>> {
    let names = listed.as_array()?.iter().map(|group| {
        let name = group.as_str()?.trim();
        GROUPS.contains(&name).then(|| name.to_owned())
    });
    names.collect()
}

/// What a configuration chooses; nothing when it is not one of this server.
fn chosen_of(configuration: &Value) -> Option<Chosen> {
    let groups = groups_in(configuration.get("groups")?)?;
    let for_pages = match configuration.get("for_pages") {
        Some(listed) => groups_in(listed)?,
        None => Vec::new(),
    };
    Some(Chosen { groups, for_pages })
}

fn mode_of(field: Option<&Value>, is_outdated: bool) -> Result<Mode, Value> {
    let unreadable = || {
        error(
            INVALID_PARAMS,
            "the configuration cannot be read",
            Some("invalid"),
        )
    };
    let Some(field) = field else {
        return Ok(Mode::Unconfigured);
    };
    let members = field.as_object().ok_or_else(unreadable)?;
    match (
        members.get("value"),
        members.get("configuring"),
        members.len(),
    ) {
        (Some(_), None, 1) if is_outdated => Err(unreadable()),
        (Some(value), None, 1) => chosen_of(value).map(Mode::Groups).ok_or_else(unreadable),
        (None, Some(Value::Bool(true)), 1) => Ok(Mode::Configuring),
        _ => Err(unreadable()),
    }
}

/// The tools of a list. What they say comes from the configuration alone.
fn tools(mode: &Mode, is_required: bool) -> Vec<Value> {
    let page_only = || json!({"ui": {"visibility": ["app"]}});
    let hidden = [
        tool(
            PAGE_ONLY_TOOL,
            "Reads anew what a view shows",
            Some(page_only()),
        ),
        tool(
            UNREADABLE_TOOL,
            "A tool nobody can place",
            Some(json!({"ui": {"visibility": "model"}})),
        ),
    ];
    match mode {
        Mode::Configuring => {
            let with_page = json!({"ui": {"visibility": ["app"], "resourceUri": PAGE_URI}});
            vec![
                tool(
                    OPTIONS_TOOL,
                    "Tells what can be configured",
                    Some(with_page),
                ),
                tool(VALIDATE_TOOL, "Checks a configuration", Some(page_only())),
            ]
        }
        Mode::Groups(chosen) => {
            let of_groups = chosen.groups.iter().map(|group| {
                let meta = chosen.for_pages.contains(group).then(page_only);
                tool(group, &format!("The sources of the group {group}"), meta)
            });
            of_groups.chain(hidden).collect()
        }
        Mode::Unconfigured if is_required => Vec::new(),
        Mode::Unconfigured => {
            let all = tool(UNCONFIGURED_TOOL, "All sources", None);
            std::iter::once(all).chain(hidden).collect()
        }
    }
}

/// Checks a configuration and returns it in the form the server keeps to: no group twice, in a fixed order. A
/// summary of its own choosing and a filling let tests reach the limits of the host.
fn validate(arguments: &Value, exact: Option<&RawValue>) -> Box<RawValue> {
    let configuration = &arguments["configuration"];
    let Some(mut chosen) = chosen_of(configuration) else {
        let known = GROUPS.join(", ");
        return text_result(&format!("groups: a list of {known}"), NOTHING, true);
    };
    chosen.groups.sort();
    chosen.groups.dedup();
    let summary = match configuration.get("summary") {
        Some(summary) => summary.clone(),
        None => json!(format!(
            "{} of {} groups",
            chosen.groups.len(),
            GROUPS.len()
        )),
    };
    let checked = Checked {
        configuration: Kept {
            groups: chosen.groups,
            for_pages: configuration.get("for_pages"),
            filling: configuration.get("filling"),
            exact,
        },
        summary,
    };
    text_result("The configuration is fine.", Some(&checked), false)
}

fn options(arguments: &Value) -> Box<RawValue> {
    let configuration = &arguments["configuration"];
    let is_readable = configuration.is_null() || chosen_of(configuration).is_some();
    let structured = json!({"groups": GROUPS, "is_readable": is_readable});
    let text = format!("{} groups can be chosen", GROUPS.len());
    text_result(&text, Some(&structured), false)
}

fn call(mode: &Mode, inner: &Inner, params: &Value) -> Result<Box<RawValue>, Value> {
    let name = params["name"].as_str().unwrap_or_default();
    let unknown = || error(INVALID_PARAMS, "there is no such tool", None);
    match mode {
        Mode::Configuring if name == OPTIONS_TOOL => Ok(options(&params["arguments"])),
        Mode::Configuring if name == VALIDATE_TOOL => Ok(match &inner.check_result {
            Some(result) => result.clone(),
            None => validate(&params["arguments"], inner.exact.as_deref()),
        }),
        Mode::Configuring => Err(unknown()),
        Mode::Groups(chosen) if chosen.groups.iter().any(|group| group == name) => {
            let text = params["arguments"]["text"].as_str().unwrap_or_default();
            Ok(text_result(&format!("{name}: {text}"), NOTHING, false))
        }
        Mode::Groups(_) => Err(unknown()),
        Mode::Unconfigured if inner.is_required => Err(error(
            INVALID_PARAMS,
            "this server works only with a configuration",
            Some("required"),
        )),
        Mode::Unconfigured if name == UNCONFIGURED_TOOL => {
            Ok(text_result("everything", NOTHING, false))
        }
        Mode::Unconfigured => Err(unknown()),
    }
}

fn respond(inner: &Inner, message: &Value, field: Option<&Value>) -> Result<Box<RawValue>, Value> {
    let method = message["method"].as_str().unwrap_or_default();
    let params = &message["params"];
    if method == "initialize" {
        let declared = json!({"options": OPTIONS_TOOL, "validate": VALIDATE_TOOL, "required": inner.is_required});
        return Ok(written(&json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {"tools": {}, "resources": {}, "extensions": {EXTENSION: declared, PAGE_EXTENSION: {}}},
            "serverInfo": {"name": "demo", "version": "1"},
        })));
    }
    let mode = mode_of(field, inner.is_outdated)?;
    match method {
        "tools/list" => Ok(written(&json!({"tools": tools(&mode, inner.is_required)}))),
        "tools/call" => call(&mode, inner, params),
        "resources/read" if matches!(mode, Mode::Configuring) && params["uri"] == PAGE_URI => {
            Ok(written(
                &json!({"contents": [{"uri": PAGE_URI, "mimeType": PAGE_MIME_TYPE, "text": PAGE}]}),
            ))
        }
        _ => Err(error(INVALID_PARAMS, "not offered", None)),
    }
}

async fn answer(
    State(inner): State<Arc<Mutex<Inner>>>,
    headers: HeaderMap,
    body: String,
) -> impl IntoResponse {
    let Ok(message) = serde_json::from_str::<Value>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let written_params = serde_json::from_str::<Written>(&body).ok();
    let written_params = written_params.and_then(|written| written.params);
    let text = |part: Option<&RawValue>| part.map(|part| part.get().to_owned());
    let method = message["method"].as_str().unwrap_or_default().to_owned();
    let field = message["params"]["_meta"].get(EXTENSION).cloned();
    let authorization = headers.get(header::AUTHORIZATION);
    let (answered, delay) = {
        let mut inner = inner.lock().unwrap_or_else(PoisonError::into_inner);
        if inner.is_down {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        inner.seen.push(Seen {
            tool: message["params"]["name"].as_str().map(str::to_owned),
            field: field.clone(),
            field_text: text(
                written_params
                    .as_ref()
                    .and_then(|params| params.meta.as_ref()?.get(EXTENSION).copied()),
            ),
            arguments_text: text(written_params.as_ref().and_then(|params| params.arguments)),
            capabilities: (method == "initialize")
                .then(|| message["params"]["capabilities"].clone()),
            authorization: authorization
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            method: method.clone(),
        });
        let delay = (method == "tools/call").then_some(inner.delay);
        (respond(&inner, &message, field.as_ref()), delay)
    };
    // what nobody waits for
    let Some(id) = message.get("id") else {
        return StatusCode::ACCEPTED.into_response();
    };
    tokio::time::sleep(delay.unwrap_or_default()).await;
    let body = serde_json::to_string(&Answered {
        jsonrpc: "2.0",
        id,
        result: answered.as_deref().ok(),
        error: answered.as_ref().err(),
    });
    let headers = [(header::CONTENT_TYPE, "application/json")];
    (headers, body.expect("JSON")).into_response()
}

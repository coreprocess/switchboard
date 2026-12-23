//! The tools a person's local agent gets.

use std::time::Duration;

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use switchboard_core::{
    agent::Source,
    message::Sender,
    service::AgentService,
    setup::{Deviations, Effort},
};

use super::{
    catalog,
    messages::{self, Range},
    pretty,
    reach::{Use, reach},
    status::{self, Listing},
    transfers,
};
use crate::{
    AppState,
    access::{Access, WRITE},
    error::{ApiError, ApiResult, ErrorKind},
    identity::Identity,
    routes::{
        agents::send_as,
        crews::{CrewStart, MessageInput, start_as},
        files::MAX_FILE_BYTES,
    },
};

/// Clients give up on a request that is not answered within a minute, gateways often after two.
const MAX_WAIT_SECONDS: u64 = 50;
const LIST_LENGTH: i64 = 20;
const MAX_LIST_LENGTH: i64 = 100;
const MESSAGES: usize = 20;
const MAX_MESSAGES: usize = 100;
const MAX_FILES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ListProfessions,
    StartAgent,
    ListAgents,
    GetStatus,
    SendMessage,
    ReadMessages,
    StopAgent,
    CreateUpload,
}

const TOOLS: [(Tool, &str); 8] = [
    (Tool::ListProfessions, "list_professions"),
    (Tool::StartAgent, "start_agent"),
    (Tool::ListAgents, "list_agents"),
    (Tool::GetStatus, "get_status"),
    (Tool::SendMessage, "send_message"),
    (Tool::ReadMessages, "read_messages"),
    (Tool::StopAgent, "stop_agent"),
    (Tool::CreateUpload, "create_upload"),
];

pub fn find(name: &str) -> Option<Tool> {
    TOOLS
        .into_iter()
        .find_map(|(tool, known)| (known == name).then_some(tool))
}

pub fn definitions() -> Vec<Value> {
    TOOLS
        .into_iter()
        .map(|(tool, name)| {
            let (description, properties, required) = describe(tool);
            let reads = matches!(
                tool,
                Tool::ListProfessions | Tool::ListAgents | Tool::GetStatus | Tool::ReadMessages
            );
            json!({
                "name": name,
                "description": description,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": required,
                    "additionalProperties": false,
                },
                "annotations": {"readOnlyHint": reads, "destructiveHint": false},
            })
        })
        .collect()
}

fn describe(tool: Tool) -> (&'static str, Value, &'static [&'static str]) {
    let agent_id = json!({"type": "string", "description": "As another tool returned it."});
    let wait_seconds = json!({
        "type": "integer", "minimum": 0, "maximum": MAX_WAIT_SECONDS, "default": 0,
        "description": "Wait so long at most until the agent has nothing to do any more or needs a person; the \
                        result then has what it said.",
    });
    let file_ids = json!({
        "type": "array", "items": {"type": "string"}, "maxItems": MAX_FILES,
        "description": "`file_id`s of uploads (create_upload). The agent finds the files in its sandbox.",
    });
    match tool {
        Tool::ListProfessions => (
            "Lists the professions you can start agents from: what each is for, its model, and where that model \
             processes data (`eu`, `us`, `global` or a region). Also lists the models you can choose instead, with \
             how strong they are (`league`, 1 is the strongest) and what they are good at.",
            json!({}),
            &[],
        ),
        Tool::StartAgent => (
            "Starts a new agent, which begins to work on your message at once and goes on without you. Returns its \
             `agent_id` and a link to it for your user. Every call starts another agent; to go on with one, use \
             send_message.",
            json!({
                "profession": {"type": "string", "description": "ID or name from list_professions."},
                "message": {
                    "type": "string",
                    "description": "The task, with all the context the agent needs: it sees nothing else of yours.",
                },
                "name": {"type": "string", "description": "A few words that tell this agent from others."},
                "model": {"type": "string", "description": "Another model than the profession's."},
                "effort": {
                    "type": "string", "enum": ["low", "medium", "high", "xhigh", "max"],
                    "description": "How much the model thinks before it answers.",
                },
                "file_ids": file_ids,
                "wait_seconds": wait_seconds,
            }),
            &["profession", "message"],
        ),
        Tool::ListAgents => (
            "Lists the agents your user started, here or in the web app, newest first, with the agents those \
             started (`subagent_of`).",
            json!({
                "all": {
                    "type": "boolean", "default": false,
                    "description": "Also the agents of others that your user may read.",
                },
                "active": {
                    "type": "boolean", "default": false,
                    "description": "Only where something goes on: work, a problem, a waiting approval, a loop or a \
                                    channel.",
                },
                "before": {"type": "string", "description": "`next` of the previous page."},
                "limit": {
                    "type": "integer", "minimum": 1, "maximum": MAX_LIST_LENGTH, "default": LIST_LENGTH,
                    "description": "How many agents with their subagents a page covers.",
                },
            }),
            &[],
        ),
        Tool::GetStatus => (
            "Tells how an agent stands: whether it works, sleeps or is blocked and why, which of its tool calls run, \
             which of its calls or its subagents' wait for a person's approval, its subagents, its loops, and what it cost.",
            json!({"agent_id": agent_id}),
            &["agent_id"],
        ),
        Tool::SendMessage => (
            "Sends an agent a message and wakes it. It remembers the whole conversation. While it works, it reads \
             the message between two steps. The result has only what follows your message; read_messages also shows \
             what came shortly before it.",
            json!({
                "agent_id": agent_id,
                "message": {"type": "string"},
                "file_ids": file_ids,
                "wait_seconds": wait_seconds,
            }),
            &["agent_id", "message"],
        ),
        Tool::ReadMessages => (
            "Returns what was said in an agent's conversation, oldest first: messages to it, its texts, its files \
             with download links, and calls that wait for approval. Without `after` and `before` it returns the \
             latest. What tools returned is not included; ask the agent for it.",
            json!({
                "agent_id": agent_id,
                "after": {
                    "type": "integer", "minimum": 0,
                    "description": "`after` of an earlier result: only what came since. 0 begins at the start.",
                },
                "before": {
                    "type": "integer", "minimum": 1,
                    "description": "`before` of an earlier result: only what came earlier. Not together with `after`.",
                },
                "limit": {"type": "integer", "minimum": 1, "maximum": MAX_MESSAGES, "default": MESSAGES},
                "wait_seconds": wait_seconds,
            }),
            &["agent_id"],
        ),
        Tool::StopAgent => (
            "Halts an agent and all its subagents, also their loops. They end within moments, keep everything, and go on \
             when they get a message.",
            json!({"agent_id": agent_id}),
            &["agent_id"],
        ),
        Tool::CreateUpload => (
            "Returns an address to upload files to that an agent is to work with. Upload each file with `curl`, then \
             name the returned `file_id`s in start_agent or send_message.",
            json!({}),
            &[],
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoInput {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartInput {
    profession: String,
    message: String,
    name: Option<String>,
    model: Option<String>,
    effort: Option<Effort>,
    #[serde(default)]
    file_ids: Vec<String>,
    wait_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListInput {
    #[serde(default)]
    all: bool,
    #[serde(default)]
    active: bool,
    before: Option<String>,
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentInput {
    agent_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendInput {
    agent_id: String,
    message: String,
    #[serde(default)]
    file_ids: Vec<String>,
    wait_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadInput {
    agent_id: String,
    after: Option<i64>,
    before: Option<i64>,
    limit: Option<usize>,
    wait_seconds: Option<u64>,
}

/// Carries out a call; the result is one or more texts.
pub async fn call(
    state: &AppState,
    identity: &Identity,
    tool: Tool,
    arguments: Value,
) -> ApiResult<Vec<String>> {
    let result = match Access::of(state, identity.clone()).await {
        Ok(access) => carry_out(state, &access, tool, arguments).await,
        Err(error) => Err(error),
    };
    let error = result.as_ref().err().map(ApiError::kind);
    tracing::info!(
        ?tool,
        person = identity.id,
        error = error.map(tracing::field::debug),
        "an MCP tool was called"
    );
    result
}

async fn carry_out(
    state: &AppState,
    access: &Access,
    tool: Tool,
    arguments: Value,
) -> ApiResult<Vec<String>> {
    match tool {
        Tool::ListProfessions => {
            let NoInput {} = parse(arguments)?;
            Ok(vec![pretty(&catalog::list(state, access).await?)])
        }
        Tool::StartAgent => start(state, access, parse(arguments)?).await,
        Tool::ListAgents => {
            let input: ListInput = parse(arguments)?;
            let listing = Listing {
                all: input.all,
                active: input.active,
                before: input.before,
                limit: input.limit.unwrap_or(LIST_LENGTH).clamp(1, MAX_LIST_LENGTH),
            };
            Ok(vec![pretty(&status::list(state, access, listing).await?)])
        }
        Tool::GetStatus => {
            let AgentInput { agent_id } = parse(arguments)?;
            let reached = reach(state, access, &agent_id, Use::Read).await?;
            Ok(vec![pretty(&status::of(state, &reached).await?)])
        }
        Tool::SendMessage => send(state, access, parse(arguments)?).await,
        Tool::ReadMessages => {
            let input: ReadInput = parse(arguments)?;
            if input.after.is_some() && input.before.is_some() {
                return Err(ApiError::invalid("Use either `after` or `before`."));
            }
            let range = Range {
                after: input.after,
                before: input.before,
                limit: input.limit.unwrap_or(MESSAGES).clamp(1, MAX_MESSAGES),
            };
            // nothing new comes before something old
            let seconds = input.wait_seconds.filter(|_| input.before.is_none());
            messages::read(state, access, &input.agent_id, range, wait(seconds)).await
        }
        Tool::StopAgent => {
            let AgentInput { agent_id } = parse(arguments)?;
            reach(state, access, &agent_id, Use::Write).await?;
            state.engine.stop(&agent_id).await?;
            let reached = reach(state, access, &agent_id, Use::Read).await?;
            Ok(vec![pretty(&status::of(state, &reached).await?)])
        }
        Tool::CreateUpload => {
            let NoInput {} = parse(arguments)?;
            upload(state, access)
        }
    }
}

async fn start(state: &AppState, access: &Access, input: StartInput) -> ApiResult<Vec<String>> {
    let message = message(input.message, input.file_ids)?;
    let profession = catalog::find(state, access, &input.profession).await?;
    let new = CrewStart {
        space_id: profession.space_id,
        name: input.name,
        source: Source::Profession {
            profession_id: profession.id,
        },
        deviations: Deviations {
            model: input.model,
            effort: input.effort,
            ..Deviations::default()
        },
        budget: None,
        message,
    };
    let agent = start_as(state, access, new, sender(access)).await?;
    // its own message is the first one
    let first = messages::first_message(state, &agent.id).await?;
    let range = Range::after(first, MESSAGES);
    messages::read(state, access, &agent.id, range, wait(input.wait_seconds)).await
}

async fn send(state: &AppState, access: &Access, input: SendInput) -> ApiResult<Vec<String>> {
    let message = message(input.message, input.file_ids)?;
    let agent = reach(state, access, &input.agent_id, Use::Write)
        .await?
        .agent;
    let event_id = send_as(state, access, &agent, message, sender(access)).await?;
    let own = state.db.last_seq_of(&agent.id, &[event_id]).await?;
    let range = Range::after(own.unwrap_or_default(), MESSAGES);
    messages::read(state, access, &agent.id, range, wait(input.wait_seconds)).await
}

fn upload(state: &AppState, access: &Access) -> ApiResult<Vec<String>> {
    if !access.has_anywhere(WRITE) {
        return Err(ApiError::new(
            ErrorKind::PermissionError,
            "Your user has no workspace to use a file in.",
        ));
    }
    let url = transfers::upload_url(state, &access.identity)?;
    Ok(vec![pretty(&json!({
        "upload_url": url,
        "how": format!("curl --fail-with-body -T <file> '{url}'"),
        "max_bytes_per_file": MAX_FILE_BYTES,
        "valid_for": "one hour, for any number of files; whoever has the address can upload",
    }))])
}

/// The person's program, not the person: agents are told the difference.
fn sender(access: &Access) -> Sender {
    Sender::McpClient {
        person: access.person(),
    }
}

fn parse<T: DeserializeOwned>(arguments: Value) -> ApiResult<T> {
    serde_json::from_value(arguments)
        .map_err(|error| ApiError::invalid(format!("The arguments do not fit: {error}")))
}

fn message(text: String, file_ids: Vec<String>) -> ApiResult<MessageInput> {
    if text.trim().is_empty() {
        return Err(ApiError::invalid("message: it is empty"));
    }
    if file_ids.len() > MAX_FILES {
        return Err(ApiError::invalid(format!("file_ids: at most {MAX_FILES}")));
    }
    Ok(MessageInput { text, file_ids })
}

fn wait(seconds: Option<u64>) -> Duration {
    Duration::from_secs(seconds.unwrap_or_default().min(MAX_WAIT_SECONDS))
}

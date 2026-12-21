//! The tools a person's local agent gets.

use std::{collections::HashMap, time::Duration};

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use switchboard_core::{
    Error,
    agent::{self, AgentRef},
    content::ContentBlock,
    deployment::Deployment,
    event::IncomingEvent,
    service::SessionService,
    session::Session,
    space::Right,
    text::{clip, neutralise_json},
};
use switchboard_db::sessions::SessionFilter;

use super::{
    conversation::{self, page_of, state_of},
    transfers,
};
use crate::{
    AppState,
    access::Access,
    error::{ApiError, ApiResult, ErrorKind},
    identity::Identity,
    routes::{
        files::MAX_FILE_BYTES,
        sessions::{SessionStart, Uploads, from_person, start},
    },
};

/// Clients give up on a request that is not answered within a minute, gateways often after two.
const MAX_WAIT_SECONDS: u64 = 50;
/// An interrupted agent stops within moments.
const INTERRUPT_WAIT: Duration = Duration::from_secs(10);
const LIST_LENGTH: i64 = 20;
const MAX_LIST_LENGTH: i64 = 100;
const MAX_DESCRIPTION_CHARS: usize = 1_000;
const MAX_FILES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    ListAgents,
    CreateUpload,
    StartConversation,
    SendMessage,
    WaitForReply,
    ListConversations,
    Interrupt,
}

const TOOLS: [(Tool, &str); 7] = [
    (Tool::ListAgents, "list_agents"),
    (Tool::CreateUpload, "create_upload"),
    (Tool::StartConversation, "start_conversation"),
    (Tool::SendMessage, "send_message"),
    (Tool::WaitForReply, "wait_for_reply"),
    (Tool::ListConversations, "list_conversations"),
    (Tool::Interrupt, "interrupt"),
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
                Tool::ListAgents | Tool::WaitForReply | Tool::ListConversations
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
    let conversation_id = json!({"type": "string", "description": "As another tool returned it."});
    let wait_seconds = json!({
        "type": "integer", "minimum": 0, "maximum": MAX_WAIT_SECONDS, "default": MAX_WAIT_SECONDS,
        "description": "How long to wait for the agent. With 0 it works while you do something else.",
    });
    let files = json!({
        "type": "array", "items": {"type": "string"}, "maxItems": MAX_FILES,
        "description": "`file_id`s of uploads (create_upload). The agent finds the files in its sandbox.",
    });
    match tool {
        Tool::ListAgents => (
            "Lists the agents you can talk to: what each is for, its model, and where that model processes data \
             (`eu`, `us`, `global` or a region).",
            json!({}),
            &[],
        ),
        Tool::CreateUpload => (
            "Returns an address to upload files to that an agent is to work with. Upload each file with `curl`, then \
             name the returned `file_id`s in start_conversation or send_message. Files an agent shares come as \
             download links with its reply.",
            json!({}),
            &[],
        ),
        Tool::StartConversation => (
            "Starts a new conversation with an agent and waits for its reply. If the agent is still working when the \
             wait ends, the result says how to go on waiting with wait_for_reply; do not start the conversation \
             again.",
            json!({
                "agent": {"type": "string", "description": "ID or name from list_agents."},
                "message": {
                    "type": "string",
                    "description": "The task, with all the context the agent needs: it sees nothing else of yours.",
                },
                "files": files,
                "title": {"type": "string", "description": "A few words that help your user find it later."},
                "wait_seconds": wait_seconds,
            }),
            &["agent", "message"],
        ),
        Tool::SendMessage => (
            "Sends a further message to a conversation and waits for the reply. The agent remembers everything said \
             in the conversation. While it is working, it reads the message at the end of its turn.",
            json!({
                "conversation_id": conversation_id,
                "message": {"type": "string"},
                "files": files,
                "wait_seconds": wait_seconds,
            }),
            &["conversation_id", "message"],
        ),
        Tool::WaitForReply => (
            "Waits until the agent has finished its turn or needs a person, and returns its reply; call it again \
             while the state is `working`. With wait_seconds 0 it only looks.",
            json!({
                "conversation_id": conversation_id,
                "after": {
                    "type": "integer", "minimum": 0,
                    "description": "`after` of the previous result: leaves out what you have seen already.",
                },
                "wait_seconds": wait_seconds,
            }),
            &["conversation_id"],
        ),
        Tool::ListConversations => (
            "Lists the conversations your user started, here or in the web app, newest first.",
            json!({
                "limit": {
                    "type": "integer", "minimum": 1, "maximum": MAX_LIST_LENGTH, "default": LIST_LENGTH,
                },
            }),
            &[],
        ),
        Tool::Interrupt => (
            "Stops what the agent is doing at the moment. The conversation stays and can be continued with \
             send_message; a message the agent has not read yet starts its next turn.",
            json!({"conversation_id": conversation_id}),
            &["conversation_id"],
        ),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoInput {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartInput {
    agent: String,
    message: String,
    #[serde(default)]
    files: Vec<String>,
    title: Option<String>,
    wait_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendInput {
    conversation_id: String,
    message: String,
    #[serde(default)]
    files: Vec<String>,
    wait_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WaitInput {
    conversation_id: String,
    after: Option<i64>,
    wait_seconds: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListInput {
    limit: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InterruptInput {
    conversation_id: String,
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
        Tool::ListAgents => {
            let NoInput {} = read(arguments)?;
            Ok(vec![pretty(&agents(state, access).await?)])
        }
        Tool::CreateUpload => {
            let NoInput {} = read(arguments)?;
            if !access.has_anywhere(&[Right::Run]) {
                return Err(ApiError::new(
                    ErrorKind::PermissionError,
                    "You have no workspace to start agents in.",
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
        Tool::StartConversation => {
            let input: StartInput = read(arguments)?;
            let content = message(&input.message)?;
            let deployment = find_agent(state, access, &input.agent).await?;
            if !input.files.is_empty() {
                let AgentRef { id, version } = &deployment.spec.agent;
                let agent = state.engine.agent(id, *version).await?;
                check_sandbox(
                    &agent
                        .ok_or_else(|| Error::not_found("the agent"))?
                        .spec
                        .tools,
                )?;
            }
            let from = SessionStart {
                deployment_id: deployment.id,
                title: input.title,
                content,
            };
            let uploads = uploads(state, input.files).await?;
            let session = start(state, access, from, uploads).await?;
            conversation::follow(state, &session.id, None, wait(input.wait_seconds)).await
        }
        Tool::SendMessage => {
            let input: SendInput = read(arguments)?;
            let content = message(&input.message)?;
            let id = &input.conversation_id;
            let session = conversation(state, access, id, Use::Write).await?;
            if !input.files.is_empty() {
                check_sandbox(&session.agent.tools)?;
            }
            let uploads = uploads(state, input.files).await?;
            let mut content = from_person(content);
            content.extend(uploads.notice);
            let message = IncomingEvent::Message { content };
            let sender = access.person();
            state
                .db
                .send_from(id, Some(&sender), vec![message], &uploads.ids)
                .await?;
            conversation::follow(state, id, None, wait(input.wait_seconds)).await
        }
        Tool::WaitForReply => {
            let input: WaitInput = read(arguments)?;
            let limit = wait(input.wait_seconds);
            let id = &input.conversation_id;
            conversation(state, access, id, Use::Read).await?;
            conversation::follow(state, id, input.after, limit).await
        }
        Tool::ListConversations => {
            let input: ListInput = read(arguments)?;
            let limit = input.limit.unwrap_or(LIST_LENGTH).clamp(1, MAX_LIST_LENGTH);
            Ok(vec![pretty(&conversations(state, access, limit).await?)])
        }
        Tool::Interrupt => {
            let input: InterruptInput = read(arguments)?;
            let id = &input.conversation_id;
            conversation(state, access, id, Use::Write).await?;
            let sender = access.person();
            state
                .db
                .send_from(id, Some(&sender), vec![IncomingEvent::Interrupt {}], &[])
                .await?;
            conversation::follow(state, id, None, INTERRUPT_WAIT).await
        }
    }
}

#[derive(Clone, Copy)]
enum Use {
    Read,
    Write,
}

/// The conversation, for who may use it this way: the rules are those of the API's sessions, and its deployment
/// has to be one that local agents reach, also when the session was started elsewhere.
async fn conversation(
    state: &AppState,
    access: &Access,
    id: &str,
    wanted: Use,
) -> ApiResult<Session> {
    let found = state.db.session(id).await?;
    let checked = match wanted {
        Use::Read => access.readable(found),
        Use::Write => access.continuable(found),
    };
    let session = checked.map_err(|error| match error.kind() {
        ErrorKind::NotFoundError => Error::not_found("the conversation").into(),
        _ => error,
    })?;
    let deployment = match &session.deployment_id {
        Some(deployment_id) => state.db.deployment(deployment_id).await?,
        None => None,
    };
    if deployment.is_some_and(|deployment| deployment.spec.for_local_agents) {
        return Ok(session);
    }
    Err(ApiError::new(
        ErrorKind::PermissionError,
        format!(
            "This conversation's agent is not open to local agents. Its person can go on in the web app: {}",
            page_of(state, &session.id)
        ),
    ))
}

fn read<T: DeserializeOwned>(arguments: Value) -> ApiResult<T> {
    serde_json::from_value(arguments)
        .map_err(|error| ApiError::invalid(format!("The arguments do not fit: {error}")))
}

fn message(text: &str) -> ApiResult<Vec<ContentBlock>> {
    if text.trim().is_empty() {
        return Err(ApiError::invalid("message: it is empty"));
    }
    Ok(vec![ContentBlock::text(text)])
}

/// Only tools of the sandbox can open files.
fn check_sandbox(tools: &[agent::Tool]) -> ApiResult<()> {
    if tools
        .iter()
        .any(|tool| matches!(tool, agent::Tool::AgentToolset { .. }))
    {
        return Ok(());
    }
    Err(ApiError::invalid(
        "files: this agent has no sandbox, so it cannot open files",
    ))
}

async fn uploads(state: &AppState, ids: Vec<String>) -> ApiResult<Uploads> {
    if ids.len() > MAX_FILES {
        return Err(ApiError::invalid(format!("files: at most {MAX_FILES}")));
    }
    let notice = match ids.is_empty() {
        true => None,
        false => Some(state.engine.describe_uploads(&ids).await?),
    };
    Ok(Uploads { ids, notice })
}

fn wait(seconds: Option<u64>) -> Duration {
    Duration::from_secs(seconds.unwrap_or(MAX_WAIT_SECONDS).min(MAX_WAIT_SECONDS))
}

/// Facts for the local agent. People wrote some of these texts; inside JSON they cannot pass for anything else.
pub fn pretty(value: &Value) -> String {
    format!("{:#}", neutralise_json(value))
}

/// The deployments the person's local agent may start sessions from, sorted by name: those that are open to local
/// agents, in the workspaces where the person may run agents.
async fn startable(state: &AppState, access: &Access) -> ApiResult<Vec<Deployment>> {
    let mut deployments = state.engine.deployments().await?;
    deployments.retain(|deployment| deployment.spec.for_local_agents);
    Ok(access.only(deployments, &[Right::Run], None))
}

async fn agents(state: &AppState, access: &Access) -> ApiResult<Value> {
    // the agents are worth showing without the models
    let models = state.models.list().await.unwrap_or_else(|error| {
        tracing::warn!(%error, "the models could not be listed");
        Vec::new()
    });
    let models: HashMap<String, Value> = models
        .into_iter()
        .map(|model| (model.id.clone(), json!(model.processing)))
        .collect();
    let workspaces: HashMap<String, String> = state
        .db
        .spaces()
        .await?
        .into_iter()
        .map(|space| (space.id, space.spec.name))
        .collect();
    let mut agents = Vec::new();
    for Deployment {
        id, space_id, spec, ..
    } in startable(state, access).await?
    {
        let agent = state
            .engine
            .agent(&spec.agent.id, spec.agent.version)
            .await?
            .ok_or_else(|| Error::not_found("the agent"))?;
        let description = spec.description.or(agent.spec.description);
        let model = agent.spec.model.id;
        agents.push(json!({
            "id": id,
            "name": spec.name,
            "workspace": workspaces.get(&space_id),
            "description": description.map(|text| clip(&text, MAX_DESCRIPTION_CHARS)),
            "processing": models.get(&model).map_or_else(|| json!("unknown"), place),
            "model": model,
        }));
    }
    Ok(json!({"agents": agents}))
}

/// `eu`, `us`, `global`, or the region's name.
fn place(processing: &Value) -> Value {
    let name = &processing["name"];
    if name.is_string() {
        name.clone()
    } else {
        processing["type"].clone()
    }
}

/// The deployment with this ID or name, among those the person may start. A name can stand for one in each
/// workspace; then only the ID tells them apart.
async fn find_agent(state: &AppState, access: &Access, wanted: &str) -> ApiResult<Deployment> {
    let name = wanted.trim().to_lowercase();
    let mut matching: Vec<Deployment> = startable(state, access)
        .await?
        .into_iter()
        .filter(|known| known.id == wanted.trim() || known.spec.name.to_lowercase() == name)
        .collect();
    if matching.len() > 1 {
        return Err(ApiError::invalid(
            "agent: several workspaces have an agent with this name; use its ID (list_agents lists them)",
        ));
    }
    Ok(matching.pop().ok_or_else(|| {
        Error::not_found("an agent with this ID or name (list_agents lists them)")
    })?)
}

/// The person's own conversations, where they may still run agents, with agents that are open to local agents.
async fn conversations(state: &AppState, access: &Access, limit: i64) -> ApiResult<Value> {
    let open = state.db.deployments(true).await?.into_iter();
    let open = open.filter(|deployment| deployment.spec.for_local_agents);
    let filter = SessionFilter {
        visible: access.visible_sessions(),
        created_by_id: Some(access.identity.id.clone()),
        deployment_ids: Some(open.map(|deployment| deployment.id).collect()),
        limit,
        ..SessionFilter::default()
    };
    let conversations: Vec<Value> = state
        .db
        .sessions(&filter)
        .await?
        .into_iter()
        .map(|session| {
            json!({
                "conversation_id": session.id,
                "agent": session.agent.name,
                "title": session.title,
                "state": state_of(&session),
                "started_at": session.created_at,
                "last_change_at": session.updated_at,
                "link": page_of(state, &session.id),
            })
        })
        .collect();
    Ok(json!({"conversations": conversations}))
}

//! Agents: reading them, writing to them, and answering what they ask.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use switchboard_core::{
    Error,
    agent::Agent,
    card::Card,
    channel::Channel,
    event::Event,
    message::{CardAction, NewMessage, Sender},
    repeat::Loop,
    service::{AgentService, EventQuery, Order, Registration},
    setup::{Deviations, Setup},
};
use switchboard_db::agents::{AgentWithSetup, By};
use utoipa::{IntoParams, ToSchema};

use super::{DONE, List, crews::MessageInput, files::check_uploads};
use crate::{
    AppState,
    access::{Access, CONFIGURE},
    error::{ApiResult, Body, Failures, Ids, Params},
};

const WHAT: &str = "the agent";

/// What an agent works with, and how that came about: everything as it was at the revision.
#[derive(Debug, Serialize, ToSchema)]
pub struct AgentSetup {
    pub name: String,
    pub setup: Setup,
    /// What it would work with without its own deviations; `null` for an agent whose deviations are all it has.
    #[schema(required = true)]
    pub inherited: Option<Setup>,
    pub deviations: Deviations,
    /// Counts the changes of the agent; what an update is based on.
    pub revision: i32,
}

impl From<AgentWithSetup> for AgentSetup {
    fn from(found: AgentWithSetup) -> Self {
        let agent = found.agent;
        Self {
            name: agent.name,
            setup: found.setup,
            inherited: found.inherited,
            deviations: agent.deviations,
            revision: agent.revision,
        }
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AgentUpdate {
    /// The revision that was changed. When the agent has another one by now, nothing is saved.
    pub based_on: i32,
    pub name: String,
    /// Replaces all deviations the agent has.
    pub deviations: Deviations,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum EventOrder {
    #[default]
    OldestFirst,
    NewestFirst,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EventParams {
    /// Only events after this one.
    pub after_seq: Option<i64>,
    /// Only events before this one.
    pub before_seq: Option<i64>,
    /// Only these types, separated by commas.
    pub types: Option<String>,
    #[serde(default)]
    #[param(inline)]
    pub order: EventOrder,
    /// At most 1000, which is also the default.
    pub limit: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct Sent {
    /// The event that shows the message.
    pub event_id: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct Click {
    /// The version of the card that was clicked. When the card has another one by now, the click does not count.
    pub version: i32,
    /// The data of the action, with the values of the card's inputs.
    pub data: Map<String, Value>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct Decision {
    pub allowed: bool,
    /// What the agent is told together with the decision.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PlacesQuery {
    /// Also the places of everyone below it.
    #[serde(default)]
    pub with_below: bool,
}

/// Where an agent can be reached besides Switchboard.
#[derive(Debug, Serialize, ToSchema)]
pub struct Places {
    /// The channels that belong to it.
    pub channels: Vec<Channel>,
    /// The threads it is registered for.
    pub threads: Vec<Registration>,
}

/// The agent, for who may read it.
async fn readable(state: &AppState, access: &Access, id: &str) -> ApiResult<Agent> {
    access.readable(state.db.agent(id).await?)
}

/// The agent, for who may write to it.
async fn writable(state: &AppState, access: &Access, id: &str) -> ApiResult<Agent> {
    access.writable(state.db.agent(id).await?)
}

/// An agent. Its deviations are left out for people who may not configure the workspace.
#[utoipa::path(get, path = "/v1/agents/{id}", tag = "agents", operation_id = "get_agent",
    params(("id" = String, Path)), responses((status = 200, body = Agent), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Agent>> {
    let agent = readable(&state, &access, &id).await?;
    Ok(Json(access.shown(agent)))
}

/// Deletes the agent and everyone below it with everything they stored. For who started it, and with `configure`.
#[utoipa::path(delete, path = "/v1/agents/{id}", tag = "agents", operation_id = "delete_agent",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    access.deletable(state.db.agent(&id).await?)?;
    state.engine.delete(&id).await?;
    Ok(DONE)
}

#[utoipa::path(get, path = "/v1/agents/{id}/setup", tag = "agents", operation_id = "get_agent_setup",
    params(("id" = String, Path)), responses((status = 200, body = AgentSetup), Failures))]
pub async fn setup(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<AgentSetup>> {
    let found = state.db.agent(&id).await?;
    access.check(found, CONFIGURE, WHAT, "reading setups")?;
    Ok(Json(state.db.agent_with_setup(&id).await?.into()))
}

/// Changes the agent's name and how it differs from its source. The agents below it inherit that.
#[utoipa::path(put, path = "/v1/agents/{id}", tag = "agents", operation_id = "update_agent",
    params(("id" = String, Path)), request_body = AgentUpdate,
    responses((status = 200, body = AgentSetup), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(update): Body<AgentUpdate>,
) -> ApiResult<Json<AgentSetup>> {
    let found = state.db.agent(&id).await?;
    access.check(found, CONFIGURE, WHAT, "changing setups")?;
    let saved = state
        .db
        .update_agent(
            &id,
            &update.name,
            &update.deviations,
            Some(update.based_on),
            By::Outside,
        )
        .await?;
    Ok(Json(saved.into()))
}

/// Sends the agent a message. It is always taken: an agent that works reads it between two steps.
#[utoipa::path(post, path = "/v1/agents/{id}/messages", tag = "agents", operation_id = "send_message",
    params(("id" = String, Path)), request_body = MessageInput,
    responses((status = 201, body = Sent), Failures))]
pub async fn send(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(message): Body<MessageInput>,
) -> ApiResult<(StatusCode, Json<Sent>)> {
    let agent = writable(&state, &access, &id).await?;
    let sender = Sender::Person {
        person: access.person(),
    };
    let event_id = send_as(&state, &access, &agent, message, sender).await?;
    Ok((StatusCode::CREATED, Json(Sent { event_id })))
}

/// Sends a message to an agent the person may write to; `sender` says on which way it came.
pub async fn send_as(
    state: &AppState,
    access: &Access,
    agent: &Agent,
    message: MessageInput,
    sender: Sender,
) -> ApiResult<String> {
    check_uploads(state, access, &message.file_ids, Some(&agent.id)).await?;
    let message = NewMessage {
        file_ids: message.file_ids,
        ..NewMessage::text(sender, message.text)
    };
    Ok(state.engine.send(&agent.id, message).await?)
}

/// Halts the agent and everyone below it until each of them gets a message again.
#[utoipa::path(post, path = "/v1/agents/{id}/stop", tag = "agents", operation_id = "stop_agent",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn stop(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    writable(&state, &access, &id).await?;
    state.engine.stop(&id).await?;
    Ok(DONE)
}

/// The log of an agent.
#[utoipa::path(get, path = "/v1/agents/{id}/events", tag = "agents", operation_id = "list_events",
    params(("id" = String, Path), EventParams), responses((status = 200, body = List<Event>), Failures))]
pub async fn events(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(params): Params<EventParams>,
) -> ApiResult<Json<List<Event>>> {
    readable(&state, &access, &id).await?;
    let types = params.types.as_deref().unwrap_or_default().split(',');
    let query = EventQuery {
        after_seq: params.after_seq,
        before_seq: params.before_seq,
        types: types
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty())
            .collect(),
        order: match params.order {
            EventOrder::OldestFirst => Order::OldestFirst,
            EventOrder::NewestFirst => Order::NewestFirst,
        },
        limit: params.limit.unwrap_or_default(),
    };
    let data = state.db.events(&id, &query).await?;
    Ok(Json(List { data }))
}

/// The messages the agent set to come back.
#[utoipa::path(get, path = "/v1/agents/{id}/loops", tag = "agents", operation_id = "list_loops",
    params(("id" = String, Path)), responses((status = 200, body = List<Loop>), Failures))]
pub async fn loops(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Loop>>> {
    readable(&state, &access, &id).await?;
    let data = state.db.loops(&[id]).await?;
    Ok(Json(List { data }))
}

#[utoipa::path(delete, path = "/v1/agents/{id}/loops/{loop_id}", tag = "agents", operation_id = "end_loop",
    params(("id" = String, Path), ("loop_id" = String, Path)), responses((status = 204), Failures))]
pub async fn end_loop(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids((id, loop_id)): Ids<(String, String)>,
) -> ApiResult<StatusCode> {
    writable(&state, &access, &id).await?;
    if !state.db.end_loop(&id, &loop_id, By::Outside).await? {
        return Err(Error::not_found("the loop").into());
    }
    Ok(DONE)
}

/// The cards in the agent's conversation as they are now.
#[utoipa::path(get, path = "/v1/agents/{id}/cards", tag = "agents", operation_id = "list_cards",
    params(("id" = String, Path)), responses((status = 200, body = List<Card>), Failures))]
pub async fn cards(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Card>>> {
    readable(&state, &access, &id).await?;
    let data = state.db.cards(&id).await?;
    Ok(Json(List { data }))
}

/// Answers a card. The first click on its current version counts, until the agent changes the card.
#[utoipa::path(post, path = "/v1/agents/{id}/cards/{card_id}/click", tag = "agents", operation_id = "click_card",
    params(("id" = String, Path), ("card_id" = String, Path)), request_body = Click,
    responses((status = 201, body = Sent), Failures))]
pub async fn click(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids((id, card_id)): Ids<(String, String)>,
    Body(click): Body<Click>,
) -> ApiResult<(StatusCode, Json<Sent>)> {
    writable(&state, &access, &id).await?;
    let action = CardAction {
        card_id,
        data: Value::Object(click.data),
    };
    // who clicked is who is signed in, whatever the data say
    let event_id = state
        .engine
        .click_card(&id, action, click.version, &access.person())
        .await?;
    Ok((StatusCode::CREATED, Json(Sent { event_id })))
}

/// Decides about a tool call that waits for a person. The first decision counts.
#[utoipa::path(post, path = "/v1/agents/{id}/calls/{call_id}/decision", tag = "agents",
    operation_id = "decide_call", params(("id" = String, Path), ("call_id" = String, Path)),
    request_body = Decision, responses((status = 204), Failures))]
pub async fn decide(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids((id, call_id)): Ids<(String, String)>,
    Body(decision): Body<Decision>,
) -> ApiResult<StatusCode> {
    writable(&state, &access, &id).await?;
    let person = access.person();
    let note = decision.note.as_deref();
    state
        .db
        .decide_call(&id, &call_id, decision.allowed, &person, note)
        .await?;
    tracing::info!(agent = %id, call = %call_id, allowed = decision.allowed, "a call was decided");
    Ok(DONE)
}

/// The channels of the agent and the threads it is registered for, on request with those of everyone below it.
#[utoipa::path(get, path = "/v1/agents/{id}/places", tag = "agents", operation_id = "get_places",
    params(("id" = String, Path), PlacesQuery), responses((status = 200, body = Places), Failures))]
pub async fn places(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(PlacesQuery { with_below }): Params<PlacesQuery>,
) -> ApiResult<Json<Places>> {
    let agent = readable(&state, &access, &id).await?;
    let mut ids = vec![id];
    if with_below {
        // callers come before those they started
        for agent in state
            .db
            .agents_of_crews(std::slice::from_ref(&agent.crew_id))
            .await?
        {
            if agent.caller_id.is_some_and(|caller| ids.contains(&caller)) {
                ids.push(agent.id);
            }
        }
    }
    let mut channels = state.db.channels_of_crew(&agent.crew_id).await?;
    channels.retain(|channel| channel.agent_id.as_ref().is_some_and(|id| ids.contains(id)));
    let mut threads = Vec::new();
    for integration in &state.integrations {
        threads.extend(integration.registrations(&ids).await?);
    }
    Ok(Json(Places { channels, threads }))
}

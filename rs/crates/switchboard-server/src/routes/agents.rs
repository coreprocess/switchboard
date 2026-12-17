//! Agents and their versions.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::{
    Error,
    agent::{Agent, AgentSpec},
};
use utoipa::{IntoParams, ToSchema};

use super::{Archived, DONE, List};
use crate::{
    AppState,
    error::{ApiResult, Body, Failures, Ids, Params},
};

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Version {
    /// The newest one when absent.
    pub version: Option<i32>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct AgentUpdate {
    /// The version the change is based on; refused when there is a newer one.
    pub version: i32,
    #[serde(flatten)]
    pub spec: AgentSpec,
}

#[utoipa::path(get, path = "/v1/agents", tag = "agents", operation_id = "list_agents", params(Archived),
    responses((status = 200, body = List<Agent>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Agent>>> {
    let data = state.db.agents(query.include_archived).await?;
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/agents", tag = "agents", operation_id = "create_agent", request_body = AgentSpec,
    responses((status = 201, body = Agent), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(spec): Body<AgentSpec>,
) -> ApiResult<(StatusCode, Json<Agent>)> {
    let agent = state.db.create_agent(&spec).await?;
    Ok((StatusCode::CREATED, Json(agent)))
}

#[utoipa::path(get, path = "/v1/agents/{id}", tag = "agents", operation_id = "get_agent",
    params(("id" = String, Path), Version), responses((status = 200, body = Agent), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Params(query): Params<Version>,
) -> ApiResult<Json<Agent>> {
    let agent = state.db.agent(&id, query.version).await?;
    Ok(Json(agent.ok_or_else(|| Error::not_found("the agent"))?))
}

/// All versions, newest first.
#[utoipa::path(get, path = "/v1/agents/{id}/versions", tag = "agents", operation_id = "list_agent_versions",
    params(("id" = String, Path)), responses((status = 200, body = List<Agent>), Failures))]
pub async fn versions(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Agent>>> {
    let data = state.db.agent_versions(&id).await?;
    Ok(Json(List { data }))
}

/// Saves a new version; nothing changes when it equals the current one.
#[utoipa::path(put, path = "/v1/agents/{id}", tag = "agents", operation_id = "update_agent",
    params(("id" = String, Path)), request_body = AgentUpdate,
    responses((status = 200, body = Agent), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(update): Body<AgentUpdate>,
) -> ApiResult<Json<Agent>> {
    let agent = state
        .db
        .update_agent(&id, update.version, &update.spec)
        .await?;
    Ok(Json(agent))
}

#[utoipa::path(post, path = "/v1/agents/{id}/archive", tag = "agents", operation_id = "archive_agent",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn archive(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.archive_agent(&id).await?;
    Ok(DONE)
}

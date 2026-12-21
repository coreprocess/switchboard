//! Agents and their versions.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::agent::{Agent, AgentSpec};
use utoipa::{IntoParams, ToSchema};

use super::{Archived, DONE, List};
use crate::{
    AppState,
    access::{Access, CONFIGURE},
    error::{ApiResult, Body, Failures, Ids, Params},
};

const WHAT: &str = "the agent";
const READING: &str = "reading agents";
const CHANGING: &str = "changing agents";

#[derive(Debug, Deserialize, ToSchema)]
pub struct AgentCreate {
    /// The workspace the agent belongs to.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: AgentSpec,
}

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
    access: Access,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Agent>>> {
    let agents = state.db.agents(query.include_archived).await?;
    let data = access.only(agents, CONFIGURE, query.space_id.as_deref());
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/agents", tag = "agents", operation_id = "create_agent", request_body = AgentCreate,
    responses((status = 201, body = Agent), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<AgentCreate>,
) -> ApiResult<(StatusCode, Json<Agent>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    let agent = state.db.create_agent(&new.space_id, &new.spec).await?;
    Ok((StatusCode::CREATED, Json(agent)))
}

#[utoipa::path(get, path = "/v1/agents/{id}", tag = "agents", operation_id = "get_agent",
    params(("id" = String, Path), Version), responses((status = 200, body = Agent), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(query): Params<Version>,
) -> ApiResult<Json<Agent>> {
    let agent = state.db.agent(&id, query.version).await?;
    Ok(Json(access.check(agent, CONFIGURE, WHAT, READING)?))
}

/// All versions, newest first.
#[utoipa::path(get, path = "/v1/agents/{id}/versions", tag = "agents", operation_id = "list_agent_versions",
    params(("id" = String, Path)), responses((status = 200, body = List<Agent>), Failures))]
pub async fn versions(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Agent>>> {
    access.check(state.db.agent(&id, None).await?, CONFIGURE, WHAT, READING)?;
    let data = state.db.agent_versions(&id).await?;
    Ok(Json(List { data }))
}

/// Saves a new version; nothing changes when it equals the current one.
#[utoipa::path(put, path = "/v1/agents/{id}", tag = "agents", operation_id = "update_agent",
    params(("id" = String, Path)), request_body = AgentUpdate,
    responses((status = 200, body = Agent), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(update): Body<AgentUpdate>,
) -> ApiResult<Json<Agent>> {
    access.check(state.db.agent(&id, None).await?, CONFIGURE, WHAT, CHANGING)?;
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
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    access.check(state.db.agent(&id, None).await?, CONFIGURE, WHAT, CHANGING)?;
    state.db.archive_agent(&id).await?;
    Ok(DONE)
}

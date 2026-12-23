//! Environments: packages, network, tools and MCP servers. Their credentials are in `credentials`.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::{
    Timestamp,
    environment::{Environment, EnvironmentSpec, Networking},
    profession::Affected,
};
use switchboard_db::setups::Used;
use utoipa::ToSchema;

use super::{DONE, List, Within, credentials::check_kind};
use crate::{
    AppState,
    access::{Access, CONFIGURE},
    error::{ApiResult, Body, Failures, Ids, Params},
};

const WHAT: &str = "the environment";
const READING: &str = "reading environments";
const CHANGING: &str = "changing environments";

#[derive(Debug, Deserialize, ToSchema)]
pub struct EnvironmentCreate {
    /// The workspace the environment belongs to.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: EnvironmentSpec,
}

/// A sandbox that reaches every host can carry anything anywhere: opening the network is for admins.
fn check_network(access: &Access, spec: &EnvironmentSpec) -> ApiResult<()> {
    match spec.networking {
        Networking::Unrestricted => {
            access.require_admin("save an environment with an unrestricted network")
        }
        Networking::Limited { .. } => Ok(()),
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct EnvironmentUpdate {
    /// The `updated_at` the change is based on; refused when someone saved since.
    pub expected_updated_at: Timestamp,
    #[serde(flatten)]
    pub spec: EnvironmentSpec,
}

#[utoipa::path(get, path = "/v1/environments", tag = "environments", operation_id = "list_environments", params(Within),
    responses((status = 200, body = List<Environment>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(query): Params<Within>,
) -> ApiResult<Json<List<Environment>>> {
    let environments = state.db.environments().await?;
    let data = access.only(environments, CONFIGURE, query.space_id.as_deref());
    Ok(Json(List { data }))
}

/// Only admins save an environment whose network is unrestricted.
#[utoipa::path(post, path = "/v1/environments", tag = "environments", operation_id = "create_environment", request_body = EnvironmentCreate,
    responses((status = 201, body = Environment), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<EnvironmentCreate>,
) -> ApiResult<(StatusCode, Json<Environment>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    check_network(&access, &new.spec)?;
    let created = state
        .db
        .create_environment(&new.space_id, &new.spec)
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(get, path = "/v1/environments/{id}", tag = "environments", operation_id = "get_environment",
    params(("id" = String, Path)), responses((status = 200, body = Environment), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Environment>> {
    let found = state.db.environment(&id).await?;
    Ok(Json(access.check(found, CONFIGURE, WHAT, READING)?))
}

/// Replaces everything that can be configured, for every agent that works in the environment. Only admins save one
/// whose network is unrestricted.
#[utoipa::path(put, path = "/v1/environments/{id}", tag = "environments", operation_id = "update_environment",
    params(("id" = String, Path)), request_body = EnvironmentUpdate,
    responses((status = 200, body = Environment), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(update): Body<EnvironmentUpdate>,
) -> ApiResult<Json<Environment>> {
    let found = state.db.environment(&id).await?;
    access.check(found, CONFIGURE, WHAT, CHANGING)?;
    check_network(&access, &update.spec)?;
    let saved = state
        .db
        .update_environment(&id, update.expected_updated_at, &update.spec)
        .await?;
    Ok(Json(saved))
}

/// Deletes the environment with its credentials; refused while a profession or an agent works in it. One with a
/// credential only admins change is deleted by an admin.
#[utoipa::path(delete, path = "/v1/environments/{id}", tag = "environments", operation_id = "delete_environment",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    let found = state.db.environment(&id).await?;
    access.check(found, CONFIGURE, WHAT, CHANGING)?;
    for credential in state.db.credentials(&id).await? {
        check_kind(&access, &credential.auth)?;
    }
    state.db.delete_environment(&id).await?;
    Ok(DONE)
}

/// Who works with it now: whom a change reaches.
#[utoipa::path(get, path = "/v1/environments/{id}/affected", tag = "environments", operation_id = "get_affected_by_environment",
    params(("id" = String, Path)), responses((status = 200, body = Affected), Failures))]
pub async fn affected(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Affected>> {
    let space_id = access
        .check(state.db.environment(&id).await?, CONFIGURE, WHAT, READING)?
        .space_id;
    let affected = state.db.affected(&space_id, Used::Environment(&id)).await?;
    Ok(Json(affected))
}

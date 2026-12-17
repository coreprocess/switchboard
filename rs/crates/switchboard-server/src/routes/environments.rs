//! Environments: packages and network of the sandboxes.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::{
    Error, Timestamp,
    environment::{Environment, EnvironmentSpec},
};
use utoipa::ToSchema;

use super::{Archived, DONE, List};
use crate::{
    AppState,
    error::{ApiResult, Body, Failures, Ids, Params},
};

#[derive(Debug, Deserialize, ToSchema)]
pub struct EnvironmentUpdate {
    /// The `updated_at` the change is based on; refused when someone saved since. Without it, the environment is
    /// replaced whatever it holds now.
    #[serde(default)]
    pub expected_updated_at: Option<Timestamp>,
    #[serde(flatten)]
    pub spec: EnvironmentSpec,
}

#[utoipa::path(get, path = "/v1/environments", tag = "environments", operation_id = "list_environments", params(Archived),
    responses((status = 200, body = List<Environment>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Environment>>> {
    let data = state.db.environments(query.include_archived).await?;
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/environments", tag = "environments", operation_id = "create_environment", request_body = EnvironmentSpec,
    responses((status = 201, body = Environment), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(spec): Body<EnvironmentSpec>,
) -> ApiResult<(StatusCode, Json<Environment>)> {
    let created = state.db.create_environment(&spec).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(get, path = "/v1/environments/{id}", tag = "environments", operation_id = "get_environment",
    params(("id" = String, Path)), responses((status = 200, body = Environment), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Environment>> {
    let found = state.db.environment(&id).await?;
    Ok(Json(
        found.ok_or_else(|| Error::not_found("the environment"))?,
    ))
}

/// Replaces everything that can be configured. Sessions that exist keep what they started with.
#[utoipa::path(put, path = "/v1/environments/{id}", tag = "environments", operation_id = "update_environment",
    params(("id" = String, Path)), request_body = EnvironmentUpdate,
    responses((status = 200, body = Environment), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(update): Body<EnvironmentUpdate>,
) -> ApiResult<Json<Environment>> {
    let saved = state
        .db
        .update_environment(&id, update.expected_updated_at, &update.spec)
        .await?;
    Ok(Json(saved))
}

#[utoipa::path(post, path = "/v1/environments/{id}/archive", tag = "environments", operation_id = "archive_environment",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn archive(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.archive_environment(&id).await?;
    Ok(DONE)
}

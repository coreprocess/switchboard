//! Environments: packages and network of the sandboxes.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use switchboard_core::{
    Error,
    environment::{Environment, EnvironmentSpec},
};

use super::{Archived, DONE, List};
use crate::{
    AppState,
    error::{ApiResult, Body, Failures, Ids, Params},
};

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
    params(("id" = String, Path)), request_body = EnvironmentSpec, responses((status = 200, body = Environment), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(spec): Body<EnvironmentSpec>,
) -> ApiResult<Json<Environment>> {
    Ok(Json(state.db.update_environment(&id, &spec).await?))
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

//! Deployments: what a session starts from.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::{
    Error, Timestamp,
    deployment::{Deployment, DeploymentSpec},
};
use utoipa::ToSchema;

use super::{Archived, DONE, List};
use crate::{
    AppState,
    error::{ApiResult, Body, Failures, Ids, Params},
};

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeploymentUpdate {
    /// The `updated_at` the change is based on; refused when someone saved since. Without it, the deployment is
    /// replaced whatever it holds now.
    #[serde(default)]
    pub expected_updated_at: Option<Timestamp>,
    #[serde(flatten)]
    pub spec: DeploymentSpec,
}

#[utoipa::path(get, path = "/v1/deployments", tag = "deployments", operation_id = "list_deployments", params(Archived),
    responses((status = 200, body = List<Deployment>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Deployment>>> {
    let data = state.db.deployments(query.include_archived).await?;
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/deployments", tag = "deployments", operation_id = "create_deployment", request_body = DeploymentSpec,
    responses((status = 201, body = Deployment), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(spec): Body<DeploymentSpec>,
) -> ApiResult<(StatusCode, Json<Deployment>)> {
    let created = state.db.create_deployment(&spec).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(get, path = "/v1/deployments/{id}", tag = "deployments", operation_id = "get_deployment",
    params(("id" = String, Path)), responses((status = 200, body = Deployment), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Deployment>> {
    let found = state.db.deployment(&id).await?;
    Ok(Json(
        found.ok_or_else(|| Error::not_found("the deployment"))?,
    ))
}

/// Replaces everything that can be configured. Sessions that exist keep what they started with.
#[utoipa::path(put, path = "/v1/deployments/{id}", tag = "deployments", operation_id = "update_deployment",
    params(("id" = String, Path)), request_body = DeploymentUpdate,
    responses((status = 200, body = Deployment), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(update): Body<DeploymentUpdate>,
) -> ApiResult<Json<Deployment>> {
    let saved = state
        .db
        .update_deployment(&id, update.expected_updated_at, &update.spec)
        .await?;
    Ok(Json(saved))
}

#[utoipa::path(post, path = "/v1/deployments/{id}/archive", tag = "deployments", operation_id = "archive_deployment",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn archive(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.archive_deployment(&id).await?;
    Ok(DONE)
}

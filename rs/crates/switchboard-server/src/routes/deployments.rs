//! Deployments: what a session starts from.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::{
    Timestamp,
    content::ContentBlock,
    deployment::{Deployment, DeploymentSpec},
    session::Resource,
    space::Right,
};
use utoipa::ToSchema;

use super::{Archived, DONE, List, files::check_named};
use crate::{
    AppState,
    access::{Access, CONFIGURE, MEMBER},
    error::{ApiResult, Body, Failures, Ids, Params},
};

const WHAT: &str = "the deployment";
const CHANGING: &str = "changing deployments";

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeploymentCreate {
    /// The workspace the deployment belongs to; everything it names must be there, too.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: DeploymentSpec,
}

/// Everyone in a workspace sees its deployments; how they are configured is for those who configure.
fn shown_to(access: &Access, deployment: Deployment) -> Deployment {
    if access.has(&deployment.space_id, Right::Configure) {
        return deployment;
    }
    deployment.summary()
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct DeploymentUpdate {
    /// The `updated_at` the change is based on; refused when someone saved since. Without it, the deployment is
    /// replaced whatever it holds now.
    #[serde(default)]
    pub expected_updated_at: Option<Timestamp>,
    #[serde(flatten)]
    pub spec: DeploymentSpec,
}

/// The deployments of the person's workspaces. Vaults, resources and metadata are left out for people who may not
/// configure the workspace.
#[utoipa::path(get, path = "/v1/deployments", tag = "deployments", operation_id = "list_deployments", params(Archived),
    responses((status = 200, body = List<Deployment>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Deployment>>> {
    let deployments = state.db.deployments(query.include_archived).await?;
    let visible = access.only(deployments, MEMBER, query.space_id.as_deref());
    let data = visible
        .into_iter()
        .map(|deployment| shown_to(&access, deployment))
        .collect();
    Ok(Json(List { data }))
}

/// Only admins save a deployment that local agents can reach (`for_local_agents`).
#[utoipa::path(post, path = "/v1/deployments", tag = "deployments", operation_id = "create_deployment", request_body = DeploymentCreate,
    responses((status = 201, body = Deployment), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<DeploymentCreate>,
) -> ApiResult<(StatusCode, Json<Deployment>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    check_reach(&access, &new.spec)?;
    check_named(&state, &access, files_of(&new.spec), &[], None).await?;
    let created = state.db.create_deployment(&new.space_id, &new.spec).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

/// A deployment that local agents reach sends what its agent says to models outside Switchboard. Only admins
/// decide which deployments do, and only they change one that does: what it reaches is what leaves.
fn check_reach(access: &Access, spec: &DeploymentSpec) -> ApiResult<()> {
    if spec.for_local_agents {
        return access.require_admin("save a deployment that local agents can reach");
    }
    Ok(())
}

/// The files a deployment gives to its sessions: its resources, and what its first message shows.
fn files_of(spec: &DeploymentSpec) -> impl Iterator<Item = &str> {
    let resources = spec.resources.iter().filter_map(|resource| match resource {
        Resource::File { file_id, .. } => Some(file_id.as_str()),
        Resource::MemoryStore { .. } => None,
    });
    let shown = spec
        .initial_message
        .iter()
        .filter_map(ContentBlock::file_id);
    resources.chain(shown)
}

#[utoipa::path(get, path = "/v1/deployments/{id}", tag = "deployments", operation_id = "get_deployment",
    params(("id" = String, Path)), responses((status = 200, body = Deployment), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Deployment>> {
    let found = state.db.deployment(&id).await?;
    let deployment = access.check(found, MEMBER, WHAT, "reading deployments")?;
    Ok(Json(shown_to(&access, deployment)))
}

/// Replaces everything that can be configured. Sessions that exist keep what they started with. Only admins save
/// a deployment that local agents can reach (`for_local_agents`).
#[utoipa::path(put, path = "/v1/deployments/{id}", tag = "deployments", operation_id = "update_deployment",
    params(("id" = String, Path)), request_body = DeploymentUpdate,
    responses((status = 200, body = Deployment), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(update): Body<DeploymentUpdate>,
) -> ApiResult<Json<Deployment>> {
    let current = access.check(state.db.deployment(&id).await?, CONFIGURE, WHAT, CHANGING)?;
    check_reach(&access, &update.spec)?;
    let kept: Vec<&str> = files_of(&current.spec).collect();
    check_named(&state, &access, files_of(&update.spec), &kept, None).await?;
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
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    access.check(state.db.deployment(&id).await?, CONFIGURE, WHAT, CHANGING)?;
    state.db.archive_deployment(&id).await?;
    Ok(DONE)
}

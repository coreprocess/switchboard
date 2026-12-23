//! Workspaces, their members, and the people who can become members.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Error,
    space::{Member, Person, Rights, Space, SpaceSpec},
};
use utoipa::ToSchema;

use super::{DONE, List};
use crate::{
    AppState,
    access::Access,
    error::{ApiResult, Body, Failures, Ids},
    identity::Identity,
};

/// A workspace and what the person who asks may do in it. Its MCP servers are part of how it is configured: the
/// list is empty for who may not configure it.
#[derive(Debug, Serialize, ToSchema)]
pub struct SpaceView {
    #[serde(flatten)]
    pub space: Space,
    pub rights: Rights,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SpaceUpdate {
    /// The revision that was changed. When the workspace has another one by now, nothing is saved.
    pub based_on: i32,
    #[serde(flatten)]
    pub spec: SpaceSpec,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemberUpdate {
    /// What the member could do when the change was made; left out for someone who was no member. When this is not so
    /// any more, nothing is saved.
    pub based_on: Option<Rights>,
    #[serde(flatten)]
    pub rights: Rights,
}

/// The workspaces the person has a right in; all of them for admins.
#[utoipa::path(get, path = "/v1/spaces", tag = "spaces", operation_id = "list_spaces",
    responses((status = 200, body = List<SpaceView>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
) -> ApiResult<Json<List<SpaceView>>> {
    let spaces = state.db.spaces().await?;
    let data = spaces
        .into_iter()
        .map(|mut space| {
            let rights = access.rights_in(&space.id);
            if !rights.configure {
                space.spec.mcp_servers.clear();
            }
            SpaceView { space, rights }
        })
        .filter(|view| view.rights.any())
        .collect();
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/spaces", tag = "spaces", operation_id = "create_space", request_body = SpaceSpec,
    responses((status = 201, body = Space), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(spec): Body<SpaceSpec>,
) -> ApiResult<(StatusCode, Json<Space>)> {
    let space = state.db.create_space(&spec).await?;
    Ok((StatusCode::CREATED, Json(space)))
}

/// Changes the name, the MCP servers the workspace allows, and for how long agents that do nothing are kept. Agents
/// lose a server that is not allowed any more.
#[utoipa::path(put, path = "/v1/spaces/{id}", tag = "spaces", operation_id = "update_space",
    params(("id" = String, Path)), request_body = SpaceUpdate, responses((status = 200, body = Space), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(update): Body<SpaceUpdate>,
) -> ApiResult<Json<Space>> {
    let SpaceUpdate { based_on, spec } = update;
    Ok(Json(state.db.update_space(&id, based_on, &spec).await?))
}

/// Deletes a workspace that holds nothing any more.
#[utoipa::path(delete, path = "/v1/spaces/{id}", tag = "spaces", operation_id = "delete_space",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.delete_space(&id).await?;
    Ok(DONE)
}

/// The members of a workspace, sorted by name. Admins are not listed: they need no membership.
#[utoipa::path(get, path = "/v1/spaces/{id}/members", tag = "spaces", operation_id = "list_space_members",
    params(("id" = String, Path)), responses((status = 200, body = List<Member>), Failures))]
pub async fn members(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Member>>> {
    if state.db.space(&id).await?.is_none() {
        return Err(Error::not_found("the workspace").into());
    }
    let data = state.db.members(&id).await?;
    Ok(Json(List { data }))
}

/// Makes someone who signed in before a member, or changes what a member may do.
#[utoipa::path(put, path = "/v1/spaces/{id}/members/{person_id}", tag = "spaces", operation_id = "set_space_member",
    params(("id" = String, Path), ("person_id" = String, Path)), request_body = MemberUpdate,
    responses((status = 204), Failures))]
pub async fn set_member(
    State(state): State<Arc<AppState>>,
    identity: Identity,
    Ids((id, person_id)): Ids<(String, String)>,
    Body(update): Body<MemberUpdate>,
) -> ApiResult<StatusCode> {
    let MemberUpdate { based_on, rights } = update;
    state
        .db
        .set_member(&id, &person_id, based_on, rights, &identity.id)
        .await?;
    Ok(DONE)
}

/// Takes all rights in the workspace from a person.
#[utoipa::path(delete, path = "/v1/spaces/{id}/members/{person_id}", tag = "spaces",
    operation_id = "remove_space_member", params(("id" = String, Path), ("person_id" = String, Path)),
    responses((status = 204), Failures))]
pub async fn remove_member(
    State(state): State<Arc<AppState>>,
    Ids((id, person_id)): Ids<(String, String)>,
) -> ApiResult<StatusCode> {
    state.db.remove_member(&id, &person_id).await?;
    Ok(DONE)
}

/// Everyone who signed in at least once, sorted by name.
#[utoipa::path(get, path = "/v1/people", tag = "spaces", operation_id = "list_people",
    responses((status = 200, body = List<Person>), Failures))]
pub async fn people(State(state): State<Arc<AppState>>) -> ApiResult<Json<List<Person>>> {
    let data = state.db.people().await?;
    Ok(Json(List { data }))
}

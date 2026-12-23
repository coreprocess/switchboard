//! Professions and their versions. Saving one changes every agent that works with it, from its next step on.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::profession::{Affected, Profession, ProfessionSpec, ProfessionSummary};
use switchboard_db::setups::Used;
use utoipa::ToSchema;

use super::{DONE, List, Within};
use crate::{
    AppState,
    access::{Access, CONFIGURE, MEMBER},
    error::{ApiResult, Body, Failures, Ids, Params},
};

const READING: &str = "reading professions";
const CHANGING: &str = "changing professions";

#[derive(Debug, Deserialize, ToSchema)]
pub struct ProfessionCreate {
    /// The workspace the profession belongs to; everything it names must be there, too.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: ProfessionSpec,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct ProfessionUpdate {
    /// The version the change is based on; refused when there is a newer one.
    pub based_on: i32,
    #[serde(flatten)]
    pub spec: ProfessionSpec,
}

/// The profession, for who may configure its workspace.
async fn profession(
    state: &AppState,
    access: &Access,
    id: &str,
    doing: &str,
) -> ApiResult<Profession> {
    let found = state.db.profession(id).await?;
    access.check(found, CONFIGURE, "the profession", doing)
}

/// The professions of the person's workspaces: what one needs to choose one.
#[utoipa::path(get, path = "/v1/professions", tag = "professions", operation_id = "list_professions", params(Within),
    responses((status = 200, body = List<ProfessionSummary>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(query): Params<Within>,
) -> ApiResult<Json<List<ProfessionSummary>>> {
    let professions = state.db.professions().await?;
    let data = access
        .only(professions, MEMBER, query.space_id.as_deref())
        .into_iter()
        .map(ProfessionSummary::from)
        .collect();
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/professions", tag = "professions", operation_id = "create_profession",
    request_body = ProfessionCreate, responses((status = 201, body = Profession), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<ProfessionCreate>,
) -> ApiResult<(StatusCode, Json<Profession>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    let created = state
        .db
        .create_profession(&new.space_id, &new.spec, &access.person())
        .await?;
    Ok((StatusCode::CREATED, Json(created)))
}

#[utoipa::path(get, path = "/v1/professions/{id}", tag = "professions", operation_id = "get_profession",
    params(("id" = String, Path)), responses((status = 200, body = Profession), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Profession>> {
    Ok(Json(profession(&state, &access, &id, READING).await?))
}

/// Saves a new version; nothing changes when it equals the current one. To go back to an old version, save its
/// content again.
#[utoipa::path(put, path = "/v1/professions/{id}", tag = "professions", operation_id = "update_profession",
    params(("id" = String, Path)), request_body = ProfessionUpdate,
    responses((status = 200, body = Profession), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(update): Body<ProfessionUpdate>,
) -> ApiResult<Json<Profession>> {
    profession(&state, &access, &id, CHANGING).await?;
    let saved = state
        .db
        .update_profession(&id, update.based_on, &update.spec, &access.person())
        .await?;
    Ok(Json(saved))
}

/// Deletes the profession. Its agents keep what they have from it.
#[utoipa::path(delete, path = "/v1/professions/{id}", tag = "professions", operation_id = "delete_profession",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    profession(&state, &access, &id, CHANGING).await?;
    state.db.delete_profession(&id).await?;
    Ok(DONE)
}

/// All versions, newest first.
#[utoipa::path(get, path = "/v1/professions/{id}/versions", tag = "professions",
    operation_id = "list_profession_versions", params(("id" = String, Path)),
    responses((status = 200, body = List<Profession>), Failures))]
pub async fn versions(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Profession>>> {
    profession(&state, &access, &id, READING).await?;
    let data = state.db.profession_versions(&id).await?;
    Ok(Json(List { data }))
}

/// Who works with the profession, or may start agents from it.
#[utoipa::path(get, path = "/v1/professions/{id}/affected", tag = "professions",
    operation_id = "get_affected_by_profession", params(("id" = String, Path)),
    responses((status = 200, body = Affected), Failures))]
pub async fn affected(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Affected>> {
    let space_id = profession(&state, &access, &id, READING).await?.space_id;
    let affected = state.db.affected(&space_id, Used::Profession(&id)).await?;
    Ok(Json(affected))
}

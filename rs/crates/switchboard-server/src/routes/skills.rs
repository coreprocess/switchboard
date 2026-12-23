//! Skills: folders of files, uploaded as a whole.

use std::sync::Arc;

use axum::{
    Json,
    extract::{DefaultBodyLimit, State},
    http::StatusCode,
};
use base64::{Engine, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Error,
    profession::Affected,
    skill::{MAX_SKILL_BYTES, Skill, SkillFile},
};
use switchboard_db::setups::Used;
use utoipa::ToSchema;
use utoipa_axum::routes;

use super::{DONE, List, Within};
use crate::{
    ApiRouter, AppState,
    access::{Access, CONFIGURE},
    error::{ApiError, ApiResult, Body, Failures, Ids, Params},
};

const WHAT: &str = "the skill";
const READING: &str = "reading skills";
const CHANGING: &str = "changing skills";

#[derive(Debug, Deserialize, ToSchema)]
pub struct SkillCreate {
    /// The workspace the skill belongs to.
    pub space_id: String,
    #[serde(flatten)]
    pub files: SkillFiles,
}

/// The skill, for who may configure its workspace.
async fn skill(state: &AppState, access: &Access, id: &str, doing: &str) -> ApiResult<Skill> {
    access.check(state.db.skill(id).await?, CONFIGURE, WHAT, doing)
}

#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct EncodedFile {
    /// Relative to the skill's folder.
    pub path: String,
    #[schema(content_encoding = "base64")]
    pub content: String,
}

/// All files of a skill; `SKILL.md` at the top names and describes it.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct SkillFiles {
    pub files: Vec<EncodedFile>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct SkillUpdate {
    /// The newest version the change is based on; refused when there is a newer one.
    pub based_on: i32,
    #[serde(flatten)]
    pub files: SkillFiles,
}

impl SkillFiles {
    fn decode(self) -> ApiResult<Vec<SkillFile>> {
        self.files
            .into_iter()
            .map(|file| match BASE64_STANDARD.decode(&file.content) {
                Ok(content) => Ok(SkillFile {
                    path: file.path,
                    content,
                }),
                Err(_) => Err(ApiError::invalid(format!(
                    "'{}': the content is not base64",
                    file.path
                ))),
            })
            .collect()
    }
}

/// The routes of skills; those that take files have room for the largest skill in base64.
pub fn routes() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(list, create))
        .routes(routes!(get, update, delete))
        .layer(DefaultBodyLimit::max(MAX_SKILL_BYTES / 2 * 3))
        .routes(routes!(version))
        .routes(routes!(affected))
}

#[utoipa::path(get, path = "/v1/skills", tag = "skills", operation_id = "list_skills", params(Within),
    responses((status = 200, body = List<Skill>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(query): Params<Within>,
) -> ApiResult<Json<List<Skill>>> {
    let skills = state.db.skills().await?;
    let data = access.only(skills, CONFIGURE, query.space_id.as_deref());
    Ok(Json(List { data }))
}

#[utoipa::path(get, path = "/v1/skills/{id}", tag = "skills", operation_id = "get_skill",
    params(("id" = String, Path)), responses((status = 200, body = Skill), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Skill>> {
    Ok(Json(skill(&state, &access, &id, READING).await?))
}

/// The files of one version.
#[utoipa::path(get, path = "/v1/skills/{id}/versions/{version}", tag = "skills", operation_id = "get_skill_version",
    params(("id" = String, Path), ("version" = i32, Path)),
    responses((status = 200, body = SkillFiles), Failures))]
pub async fn version(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids((id, version)): Ids<(String, i32)>,
) -> ApiResult<Json<SkillFiles>> {
    skill(&state, &access, &id, READING).await?;
    let files = state.db.skill_files(&id, version).await?;
    if files.is_empty() {
        return Err(Error::not_found("the skill's version").into());
    }
    let files = files
        .into_iter()
        .map(|file| EncodedFile {
            path: file.path,
            content: BASE64_STANDARD.encode(file.content),
        })
        .collect();
    Ok(Json(SkillFiles { files }))
}

#[utoipa::path(post, path = "/v1/skills", tag = "skills", operation_id = "create_skill", request_body = SkillCreate,
    responses((status = 201, body = Skill), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<SkillCreate>,
) -> ApiResult<(StatusCode, Json<Skill>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    let files = new.files.decode()?;
    let skill = state.db.create_skill(&new.space_id, &files).await?;
    Ok((StatusCode::CREATED, Json(skill)))
}

/// Saves the files as a new version; nothing changes when they equal the current one.
#[utoipa::path(put, path = "/v1/skills/{id}", tag = "skills", operation_id = "update_skill",
    params(("id" = String, Path)), request_body = SkillUpdate, responses((status = 200, body = Skill), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(update): Body<SkillUpdate>,
) -> ApiResult<Json<Skill>> {
    skill(&state, &access, &id, CHANGING).await?;
    let files = update.files.decode()?;
    let skill = state.db.update_skill(&id, update.based_on, &files).await?;
    Ok(Json(skill))
}

/// Deletes the skill with all its versions. Whoever used it goes on without it.
#[utoipa::path(delete, path = "/v1/skills/{id}", tag = "skills", operation_id = "delete_skill",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    skill(&state, &access, &id, CHANGING).await?;
    state.db.delete_skill(&id).await?;
    Ok(DONE)
}

/// Who works with it now: whom a change reaches.
#[utoipa::path(get, path = "/v1/skills/{id}/affected", tag = "skills", operation_id = "get_affected_by_skill",
    params(("id" = String, Path)), responses((status = 200, body = Affected), Failures))]
pub async fn affected(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Affected>> {
    let space_id = skill(&state, &access, &id, READING).await?.space_id;
    let affected = state.db.affected(&space_id, Used::Skill(&id)).await?;
    Ok(Json(affected))
}

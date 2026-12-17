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
    skill::{MAX_SKILL_BYTES, Skill, SkillFile},
};
use utoipa::ToSchema;
use utoipa_axum::routes;

use super::{DONE, List};
use crate::{
    ApiRouter, AppState,
    error::{ApiError, ApiResult, Body, Failures, Ids},
};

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

/// The routes that take files, with room for the largest skill in base64.
pub fn for_admins() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(create))
        .routes(routes!(update))
        .routes(routes!(delete))
        .layer(DefaultBodyLimit::max(MAX_SKILL_BYTES / 2 * 3))
}

#[utoipa::path(get, path = "/v1/skills", tag = "skills", operation_id = "list_skills",
    responses((status = 200, body = List<Skill>), Failures))]
pub async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<List<Skill>>> {
    let data = state.db.skills().await?;
    Ok(Json(List { data }))
}

#[utoipa::path(get, path = "/v1/skills/{id}", tag = "skills", operation_id = "get_skill",
    params(("id" = String, Path)), responses((status = 200, body = Skill), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Skill>> {
    let skill = state.db.skill(&id).await?;
    Ok(Json(skill.ok_or_else(|| Error::not_found("the skill"))?))
}

/// The files of one version.
#[utoipa::path(get, path = "/v1/skills/{id}/versions/{version}", tag = "skills", operation_id = "get_skill_version",
    params(("id" = String, Path), ("version" = i32, Path)),
    responses((status = 200, body = SkillFiles), Failures))]
pub async fn version(
    State(state): State<Arc<AppState>>,
    Ids((id, version)): Ids<(String, i32)>,
) -> ApiResult<Json<SkillFiles>> {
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

#[utoipa::path(post, path = "/v1/skills", tag = "skills", operation_id = "create_skill", request_body = SkillFiles,
    responses((status = 201, body = Skill), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(files): Body<SkillFiles>,
) -> ApiResult<(StatusCode, Json<Skill>)> {
    let skill = state.db.create_skill(&files.decode()?).await?;
    Ok((StatusCode::CREATED, Json(skill)))
}

/// Saves the files as a new version; nothing changes when they equal the current one.
#[utoipa::path(put, path = "/v1/skills/{id}", tag = "skills", operation_id = "update_skill",
    params(("id" = String, Path)), request_body = SkillFiles, responses((status = 200, body = Skill), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(files): Body<SkillFiles>,
) -> ApiResult<Json<Skill>> {
    Ok(Json(state.db.update_skill(&id, &files.decode()?).await?))
}

#[utoipa::path(delete, path = "/v1/skills/{id}", tag = "skills", operation_id = "delete_skill",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.delete_skill(&id).await?;
    Ok(DONE)
}

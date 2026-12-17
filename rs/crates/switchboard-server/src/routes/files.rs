//! Files people attach to messages.

use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderName, StatusCode, header},
};
use serde::{Deserialize, Serialize};
use switchboard_core::{Error, text::neutralise};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

use crate::{
    ApiRouter, AppState,
    error::{ApiError, ApiResult, Failures, Ids, Params},
};

pub const MAX_FILE_BYTES: usize = 30 * 1024 * 1024;
/// File systems take 255.
const MAX_NAME_BYTES: usize = 200;

/// Files come from people and agents: a browser must never show one as a page of this site.
pub const UNTRUSTED: [(HeaderName, &str); 2] = [
    (header::CONTENT_DISPOSITION, "attachment"),
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
];

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Upload {
    pub name: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct StoredFile {
    pub id: String,
}

pub fn for_users() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(create))
        .layer(DefaultBodyLimit::max(MAX_FILE_BYTES))
        .routes(routes!(content))
}

/// A file's name without a folder, safe to be read by agents.
pub fn file_name(name: &str) -> ApiResult<String> {
    // first: what looks like a slash may become one
    let name = neutralise(name.trim());
    let is_name = !name.is_empty()
        && name.len() <= MAX_NAME_BYTES
        && !name.contains(|c: char| c == '/' || c == '\\' || c.is_control())
        && name != "."
        && name != "..";
    if is_name {
        return Ok(name);
    }
    Err(ApiError::invalid(
        "name: a file name without a folder, not too long",
    ))
}

/// Stores the request's body; its `Content-Type` is the file's.
#[utoipa::path(post, path = "/v1/files", tag = "files", operation_id = "create_file", params(Upload),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 201, body = StoredFile), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Params(upload): Params<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<StoredFile>)> {
    let name = file_name(&upload.name)?;
    if body.is_empty() {
        return Err(ApiError::invalid("The file is empty."));
    }
    let media_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream");
    let id = state.db.put_file(&name, media_type, &body).await?;
    Ok((StatusCode::CREATED, Json(StoredFile { id })))
}

#[utoipa::path(get, path = "/v1/files/{id}/content", tag = "files", operation_id = "get_file_content",
    params(("id" = String, Path)),
    responses((status = 200, body = Vec<u8>, content_type = "application/octet-stream"), Failures))]
pub async fn content(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<(
    [(HeaderName, &'static str); 2],
    [(HeaderName, String); 1],
    Vec<u8>,
)> {
    let (media_type, content) = state
        .db
        .file_content(&id)
        .await?
        .ok_or_else(|| Error::not_found("the file"))?;
    Ok((UNTRUSTED, [(header::CONTENT_TYPE, media_type)], content))
}

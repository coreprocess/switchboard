//! Files people attach to messages, and files of sessions. A file belongs to no workspace: it is read through a
//! session that has it, by who may read that session, and named only by who uploaded it.

use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderName, StatusCode, header},
};
use serde::{Deserialize, Serialize};
use switchboard_core::{Error, space::Right, text::neutralise};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

use crate::{
    ApiRouter, AppState,
    access::Access,
    error::{ApiError, ApiResult, ErrorKind, Failures, Ids, Params},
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

pub fn routes() -> ApiRouter {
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

/// Stores the request's body; its `Content-Type` is the file's. For people who may start sessions or configure a
/// workspace: nobody else has a use for a file.
#[utoipa::path(post, path = "/v1/files", tag = "files", operation_id = "create_file", params(Upload),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses((status = 201, body = StoredFile), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(upload): Params<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<StoredFile>)> {
    if !access.has_anywhere(&[Right::Run, Right::Configure]) {
        return Err(ApiError::new(
            ErrorKind::PermissionError,
            "You have no workspace to use a file in.",
        ));
    }
    let name = file_name(&upload.name)?;
    if body.is_empty() {
        return Err(ApiError::invalid("The file is empty."));
    }
    let media_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream");
    let uploader = access.person().id;
    let id = state
        .db
        .put_file(&name, media_type, &body, Some(&uploader))
        .await?;
    Ok((StatusCode::CREATED, Json(StoredFile { id })))
}

/// A file's ID alone opens nothing. People name the files they uploaded themselves and the files that are `known`
/// where they name them, or that the session has already; admins name any. A file of somebody else does not exist.
pub async fn check_named<'a>(
    state: &AppState,
    access: &Access,
    named: impl IntoIterator<Item = &'a str>,
    known: &[&str],
    session_id: Option<&str>,
) -> ApiResult<()> {
    if access.is_admin() {
        return Ok(());
    }
    let person_id = access.person().id;
    for file_id in named {
        let is_usable = known.contains(&file_id)
            || state.db.is_upload_of(&person_id, file_id).await?
            || match session_id {
                Some(session_id) => state.db.session_has_file(session_id, file_id).await?,
                None => false,
            };
        if !is_usable {
            return Err(ApiError::invalid(format!(
                "There is no file {file_id}; upload it first."
            )));
        }
    }
    Ok(())
}

/// A file of a session: one that was attached or uploaded to it, that its agent shared, or that is one of its
/// resources.
#[utoipa::path(get, path = "/v1/sessions/{id}/files/{file_id}/content", tag = "files",
    operation_id = "get_file_content", params(("id" = String, Path), ("file_id" = String, Path)),
    responses((status = 200, body = Vec<u8>, content_type = "application/octet-stream"), Failures))]
pub async fn content(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids((id, file_id)): Ids<(String, String)>,
) -> ApiResult<(
    [(HeaderName, &'static str); 2],
    [(HeaderName, String); 1],
    Vec<u8>,
)> {
    access.readable(state.db.session(&id).await?)?;
    let no_file = || Error::not_found("the file");
    if !state.db.session_has_file(&id, &file_id).await? {
        return Err(no_file().into());
    }
    let (media_type, content) = state.db.file_content(&file_id).await?.ok_or_else(no_file)?;
    Ok((UNTRUSTED, [(header::CONTENT_TYPE, media_type)], content))
}

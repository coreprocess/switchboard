//! Files people attach to messages, and files of agents. A file belongs to no workspace: it is read through an agent
//! that has it, by who may read that agent, and named only by who uploaded it.

use std::sync::Arc;

use axum::{
    Json,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, HeaderName, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use switchboard_core::{
    Error,
    message::FileRef,
    text::{neutralise, plain},
};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

use crate::{
    ApiRouter, AppState,
    access::{Access, WRITE},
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

pub fn routes() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(create))
        .layer(DefaultBodyLimit::max(MAX_FILE_BYTES))
        .routes(routes!(content))
        .routes(routes!(posted))
}

/// A file's name without a folder, safe to be read by agents.
pub fn file_name(name: &str) -> ApiResult<String> {
    // first: what looks like a slash may become one
    let name = neutralise(&plain(name.trim()));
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

/// What the sender says the body is.
pub fn media_type(headers: &HeaderMap) -> &str {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("application/octet-stream")
}

/// What a file holds.
#[derive(ToSchema)]
#[schema(value_type = String, format = Binary)]
pub struct Content(Vec<u8>);

impl IntoResponse for Content {
    fn into_response(self) -> Response {
        self.0.into_response()
    }
}

/// Stores the request's body; its `Content-Type` is the file's. For people who may write to agents somewhere: nobody
/// else has a use for a file. One that no message names is removed after a day.
#[utoipa::path(post, path = "/v1/files", tag = "files", operation_id = "create_file", params(Upload),
    request_body(content = Content, content_type = "application/octet-stream"),
    responses((status = 201, body = FileRef), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(upload): Params<Upload>,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<(StatusCode, Json<FileRef>)> {
    if !access.has_anywhere(WRITE) {
        return Err(ApiError::new(
            ErrorKind::PermissionError,
            "You have no workspace to use a file in.",
        ));
    }
    let name = file_name(&upload.name)?;
    if body.is_empty() {
        return Err(ApiError::invalid("The file is empty."));
    }
    let media_type = media_type(&headers);
    let uploader = access.person().id;
    let file = state
        .db
        .put_file(&name, media_type, &body, Some(&uploader))
        .await?;
    Ok((StatusCode::CREATED, Json(file)))
}

/// A file's ID alone opens nothing: people name files they uploaded themselves, and to an agent those it has already.
/// A file of somebody else does not exist.
pub async fn check_uploads(
    state: &AppState,
    access: &Access,
    file_ids: &[String],
    agent_id: Option<&str>,
) -> ApiResult<()> {
    let person_id = access.person().id;
    for file_id in file_ids {
        let is_usable = state.db.is_upload_of(&person_id, file_id).await?
            || match agent_id {
                Some(agent_id) => state.db.agent_has_file(agent_id, file_id).await?,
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

/// The content of a file that one of the agent's messages names.
#[utoipa::path(get, path = "/v1/agents/{id}/files/{file_id}", tag = "files",
    operation_id = "get_file", params(("id" = String, Path), ("file_id" = String, Path)),
    responses((status = 200, body = Content, content_type = "application/octet-stream"), Failures))]
pub async fn content(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids((id, file_id)): Ids<(String, String)>,
) -> ApiResult<(
    [(HeaderName, &'static str); 2],
    [(HeaderName, String); 1],
    Content,
)> {
    access.readable(state.db.agent(&id).await?)?;
    let no_file = || Error::not_found("the file");
    if !state.db.agent_has_file(&id, &file_id).await? {
        return Err(no_file().into());
    }
    let (file, content) = state.db.file(&file_id).await?.ok_or_else(no_file)?;
    Ok((
        UNTRUSTED,
        [(header::CONTENT_TYPE, file.media_type)],
        Content(content),
    ))
}

/// A file an agent posted elsewhere, such as in a Teams channel. The link decides who may have it: its token cannot be
/// guessed, and people of that place need no right in a workspace.
#[utoipa::path(get, path = "/v1/posted_files/{token}", tag = "files", operation_id = "get_posted_file",
    params(("token" = String, Path)),
    responses((status = 200, body = Content, content_type = "application/octet-stream"), Failures))]
pub async fn posted(
    State(state): State<Arc<AppState>>,
    _access: Access,
    Ids(token): Ids<String>,
) -> ApiResult<([(HeaderName, &'static str); 2], Content)> {
    for integration in &state.integrations {
        if let Some(file) = integration.posted_file(&token).await? {
            tracing::info!(bytes = file.content.len(), "a posted file was downloaded");
            return Ok((UNTRUSTED, Content(file.content)));
        }
    }
    Err(Error::not_found("the file").into())
}

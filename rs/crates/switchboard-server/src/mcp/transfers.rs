//! Files on their way between a person's computer and an agent's sandbox. Local agents move them with `curl`, so that
//! they pass through nobody's conversation. Whoever has a link can use it: it is sealed, good for one purpose, and
//! ends after an hour.

use std::{sync::Arc, time::Duration};

use axum::{
    Json, Router,
    body::to_bytes,
    extract::{Request, State},
    http::{HeaderName, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;
use switchboard_core::{Error, message::FileRef};

use super::sealed::Sealer;
use crate::{
    AppState,
    error::{ApiError, ApiResult, ErrorKind, Ids},
    identity::Identity,
    routes::files::{MAX_FILE_BYTES, UNTRUSTED, file_name, media_type},
};

const LIFETIME: Duration = Duration::from_secs(60 * 60);
/// Agents choose file names, and local agents put the address into a command: no character of a name may mean anything
/// to a shell or to `curl`.
const UNSAFE: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');
const UPLOAD: &str = "upload";
const DOWNLOAD: &str = "download";

pub fn router() -> Router<Arc<AppState>> {
    Router::new().route("/transfers/{token}/{name}", get(download).put(upload))
}

/// Where files can be uploaded. It ends with a slash, so that `curl -T` adds the file's name.
pub fn upload_url(state: &AppState, identity: &Identity) -> ApiResult<String> {
    let token = Sealer::new(&state.db).seal(UPLOAD, &identity.id, Some(LIFETIME))?;
    Ok(url_of(state, &token, ""))
}

/// Where a file of the agent can be downloaded, as long as the agent has it.
pub fn download_url(state: &AppState, agent_id: &str, file: &FileRef) -> ApiResult<String> {
    let target = (agent_id, &file.id);
    let token = Sealer::new(&state.db).seal(DOWNLOAD, &target, Some(LIFETIME))?;
    Ok(url_of(state, &token, &file.name))
}

fn url_of(state: &AppState, token: &str, name: &str) -> String {
    let name = utf8_percent_encode(name, UNSAFE);
    state
        .config
        .address(&format!("/transfers/{token}/{name}"))
        .into()
}

fn no_link() -> ApiError {
    ApiError::new(
        ErrorKind::NotFoundError,
        "This link does not work (any more): links end after an hour. Ask for a new one.",
    )
}

async fn upload(
    State(state): State<Arc<AppState>>,
    Ids((token, name)): Ids<(String, String)>,
    request: Request,
) -> ApiResult<Response> {
    let person: String = Sealer::new(&state.db)
        .open(UPLOAD, &token)
        .ok_or_else(no_link)?;
    let name = file_name(&name)?;
    let media_type = media_type(request.headers()).to_owned();
    let content = to_bytes(request.into_body(), MAX_FILE_BYTES).await;
    let content = content.map_err(|_| {
        ApiError::invalid(format!(
            "The file did not arrive, or has more than {MAX_FILE_BYTES} bytes."
        ))
    })?;
    if content.is_empty() {
        return Err(ApiError::invalid("The file is empty."));
    }
    let file = state
        .db
        .put_file(&name, &media_type, &content, Some(&person))
        .await?;
    tracing::info!(
        person,
        file = file.id,
        bytes = content.len(),
        "a file was uploaded"
    );
    let facts = json!({"file_id": file.id, "name": file.name, "size_bytes": file.size_bytes});
    Ok((StatusCode::CREATED, Json(facts)).into_response())
}

async fn download(
    State(state): State<Arc<AppState>>,
    Ids((token, _)): Ids<(String, String)>,
) -> ApiResult<([(HeaderName, &'static str); 4], Vec<u8>)> {
    let (agent_id, id): (String, String) = Sealer::new(&state.db)
        .open(DOWNLOAD, &token)
        .ok_or_else(no_link)?;
    let no_file = || Error::not_found("the file");
    if !state.db.agent_has_file(&agent_id, &id).await? {
        return Err(no_file().into());
    }
    let (_, content) = state.db.file(&id).await?.ok_or_else(no_file)?;
    tracing::info!(file = id, bytes = content.len(), "a file was downloaded");
    let [disposition, sniffing] = UNTRUSTED;
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream"),
        (header::CACHE_CONTROL, "no-store"),
        disposition,
        sniffing,
    ];
    Ok((headers, content))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_harmless_in_a_command() {
        let encoded = utf8_percent_encode("a';id|sh;'[1-9] $x{a,b}ü.csv", UNSAFE).to_string();
        let is_harmless = |c: char| c.is_ascii_alphanumeric() || "-_.~%".contains(c);
        assert!(encoded.chars().all(is_harmless), "{encoded}");
        assert!(encoded.ends_with("%C3%BC.csv"));
    }
}

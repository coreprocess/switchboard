//! Health, and the egress hook of the sandboxes.

use std::sync::Arc;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use switchboard_sandbox::hook::HookRequest;

use crate::{
    AppState,
    error::{ApiError, Body},
    identity::bearer,
};

const MAX_HOOK_BYTES: usize = 256 * 1024;

pub fn router() -> Router<Arc<AppState>> {
    Router::new()
        .route("/healthz", get(async || "ok"))
        .route("/readyz", get(ready))
        .route(
            "/hooks/egress",
            post(egress).layer(DefaultBodyLimit::max(MAX_HOOK_BYTES)),
        )
}

async fn ready(State(state): State<Arc<AppState>>) -> Response {
    match state.db.ping().await {
        Ok(()) => "ok".into_response(),
        Err(error) => {
            tracing::warn!(%error, "not ready: the database does not answer");
            StatusCode::SERVICE_UNAVAILABLE.into_response()
        }
    }
}

/// A sandbox's egress proxy asks what to do with a request; its token names the session.
async fn egress(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Body(request): Body<HookRequest>,
) -> Result<Response, ApiError> {
    let Some(token) = bearer(&headers) else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    Ok(match state.engine.answer_hook(token, &request).await? {
        Some(answer) => Json(answer).into_response(),
        None => StatusCode::UNAUTHORIZED.into_response(),
    })
}

//! Switchboard as an MCP server: a person's local agent starts Switchboard's agents and works with them.
//!
//! Every request stands for itself, so any pod answers it. People sign in through `oauth`; what their agent may do
//! is what the API lets them do as members of workspaces, except that it cannot decide about tool calls that wait
//! for a person. An admin's agent is no admin: it works in the workspaces the admin is a member of.

mod catalog;
mod messages;
mod oauth;
mod protocol;
mod reach;
mod sealed;
mod status;
mod tools;
mod transfers;

use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::Value;
use switchboard_core::text::neutralise_json;

use crate::{
    AppState,
    config::{Config, SignIn},
    error::{ApiError, ApiResult, ErrorKind},
    identity::{Identity, Role, bearer},
};

const PATH: &str = "/mcp";

/// Without the cluster's token Switchboard could not sign people in for their clients.
pub fn is_offered(config: &Config) -> bool {
    config.sign_in == SignIn::Open || config.federated_token_file.is_some()
}

pub fn router(state: &Arc<AppState>) -> Router<Arc<AppState>> {
    if !is_offered(&state.config) {
        return Router::new();
    }
    let server = post(answer).layer(from_fn_with_state(state.clone(), let_in));
    let router = Router::new().route(PATH, server).merge(transfers::router());
    match state.config.sign_in {
        SignIn::Open => router,
        SignIn::Entra { .. } => router.merge(oauth::router()),
    }
}

/// Facts for the client. People and agents wrote some of these texts; inside JSON they cannot pass for anything else.
fn pretty(value: &Value) -> String {
    format!("{:#}", neutralise_json(value))
}

async fn answer(
    State(state): State<Arc<AppState>>,
    identity: Identity,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    protocol::answer(&state, &identity, &headers, &body).await
}

/// Lets requests pass that come from a program somebody signed in for.
async fn let_in(State(state): State<Arc<AppState>>, mut request: Request, next: Next) -> Response {
    if !is_own_origin(request.headers(), &state.config.origin()) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match identify(&state, request.headers()).await {
        Ok(Some(identity)) => {
            request.extensions_mut().insert(identity);
            next.run(request).await
        }
        Ok(None) => sign_in_first(&state, request.headers()),
        Err(error) => error.into_response(),
    }
}

/// Browsers name the page a request comes from. No page but Switchboard's own has business here: a foreign one
/// could reach a server on this machine that nobody has to sign in to.
fn is_own_origin(headers: &HeaderMap, own: &str) -> bool {
    headers
        .get(header::ORIGIN)
        .is_none_or(|origin| origin.as_bytes() == own.as_bytes())
}

async fn identify(state: &AppState, headers: &HeaderMap) -> ApiResult<Option<Identity>> {
    if state.config.sign_in == SignIn::Open {
        return Ok(Some(Identity::developer()));
    }
    let Some(token) = bearer(headers) else {
        return Ok(None);
    };
    let person = state.db.mcp_person(token).await?;
    Ok(person.map(|person| Identity {
        id: person.id,
        name: person.name,
        // also for admins: a local agent needs no more than a member's rights
        role: Role::User,
    }))
}

/// Tells the client where to sign in.
fn sign_in_first(state: &AppState, headers: &HeaderMap) -> Response {
    let metadata = state.config.address(oauth::RESOURCE_METADATA);
    let error = match bearer(headers) {
        Some(_) => r#"error="invalid_token", "#,
        None => "",
    };
    let challenge = format!(
        r#"Bearer {error}scope="{}", resource_metadata="{metadata}""#,
        oauth::SCOPE
    );
    let mut response =
        ApiError::new(ErrorKind::AuthenticationError, "Sign in first.").into_response();
    let challenge = HeaderValue::from_str(&challenge).expect("an address is plain ASCII");
    response
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, challenge);
    response
}

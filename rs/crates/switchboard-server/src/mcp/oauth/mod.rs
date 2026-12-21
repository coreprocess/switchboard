//! Signing people in for their MCP clients.
//!
//! Microsoft Entra ID registers no clients by itself and knows no MCP servers, so Switchboard is the authorization
//! server its clients talk to, and itself signs people in at Entra:
//!
//! 1. A client registers (`/register`). Its ID carries the registration, so nothing is stored for it.
//! 2. It sends the person's browser to `/authorize`. The person sees which program asks and confirms. Without that
//!    step any web page could make a signed-in browser grant access (the confused deputy).
//! 3. The browser goes to Entra and comes back to `/callback` with a code, which Switchboard redeems with the
//!    cluster's token. Who has no role is refused.
//! 4. The client gets a code of Switchboard, and for it an access and a refresh token (`/token`). Every renewal asks
//!    Entra again: a person who was blocked or lost the role is out within an hour.
//!
//! What has to happen once is decided in the database (`switchboard_db::mcp_sign_ins`). What only passes through the
//! browser is encrypted and bound to a cookie of that browser.

mod clients;
mod entra;
mod pages;

use std::{sync::Arc, time::Duration};

use axum::{
    Form, Json, Router,
    extract::{
        DefaultBodyLimit, State,
        rejection::{FormRejection, JsonRejection},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{AppendHeaders, IntoResponse, Redirect, Response},
    routing::{get, post},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use switchboard_core::{Error, id::random_token, space::Person};
use switchboard_db::mcp_sign_ins::{ACCESS_LIFETIME, CodeBinding, Tokens};
use tower_http::set_header::SetResponseHeaderLayer;
use url::Url;

use self::{clients::Client, entra::EntraClient};
use super::{PATH, sealed::Sealer};
use crate::{
    AppState,
    error::{ApiError, Params},
};

pub const SCOPE: &str = "switchboard";
pub const RESOURCE_METADATA: &str = "/.well-known/oauth-protected-resource/mcp";

const REGISTER: &str = "/oauth/mcp/register";
const AUTHORIZE: &str = "/oauth/mcp/authorize";
const CALLBACK: &str = "/oauth/mcp/callback";
const TOKEN: &str = "/oauth/mcp/token";
/// The paths a browser visits; the cookie of a sign-in goes nowhere else.
const COOKIE_PATH: &str = "/oauth/mcp";
const MAX_BODY_BYTES: usize = 16 * 1024;

/// How long a person may take for a sign-in.
const ATTEMPT_LIFETIME: Duration = Duration::from_secs(10 * 60);
const CONSENT: &str = "consent";
const AT_ENTRA: &str = "at_entra";

pub fn router() -> Router<Arc<AppState>> {
    let steps = Router::new()
        .route(REGISTER, post(register))
        .route(AUTHORIZE, get(ask).post(confirm))
        .route(CALLBACK, get(come_back))
        .route(TOKEN, post(token))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(SetResponseHeaderLayer::overriding(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        ));
    Router::new()
        .route(RESOURCE_METADATA, get(resource_metadata))
        .route(
            "/.well-known/oauth-protected-resource",
            get(resource_metadata),
        )
        .route(
            "/.well-known/oauth-authorization-server",
            get(server_metadata),
        )
        .merge(steps)
}

async fn resource_metadata(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "resource": state.config.address(PATH),
        "authorization_servers": [state.config.origin()],
        "scopes_supported": [SCOPE],
        "bearer_methods_supported": ["header"],
        "resource_name": "Switchboard",
    }))
}

async fn server_metadata(State(state): State<Arc<AppState>>) -> Json<Value> {
    let address = |path| state.config.address(path);
    Json(json!({
        "issuer": state.config.origin(),
        "authorization_endpoint": address(AUTHORIZE),
        "token_endpoint": address(TOKEN),
        "registration_endpoint": address(REGISTER),
        "response_types_supported": ["code"],
        "response_modes_supported": ["query"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": [SCOPE],
        "authorization_response_iss_parameter_supported": true,
    }))
}

/// An answer of the kind RFC 6749 describes.
#[derive(Debug)]
pub struct OauthError {
    code: &'static str,
    description: String,
}

type OauthResult<T> = Result<T, OauthError>;

impl OauthError {
    fn new(code: &'static str, description: impl Into<String>) -> Self {
        Self {
            code,
            description: description.into(),
        }
    }
}

impl From<Error> for OauthError {
    fn from(error: Error) -> Self {
        let error = ApiError::from(error);
        Self::new("server_error", error.message())
    }
}

impl IntoResponse for OauthError {
    fn into_response(self) -> Response {
        let status = match self.code {
            "invalid_client" => StatusCode::UNAUTHORIZED,
            "temporarily_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            "server_error" => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::BAD_REQUEST,
        };
        let body = json!({"error": self.code, "error_description": self.description});
        (status, Json(body)).into_response()
    }
}

async fn register(
    State(state): State<Arc<AppState>>,
    body: Result<Json<clients::Registration>, JsonRejection>,
) -> OauthResult<(StatusCode, Json<Value>)> {
    let Json(registration) =
        body.map_err(|error| OauthError::new("invalid_client_metadata", error.body_text()))?;
    let client = Client::register(registration)?;
    let id = Sealer::new(&state.db).seal(clients::KIND, &client, None)?;
    tracing::info!(redirect_uris = ?client.redirect_uris, "an MCP client was registered");
    let mut answer = json!({
        "client_id": id,
        "redirect_uris": client.redirect_uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": "none",
    });
    if let Some(name) = client.name {
        answer["client_name"] = name.into();
    }
    Ok((StatusCode::CREATED, Json(answer)))
}

#[derive(Deserialize)]
struct Authorization {
    client_id: String,
    redirect_uri: String,
    response_type: Option<String>,
    state: Option<String>,
    code_challenge: Option<String>,
    code_challenge_method: Option<String>,
    resource: Option<String>,
}

/// A sign-in between its steps. Only Switchboard can read it.
#[derive(Serialize, Deserialize)]
struct Attempt {
    client_id: String,
    redirect_uri: String,
    /// The client's PKCE challenge and its `state`.
    challenge: String,
    state: Option<String>,
    /// The cookie of the browser the sign-in belongs to, and the hash of its value.
    cookie: String,
    cookie_hash: String,
    /// Switchboard's own PKCE verifier and nonce at Entra.
    verifier: String,
    nonce: String,
}

impl Attempt {
    fn belongs_to(&self, headers: &HeaderMap) -> bool {
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .any(|(name, value)| name == self.cookie && digest(value) == self.cookie_hash)
    }
}

/// Shows the person who asks. Nothing is sent to Entra yet.
async fn ask(
    State(state): State<Arc<AppState>>,
    query: Result<Params<Authorization>, ApiError>,
) -> Response {
    let Params(query) = match query {
        Ok(query) => query,
        Err(error) => return pages::refusal(error.message()),
    };
    let sealer = Sealer::new(&state.db);
    let client: Option<Client> = sealer.open(clients::KIND, &query.client_id);
    let Some(client) = client else {
        return pages::refusal("The program is not known here. Let it register again.");
    };
    // before this check nobody may be sent to the address
    if !client.may_return_to(&query.redirect_uri) {
        return pages::refusal("The program did not register the address it wants to return to.");
    }
    let cookie = format!("switchboard_mcp_{}", random_token(8));
    let cookie_value = random_token(43);
    let attempt = checked(&state, &query).and_then(|challenge| {
        let attempt = Attempt {
            client_id: query.client_id.clone(),
            redirect_uri: query.redirect_uri.clone(),
            challenge,
            state: query.state.clone(),
            cookie: cookie.clone(),
            cookie_hash: digest(&cookie_value),
            verifier: random_token(64),
            nonce: random_token(24),
        };
        Ok(sealer.seal(CONSENT, &attempt, Some(ATTEMPT_LIFETIME))?)
    });
    match attempt {
        Ok(attempt) => {
            let cookie = set_cookie(&state, &cookie, &cookie_value, ATTEMPT_LIFETIME);
            let host = clients::host(&query.redirect_uri);
            let page = pages::consent(AUTHORIZE, client.name.as_deref(), &host, &attempt);
            (cookie, page).into_response()
        }
        Err(error) => return_error(&state, &query.redirect_uri, query.state.as_deref(), &error),
    }
}

/// The client's PKCE challenge, if its request is in order.
fn checked(state: &AppState, query: &Authorization) -> OauthResult<String> {
    if query.response_type.as_deref() != Some("code") {
        return Err(OauthError::new(
            "unsupported_response_type",
            "Only response_type=code is supported",
        ));
    }
    let challenge = query
        .code_challenge
        .as_ref()
        .filter(|challenge| is_pkce(challenge, 43..=43))
        .filter(|_| query.code_challenge_method.as_deref() == Some("S256"));
    let Some(challenge) = challenge else {
        return Err(OauthError::new(
            "invalid_request",
            "PKCE with code_challenge_method=S256 is required",
        ));
    };
    check_resource(state, query.resource.as_deref())?;
    Ok(challenge.clone())
}

/// Tokens are only for `/mcp`; a client that wants them for something else is told so (RFC 8707).
fn check_resource(state: &AppState, resource: Option<&str>) -> OauthResult<()> {
    let own = state.config.address(PATH);
    let is_own = |resource: &str| {
        Url::parse(resource.trim_end_matches('/')).is_ok_and(|resource| resource == own)
    };
    if resource.is_none_or(is_own) {
        return Ok(());
    }
    Err(OauthError::new(
        "invalid_target",
        format!("Tokens are issued for {own} only"),
    ))
}

fn is_pkce(text: &str, length: std::ops::RangeInclusive<usize>) -> bool {
    length.contains(&text.len())
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-._~".contains(&byte))
}

#[derive(Deserialize)]
struct Confirmation {
    attempt: String,
}

const STALE: &str =
    "The sign-in has expired or was started in another browser. Start it again in your program.";

/// The person confirmed: on to Entra.
async fn confirm(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    form: Result<Form<Confirmation>, FormRejection>,
) -> Response {
    let sealer = Sealer::new(&state.db);
    let attempt = form
        .ok()
        .and_then(|Form(form)| sealer.open::<Attempt>(CONSENT, &form.attempt))
        .filter(|attempt| attempt.belongs_to(&headers));
    let Some(attempt) = attempt else {
        return pages::refusal(STALE);
    };
    let next = async {
        let at_entra = sealer.seal(AT_ENTRA, &attempt, Some(ATTEMPT_LIFETIME))?;
        Ok(EntraClient::of(&state)?.page(&at_entra, &attempt.verifier, &attempt.nonce))
    };
    match next.await {
        Ok(page) => Redirect::to(page.as_str()).into_response(),
        Err(error) => return_error(
            &state,
            &attempt.redirect_uri,
            attempt.state.as_deref(),
            &error,
        ),
    }
}

#[derive(Deserialize)]
struct FromEntra {
    state: String,
    code: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

/// The browser comes back from Entra; the client gets a code of Switchboard.
async fn come_back(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    query: Result<Params<FromEntra>, ApiError>,
) -> Response {
    let found = query.ok().and_then(|Params(query)| {
        let attempt: Attempt = Sealer::new(&state.db).open(AT_ENTRA, &query.state)?;
        attempt.belongs_to(&headers).then_some((query, attempt))
    });
    let Some((query, attempt)) = found else {
        return pages::refusal(STALE);
    };
    let response = match sign_in(&state, query, &attempt).await {
        Ok(code) => {
            let mut target =
                return_address(&state, &attempt.redirect_uri, attempt.state.as_deref());
            target.query_pairs_mut().append_pair("code", &code);
            Redirect::to(target.as_str()).into_response()
        }
        Err(error) => return_error(
            &state,
            &attempt.redirect_uri,
            attempt.state.as_deref(),
            &error,
        ),
    };
    let cookie = set_cookie(&state, &attempt.cookie, "", Duration::ZERO);
    (cookie, response).into_response()
}

async fn sign_in(state: &AppState, query: FromEntra, attempt: &Attempt) -> OauthResult<String> {
    if let Some(error) = query.error {
        let description = query.error_description.unwrap_or(error);
        return Err(OauthError::new(
            "access_denied",
            entra::first_line(&description),
        ));
    }
    let code = query
        .code
        .ok_or_else(|| OauthError::new("access_denied", "Microsoft Entra ID sent no code"))?;
    let signed_in = EntraClient::of(state)?
        .redeem(&code, &attempt.verifier, &attempt.nonce)
        .await
        .map_err(|error| match error.code {
            // for the client this is the person's sign-in that failed, not its own grant
            "invalid_grant" => OauthError::new("access_denied", error.description),
            _ => error,
        })?;
    let person = Person {
        id: signed_in.identity.id,
        name: signed_in.identity.name,
    };
    let binding = CodeBinding {
        client_id: &attempt.client_id,
        redirect_uri: &attempt.redirect_uri,
        challenge: &attempt.challenge,
    };
    // from now on an admin can give them rights in a workspace
    state.db.see_person(&person).await?;
    let code = state
        .db
        .start_mcp_sign_in(&person, &signed_in.refresh_token, binding)
        .await?;
    tracing::info!(person = person.id, "a person signed in for an MCP client");
    Ok(code)
}

#[derive(Deserialize)]
struct TokenRequest {
    grant_type: Option<String>,
    client_id: Option<String>,
    code: Option<String>,
    redirect_uri: Option<String>,
    code_verifier: Option<String>,
    refresh_token: Option<String>,
    resource: Option<String>,
}

async fn token(
    State(state): State<Arc<AppState>>,
    form: Result<Form<TokenRequest>, FormRejection>,
) -> OauthResult<Json<Value>> {
    let Form(request) =
        form.map_err(|error| OauthError::new("invalid_request", error.body_text()))?;
    let client_id = request.client_id.as_deref().unwrap_or_default();
    let client: Option<Client> = Sealer::new(&state.db).open(clients::KIND, client_id);
    if client.is_none() {
        return Err(OauthError::new(
            "invalid_client",
            "The client is not known here; register again",
        ));
    }
    check_resource(&state, request.resource.as_deref())?;
    let tokens = match request.grant_type.as_deref() {
        Some("authorization_code") => redeem(&state, client_id, &request).await?,
        Some("refresh_token") => {
            let refresh_token = request.refresh_token.as_deref().unwrap_or_default();
            renew(&state, client_id, refresh_token).await?
        }
        _ => {
            return Err(OauthError::new(
                "unsupported_grant_type",
                "Use authorization_code or refresh_token",
            ));
        }
    };
    Ok(Json(json!({
        "access_token": tokens.access,
        "token_type": "Bearer",
        "expires_in": ACCESS_LIFETIME.as_secs(),
        "refresh_token": tokens.refresh,
        "scope": SCOPE,
    })))
}

async fn redeem(state: &AppState, client_id: &str, request: &TokenRequest) -> OauthResult<Tokens> {
    let verifier = request
        .code_verifier
        .as_deref()
        .filter(|verifier| is_pkce(verifier, 43..=128))
        .ok_or_else(|| OauthError::new("invalid_request", "code_verifier is missing"))?;
    let binding = CodeBinding {
        client_id,
        redirect_uri: request.redirect_uri.as_deref().unwrap_or_default(),
        challenge: &digest(verifier),
    };
    let code = request.code.as_deref().unwrap_or_default();
    let tokens = state.db.redeem_mcp_code(code, binding).await?;
    tokens.ok_or_else(|| {
        OauthError::new(
            "invalid_grant",
            "The code is unknown, used or expired, or belongs to another request",
        )
    })
}

async fn renew(state: &AppState, client_id: &str, refresh_token: &str) -> OauthResult<Tokens> {
    let over = || OauthError::new("invalid_grant", "The sign-in has ended; sign in again");
    let renewal = state.db.mcp_renewal(refresh_token, client_id).await?;
    let renewal = renewal.ok_or_else(over)?;
    let signed_in = EntraClient::of(state)?
        .renew(&renewal.entra_refresh_token)
        .await;
    let signed_in = match signed_in {
        Ok(signed_in) => signed_in,
        Err(error) => {
            if error.code == "invalid_grant" {
                tracing::info!(
                    sign_in = renewal.sign_in_id,
                    "Entra refused to renew a sign-in; it was ended"
                );
                state.db.end_mcp_sign_in(&renewal.sign_in_id).await?;
            }
            return Err(error);
        }
    };
    let person = Person {
        id: signed_in.identity.id,
        name: signed_in.identity.name,
    };
    let tokens = state
        .db
        .renew_mcp_tokens(
            &renewal.sign_in_id,
            refresh_token,
            &person,
            &signed_in.refresh_token,
        )
        .await?;
    tokens.ok_or_else(over)
}

/// SHA-256 in base64url: the form PKCE wants.
fn digest(text: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(text.as_bytes()))
}

fn set_cookie(
    state: &AppState,
    name: &str,
    value: &str,
    lifetime: Duration,
) -> AppendHeaders<[(header::HeaderName, String); 1]> {
    let secure = match state.config.public_url.scheme() {
        "https" => "; Secure",
        _ => "",
    };
    // `Lax`: other sites cannot confirm for the person, but the way back from Entra brings the cookie
    let cookie = format!(
        "{name}={value}; Path={COOKIE_PATH}; Max-Age={}; HttpOnly; SameSite=Lax{secure}",
        lifetime.as_secs()
    );
    AppendHeaders([(header::SET_COOKIE, cookie)])
}

/// The client's address, which was checked, with what every return carries.
fn return_address(state: &AppState, redirect_uri: &str, client_state: Option<&str>) -> Url {
    let mut target = Url::parse(redirect_uri).expect("it was parsed when it was checked");
    let mut query = target.query_pairs_mut();
    if let Some(client_state) = client_state {
        query.append_pair("state", client_state);
    }
    query.append_pair("iss", &state.config.origin());
    drop(query);
    target
}

fn return_error(
    state: &AppState,
    redirect_uri: &str,
    client_state: Option<&str>,
    error: &OauthError,
) -> Response {
    let mut target = return_address(state, redirect_uri, client_state);
    target
        .query_pairs_mut()
        .append_pair("error", error.code)
        .append_pair("error_description", &error.description);
    Redirect::to(target.as_str()).into_response()
}

//! The credentials of environments. Secrets go in and never come out.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Error,
    credential::{Credential, CredentialAuth},
    environment::Environment,
};
use switchboard_db::credentials::Secret;
use switchboard_engine::{
    check::CredentialCheck,
    mcp::oauth::{SignInResult, unknown_sign_in},
};
use url::Url;
use utoipa::ToSchema;

use super::{DONE, List};
use crate::{
    AppState,
    access::{Access, CONFIGURE},
    error::{ApiError, ApiResult, Body, Failures, Ids},
};

/// The page of the web app a browser comes back to after a sign-in to an MCP server.
const CALLBACK: &str = "/oauth/callback";

const READING: &str = "reading credentials";
const CHANGING: &str = "changing credentials";

/// The environment, for who may configure its workspace.
async fn environment(
    state: &AppState,
    access: &Access,
    id: &str,
    doing: &str,
) -> ApiResult<Environment> {
    let found = state.db.environment(id).await?;
    access.check(found, CONFIGURE, "the environment", doing)
}

/// The credential, for who may configure the workspace of its environment.
async fn credential(state: &AppState, access: &Access, id: &str) -> ApiResult<Credential> {
    const WHAT: &str = "the credential";
    let credential = state.db.credential(id).await?;
    let credential = credential.ok_or_else(|| Error::not_found(WHAT))?;
    let environment = state.db.environment(&credential.environment_id).await?;
    access.check(environment, CONFIGURE, WHAT, CHANGING)?;
    Ok(credential)
}

/// Credentials that work without a secret anyone enters lend Switchboard's own standing to a workspace: its
/// identity, or the key of a GitHub App. Only admins decide where that goes.
pub fn check_kind(access: &Access, auth: &CredentialAuth) -> ApiResult<()> {
    match auth {
        CredentialAuth::AzureIdentity { .. } | CredentialAuth::GithubApp(_) => {
            access.require_admin("change credentials of this kind")
        }
        CredentialAuth::StaticBearer { .. }
        | CredentialAuth::McpOauth { .. }
        | CredentialAuth::EnvironmentVariable { .. } => Ok(()),
    }
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CredentialSpec {
    pub display_name: String,
    pub auth: CredentialAuth,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CredentialUpdate {
    /// The revision the change is based on; refused when someone saved since.
    pub based_on: i32,
    #[serde(flatten)]
    pub spec: CredentialSpec,
}

/// It has no `Debug`, so that it cannot end up in a log.
#[derive(Deserialize, ToSchema)]
pub struct SecretInput {
    /// The credential's revision as the person saw it: the secret goes to the hosts it names, and to no others.
    pub based_on: i32,
    /// The token or the variable's value.
    pub token: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SignInPage {
    /// Where the person signs in; the browser comes back to `/oauth/callback` of the web app afterwards.
    #[schema(value_type = String, format = "uri")]
    pub url: Url,
}

#[utoipa::path(get, path = "/v1/environments/{id}/credentials", tag = "environments", operation_id = "list_credentials",
    params(("id" = String, Path)), responses((status = 200, body = List<Credential>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Credential>>> {
    environment(&state, &access, &id, READING).await?;
    let data = state.db.credentials(&id).await?;
    Ok(Json(List { data }))
}

/// Creates a credential without its secret. Only admins create one that uses Switchboard's own identity or a GitHub
/// App.
#[utoipa::path(post, path = "/v1/environments/{id}/credentials", tag = "environments", operation_id = "create_credential",
    params(("id" = String, Path)), request_body = CredentialSpec,
    responses((status = 201, body = Credential), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(spec): Body<CredentialSpec>,
) -> ApiResult<(StatusCode, Json<Credential>)> {
    environment(&state, &access, &id, CHANGING).await?;
    check_kind(&access, &spec.auth)?;
    state.engine.mcp().check_allowed(&spec.auth)?;
    let credential = state
        .db
        .create_credential(&id, &spec.display_name, &spec.auth, None)
        .await?;
    Ok((StatusCode::CREATED, Json(credential)))
}

/// Changes name and hosts; kind and server stay. When a host is added, the stored secret is dropped and has to be
/// entered again: a secret reaches only the hosts it was entered for.
#[utoipa::path(put, path = "/v1/credentials/{id}", tag = "environments", operation_id = "update_credential",
    params(("id" = String, Path)), request_body = CredentialUpdate,
    responses((status = 200, body = Credential), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(CredentialUpdate { based_on, spec }): Body<CredentialUpdate>,
) -> ApiResult<Json<Credential>> {
    let current = credential(&state, &access, &id).await?;
    check_kind(&access, &current.auth)?;
    check_kind(&access, &spec.auth)?;
    state.engine.mcp().check_allowed(&spec.auth)?;
    let credential = state
        .db
        .update_credential(&id, based_on, &spec.display_name, &spec.auth)
        .await?;
    Ok(Json(credential))
}

#[utoipa::path(delete, path = "/v1/credentials/{id}", tag = "environments", operation_id = "delete_credential",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    let current = credential(&state, &access, &id).await?;
    check_kind(&access, &current.auth)?;
    state.db.delete_credential(&id).await?;
    Ok(DONE)
}

/// Stores a token or the value of a variable.
#[utoipa::path(put, path = "/v1/credentials/{id}/secret", tag = "environments", operation_id = "set_credential_secret",
    params(("id" = String, Path)), request_body = SecretInput, responses((status = 204), Failures))]
pub async fn set_secret(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(input): Body<SecretInput>,
) -> ApiResult<StatusCode> {
    let credential = credential(&state, &access, &id).await?;
    match credential.auth {
        CredentialAuth::StaticBearer { .. } | CredentialAuth::EnvironmentVariable { .. } => {}
        CredentialAuth::McpOauth { .. } => {
            return Err(ApiError::invalid("This credential needs a sign-in."));
        }
        CredentialAuth::GithubApp(_) | CredentialAuth::AzureIdentity { .. } => {
            return Err(ApiError::invalid("This credential needs no secret."));
        }
    }
    let token = input.token.trim();
    if token.is_empty() || token.contains(char::is_control) {
        return Err(ApiError::invalid("token: one line of text"));
    }
    let secret = Secret::Token {
        token: token.to_owned(),
    };
    state.db.enter_secret(&id, input.based_on, &secret).await?;
    Ok(DONE)
}

/// Starts the sign-in to an MCP server; only the person who starts it can finish it.
#[utoipa::path(post, path = "/v1/credentials/{id}/sign_in", tag = "environments", operation_id = "sign_in_credential",
    params(("id" = String, Path)), responses((status = 200, body = SignInPage), Failures))]
pub async fn sign_in(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<SignInPage>> {
    credential(&state, &access, &id).await?;
    let callback = state.config.address(CALLBACK);
    let url = state
        .engine
        .mcp()
        .start_sign_in(&id, &access.identity.id, callback.as_str())
        .await?;
    Ok(Json(SignInPage { url }))
}

/// Finishes a sign-in with what the browser brought back. A sign-in somebody else started is unknown.
#[utoipa::path(post, path = "/v1/credential_sign_ins", tag = "environments", operation_id = "finish_credential_sign_in",
    request_body = SignInResult, responses((status = 200, body = Credential), Failures))]
pub async fn finish_sign_in(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(result): Body<SignInResult>,
) -> ApiResult<Json<Credential>> {
    let person_id = &access.identity.id;
    let started = state.db.flow_credential(&result.state, person_id).await?;
    let id = started.ok_or_else(unknown_sign_in)?;
    // the right may have gone since the sign-in began
    credential(&state, &access, &id).await?;
    let mcp = state.engine.mcp();
    Ok(Json(mcp.finish_sign_in(person_id, result).await?))
}

/// Tries out a credential without a secret: gets a token for each account a GitHub App's credential names, or signs
/// in to the MCP server with Switchboard's identity. A GitHub App for all accounts is asked which ones these are, and
/// gets a token for the account of requests that name none when the credential names no account: not one for each
/// account GitHub lists.
#[utoipa::path(post, path = "/v1/credentials/{id}/check", tag = "environments", operation_id = "check_credential",
    params(("id" = String, Path)), responses((status = 200, body = CredentialCheck), Failures))]
pub async fn check(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<CredentialCheck>> {
    credential(&state, &access, &id).await?;
    Ok(Json(state.engine.check_credential(&id).await?))
}

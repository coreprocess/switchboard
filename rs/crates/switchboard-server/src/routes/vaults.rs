//! Vaults and their credentials. Secrets go in and never come out.

use std::{collections::BTreeMap, sync::Arc};

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Error,
    vault::{Credential, CredentialAuth, Vault},
};
use switchboard_db::credentials::Secret;
use url::Url;
use utoipa::ToSchema;

use super::{Archived, DONE, List, oauth};
use crate::{
    AppState,
    error::{ApiError, ApiResult, Body, Failures, Ids, Params},
};

#[derive(Debug, Deserialize, ToSchema)]
pub struct VaultSpec {
    pub display_name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct CredentialSpec {
    pub display_name: String,
    pub auth: CredentialAuth,
}

/// It has no `Debug`, so that it cannot end up in a log.
#[derive(Deserialize, ToSchema)]
pub struct SecretInput {
    /// The token or the variable's value.
    pub token: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SignInPage {
    /// Where the admin signs in; the browser comes back to the vault afterwards.
    #[schema(value_type = String, format = "uri")]
    pub url: Url,
}

#[utoipa::path(get, path = "/v1/vaults", tag = "vaults", operation_id = "list_vaults", params(Archived),
    responses((status = 200, body = List<Vault>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Vault>>> {
    let data = state.db.vaults(query.include_archived).await?;
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/vaults", tag = "vaults", operation_id = "create_vault", request_body = VaultSpec,
    responses((status = 201, body = Vault), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(spec): Body<VaultSpec>,
) -> ApiResult<(StatusCode, Json<Vault>)> {
    let vault = state
        .db
        .create_vault(&spec.display_name, &BTreeMap::new())
        .await?;
    Ok((StatusCode::CREATED, Json(vault)))
}

#[utoipa::path(get, path = "/v1/vaults/{id}", tag = "vaults", operation_id = "get_vault",
    params(("id" = String, Path)), responses((status = 200, body = Vault), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Vault>> {
    let vault = state.db.vault(&id).await?;
    Ok(Json(vault.ok_or_else(|| Error::not_found("the vault"))?))
}

#[utoipa::path(put, path = "/v1/vaults/{id}", tag = "vaults", operation_id = "update_vault",
    params(("id" = String, Path)), request_body = VaultSpec, responses((status = 200, body = Vault), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(spec): Body<VaultSpec>,
) -> ApiResult<Json<Vault>> {
    Ok(Json(state.db.rename_vault(&id, &spec.display_name).await?))
}

/// Archives the vault and deletes its credentials for good.
#[utoipa::path(post, path = "/v1/vaults/{id}/archive", tag = "vaults", operation_id = "archive_vault",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn archive(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.archive_vault(&id).await?;
    Ok(DONE)
}

#[utoipa::path(get, path = "/v1/vaults/{id}/credentials", tag = "vaults", operation_id = "list_credentials",
    params(("id" = String, Path)), responses((status = 200, body = List<Credential>), Failures))]
pub async fn credentials(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Credential>>> {
    let data = state.db.credentials(&id).await?;
    Ok(Json(List { data }))
}

/// Creates a credential without its secret.
#[utoipa::path(post, path = "/v1/vaults/{id}/credentials", tag = "vaults", operation_id = "create_credential",
    params(("id" = String, Path)), request_body = CredentialSpec,
    responses((status = 201, body = Credential), Failures))]
pub async fn create_credential(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(spec): Body<CredentialSpec>,
) -> ApiResult<(StatusCode, Json<Credential>)> {
    state.engine.mcp().check_allowed(&spec.auth)?;
    let credential = state
        .db
        .create_credential(&id, &spec.display_name, &spec.auth, None)
        .await?;
    Ok((StatusCode::CREATED, Json(credential)))
}

/// Changes name and hosts; kind and server stay.
#[utoipa::path(put, path = "/v1/credentials/{id}", tag = "vaults", operation_id = "update_credential",
    params(("id" = String, Path)), request_body = CredentialSpec,
    responses((status = 200, body = Credential), Failures))]
pub async fn update_credential(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(spec): Body<CredentialSpec>,
) -> ApiResult<Json<Credential>> {
    state.engine.mcp().check_allowed(&spec.auth)?;
    let credential = state
        .db
        .update_credential(&id, &spec.display_name, &spec.auth)
        .await?;
    Ok(Json(credential))
}

#[utoipa::path(delete, path = "/v1/credentials/{id}", tag = "vaults", operation_id = "delete_credential",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete_credential(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.delete_credential(&id).await?;
    Ok(DONE)
}

/// Stores a token or the value of a variable.
#[utoipa::path(put, path = "/v1/credentials/{id}/secret", tag = "vaults", operation_id = "set_credential_secret",
    params(("id" = String, Path)), request_body = SecretInput, responses((status = 204), Failures))]
pub async fn set_secret(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(input): Body<SecretInput>,
) -> ApiResult<StatusCode> {
    let credential = state
        .db
        .credential(&id)
        .await?
        .ok_or_else(|| Error::not_found("the credential"))?;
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
    state.db.store_secret(&id, &secret).await?;
    Ok(DONE)
}

/// Starts the sign-in to an MCP server.
#[utoipa::path(post, path = "/v1/credentials/{id}/sign_in", tag = "vaults", operation_id = "sign_in_credential",
    params(("id" = String, Path)), responses((status = 200, body = SignInPage), Failures))]
pub async fn sign_in(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<SignInPage>> {
    let callback = state.config.address(oauth::CALLBACK);
    let url = state
        .engine
        .mcp()
        .start_sign_in(&id, callback.as_str())
        .await?;
    Ok(Json(SignInPage { url }))
}

/// Tries out a credential without a secret: gets a token for each account of a GitHub App, or signs in to the MCP
/// server with Switchboard's identity.
#[utoipa::path(post, path = "/v1/credentials/{id}/check", tag = "vaults", operation_id = "check_credential",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn check(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.engine.check_credential(&id).await?;
    Ok(DONE)
}

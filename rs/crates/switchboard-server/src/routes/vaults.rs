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
    access::{Access, CONFIGURE},
    error::{ApiError, ApiResult, Body, Failures, Ids, Params},
};

const WHAT: &str = "the vault";
const READING: &str = "reading vaults";
const CHANGING: &str = "changing vaults";

#[derive(Debug, Deserialize, ToSchema)]
pub struct VaultCreate {
    /// The workspace the vault belongs to.
    pub space_id: String,
    pub display_name: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct VaultSpec {
    pub display_name: String,
}

/// The vault, for who may configure its workspace.
async fn vault(state: &AppState, access: &Access, id: &str, doing: &str) -> ApiResult<Vault> {
    access.check(state.db.vault(id).await?, CONFIGURE, WHAT, doing)
}

/// The credential, for who may configure the workspace of its vault.
async fn credential(state: &AppState, access: &Access, id: &str) -> ApiResult<Credential> {
    const WHAT: &str = "the credential";
    let credential = state.db.credential(id).await?;
    let credential = credential.ok_or_else(|| Error::not_found(WHAT))?;
    let vault = state.db.vault(&credential.vault_id).await?;
    access.check(vault, CONFIGURE, WHAT, CHANGING)?;
    Ok(credential)
}

/// Credentials that work without a secret anyone enters lend Switchboard's own standing to a workspace: its
/// identity, or the key of a GitHub App. Only admins decide where that goes.
fn check_kind(access: &Access, auth: &CredentialAuth) -> ApiResult<()> {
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
    access: Access,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<Vault>>> {
    let vaults = state.db.vaults(query.include_archived).await?;
    let data = access.only(vaults, CONFIGURE, query.space_id.as_deref());
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/vaults", tag = "vaults", operation_id = "create_vault", request_body = VaultCreate,
    responses((status = 201, body = Vault), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<VaultCreate>,
) -> ApiResult<(StatusCode, Json<Vault>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    let vault = state
        .db
        .create_vault(&new.space_id, &new.display_name, &BTreeMap::new())
        .await?;
    Ok((StatusCode::CREATED, Json(vault)))
}

#[utoipa::path(get, path = "/v1/vaults/{id}", tag = "vaults", operation_id = "get_vault",
    params(("id" = String, Path)), responses((status = 200, body = Vault), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Vault>> {
    Ok(Json(vault(&state, &access, &id, READING).await?))
}

#[utoipa::path(put, path = "/v1/vaults/{id}", tag = "vaults", operation_id = "update_vault",
    params(("id" = String, Path)), request_body = VaultSpec, responses((status = 200, body = Vault), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(spec): Body<VaultSpec>,
) -> ApiResult<Json<Vault>> {
    vault(&state, &access, &id, CHANGING).await?;
    Ok(Json(state.db.rename_vault(&id, &spec.display_name).await?))
}

/// Archives the vault and deletes its credentials for good. A vault with a credential only admins change is
/// archived by an admin.
#[utoipa::path(post, path = "/v1/vaults/{id}/archive", tag = "vaults", operation_id = "archive_vault",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn archive(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    vault(&state, &access, &id, CHANGING).await?;
    for credential in state.db.credentials(&id).await? {
        check_kind(&access, &credential.auth)?;
    }
    state.db.archive_vault(&id).await?;
    Ok(DONE)
}

#[utoipa::path(get, path = "/v1/vaults/{id}/credentials", tag = "vaults", operation_id = "list_credentials",
    params(("id" = String, Path)), responses((status = 200, body = List<Credential>), Failures))]
pub async fn credentials(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Credential>>> {
    vault(&state, &access, &id, READING).await?;
    let data = state.db.credentials(&id).await?;
    Ok(Json(List { data }))
}

/// Creates a credential without its secret. Only admins create one that uses Switchboard's own identity or a GitHub
/// App.
#[utoipa::path(post, path = "/v1/vaults/{id}/credentials", tag = "vaults", operation_id = "create_credential",
    params(("id" = String, Path)), request_body = CredentialSpec,
    responses((status = 201, body = Credential), Failures))]
pub async fn create_credential(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(spec): Body<CredentialSpec>,
) -> ApiResult<(StatusCode, Json<Credential>)> {
    vault(&state, &access, &id, CHANGING).await?;
    check_kind(&access, &spec.auth)?;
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
    access: Access,
    Ids(id): Ids<String>,
    Body(spec): Body<CredentialSpec>,
) -> ApiResult<Json<Credential>> {
    let current = credential(&state, &access, &id).await?;
    check_kind(&access, &current.auth)?;
    check_kind(&access, &spec.auth)?;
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
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    let current = credential(&state, &access, &id).await?;
    check_kind(&access, &current.auth)?;
    state.db.delete_credential(&id).await?;
    Ok(DONE)
}

/// Stores a token or the value of a variable.
#[utoipa::path(put, path = "/v1/credentials/{id}/secret", tag = "vaults", operation_id = "set_credential_secret",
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
    state.db.store_secret(&id, &secret).await?;
    Ok(DONE)
}

/// Starts the sign-in to an MCP server.
#[utoipa::path(post, path = "/v1/credentials/{id}/sign_in", tag = "vaults", operation_id = "sign_in_credential",
    params(("id" = String, Path)), responses((status = 200, body = SignInPage), Failures))]
pub async fn sign_in(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<SignInPage>> {
    credential(&state, &access, &id).await?;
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
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    credential(&state, &access, &id).await?;
    state.engine.check_credential(&id).await?;
    Ok(DONE)
}

//! What the web app asks first.

use std::sync::Arc;

use axum::{Json, extract::State};
use serde::Serialize;
use utoipa::ToSchema;

use crate::{
    AppState,
    access::Access,
    config::SignIn,
    error::{ApiResult, Failures},
    identity::Identity,
};

/// How to sign in.
#[derive(Debug, Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SignInConfig {
    Entra {
        tenant_id: String,
        client_id: String,
        /// What to request an access token for.
        scope: String,
    },
    /// Nobody signs in (development).
    Open,
}

/// How people sign in to this installation.
#[utoipa::path(get, path = "/v1/sign_in_config", tag = "setup", security(()),
    responses((status = 200, body = SignInConfig)))]
pub async fn sign_in_config(State(state): State<Arc<AppState>>) -> Json<SignInConfig> {
    Json(match &state.config.sign_in {
        SignIn::Open => SignInConfig::Open,
        SignIn::Entra {
            tenant_id,
            client_id,
        } => SignInConfig::Entra {
            tenant_id: tenant_id.clone(),
            client_id: client_id.clone(),
            scope: format!("{client_id}/.default"),
        },
    })
}

/// Who is signed in. Whoever asks is known from then on: admins can make them a member of a workspace.
#[utoipa::path(get, path = "/v1/me", tag = "setup", responses((status = 200, body = Identity), Failures))]
pub async fn me(State(state): State<Arc<AppState>>, access: Access) -> ApiResult<Json<Identity>> {
    state.db.see_person(&access.person()).await?;
    Ok(Json(access.identity))
}

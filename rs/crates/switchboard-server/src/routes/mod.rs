//! The routes of the API and who may use them.

mod agents;
mod deployments;
mod environments;
pub mod files;
mod memory;
mod models;
mod oauth;
mod services;
pub mod sessions;
mod setup;
mod skills;
mod spaces;
pub mod stream;
mod vaults;

use std::sync::Arc;

use axum::{Router, http::StatusCode};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::routes;

use crate::{ApiRouter, AppState};

/// A list without pages.
#[derive(Debug, Serialize, ToSchema)]
pub struct List<T: ToSchema> {
    pub data: Vec<T>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Archived {
    /// Also show archived entries.
    #[serde(default)]
    pub include_archived: bool,
    /// Only the entries of this workspace; those of all workspaces the person can see when absent.
    pub space_id: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Within {
    /// Only the entries of this workspace; those of all workspaces the person can see when absent.
    pub space_id: Option<String>,
}

const DONE: StatusCode = StatusCode::NO_CONTENT;

/// What a browser needs before anyone signed in.
pub fn for_everyone() -> ApiRouter {
    ApiRouter::new().routes(routes!(setup::sign_in_config))
}

/// Everything that happens in a workspace. Signing in is not enough for any of it: each handler asks
/// `Access` for the right the person needs in the workspace concerned.
pub fn for_users() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(setup::me))
        .routes(routes!(models::list))
        .routes(routes!(spaces::list))
        .routes(routes!(agents::list, agents::create))
        .routes(routes!(agents::get, agents::update))
        .routes(routes!(agents::versions))
        .routes(routes!(agents::archive))
        .routes(routes!(environments::list, environments::create))
        .routes(routes!(environments::get, environments::update))
        .routes(routes!(environments::archive))
        .routes(routes!(vaults::list, vaults::create))
        .routes(routes!(vaults::get, vaults::update))
        .routes(routes!(vaults::archive))
        .routes(routes!(vaults::credentials, vaults::create_credential))
        .routes(routes!(
            vaults::update_credential,
            vaults::delete_credential
        ))
        .routes(routes!(vaults::set_secret))
        .routes(routes!(vaults::sign_in))
        .routes(routes!(vaults::check))
        .routes(routes!(memory::list, memory::create))
        .routes(routes!(memory::get, memory::update))
        .routes(routes!(memory::archive))
        .routes(routes!(memory::memories))
        .routes(routes!(memory::memory, memory::write, memory::delete))
        .routes(routes!(memory::versions))
        .merge(skills::routes())
        .routes(routes!(deployments::list, deployments::create))
        .routes(routes!(deployments::get, deployments::update))
        .routes(routes!(deployments::archive))
        .routes(routes!(sessions::list, sessions::create))
        .routes(routes!(sessions::get, sessions::delete))
        .routes(routes!(sessions::events, sessions::send))
        .routes(routes!(sessions::archive))
        .routes(routes!(stream::follow))
        .merge(files::routes())
}

/// Workspaces and who may do what in them.
pub fn for_admins() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(spaces::create))
        .routes(routes!(spaces::update, spaces::delete))
        .routes(routes!(spaces::members))
        .routes(routes!(spaces::set_member, spaces::remove_member))
        .routes(routes!(spaces::people))
}

/// Addresses other services call; each checks its caller itself. They are not part of the API's description.
pub fn for_services() -> Router<Arc<AppState>> {
    Router::new()
        .merge(services::router())
        .merge(oauth::router())
}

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
}

const DONE: StatusCode = StatusCode::NO_CONTENT;

/// What a browser needs before anyone signed in.
pub fn for_everyone() -> ApiRouter {
    ApiRouter::new().routes(routes!(setup::sign_in_config))
}

/// Reading, and working with sessions.
pub fn for_users() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(setup::me))
        .routes(routes!(models::list))
        .routes(routes!(agents::list))
        .routes(routes!(agents::get))
        .routes(routes!(agents::versions))
        .routes(routes!(environments::list))
        .routes(routes!(environments::get))
        .routes(routes!(vaults::list))
        .routes(routes!(vaults::get))
        .routes(routes!(vaults::credentials))
        .routes(routes!(memory::list))
        .routes(routes!(memory::get))
        .routes(routes!(memory::memories))
        .routes(routes!(memory::memory))
        .routes(routes!(memory::versions))
        .routes(routes!(skills::list))
        .routes(routes!(skills::get))
        .routes(routes!(skills::version))
        .routes(routes!(deployments::list))
        .routes(routes!(deployments::get))
        .routes(routes!(sessions::list, sessions::create))
        .routes(routes!(sessions::get))
        .routes(routes!(sessions::events, sessions::send))
        .routes(routes!(stream::follow))
        .merge(files::for_users())
}

/// Changing definitions, and ending sessions.
pub fn for_admins() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(agents::create))
        .routes(routes!(agents::update))
        .routes(routes!(agents::archive))
        .routes(routes!(environments::create))
        .routes(routes!(environments::update))
        .routes(routes!(environments::archive))
        .routes(routes!(vaults::create))
        .routes(routes!(vaults::update))
        .routes(routes!(vaults::archive))
        .routes(routes!(vaults::create_credential))
        .routes(routes!(
            vaults::update_credential,
            vaults::delete_credential
        ))
        .routes(routes!(vaults::set_secret))
        .routes(routes!(vaults::sign_in))
        .routes(routes!(vaults::check))
        .routes(routes!(memory::create))
        .routes(routes!(memory::update))
        .routes(routes!(memory::archive))
        .routes(routes!(memory::write, memory::delete))
        .merge(skills::for_admins())
        .routes(routes!(deployments::create))
        .routes(routes!(deployments::update))
        .routes(routes!(deployments::archive))
        .routes(routes!(sessions::archive))
        .routes(routes!(sessions::delete))
}

/// Addresses other services call; each checks its caller itself. They are not part of the API's description.
pub fn for_services() -> Router<Arc<AppState>> {
    Router::new()
        .merge(services::router())
        .merge(oauth::router())
}

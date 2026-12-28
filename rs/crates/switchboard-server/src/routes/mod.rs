//! The routes of the API and who may use them.

pub mod agents;
mod channels;
mod credentials;
pub mod crews;
mod environments;
pub mod files;
mod mcp_configurations;
mod memory;
pub mod models;
mod professions;
mod services;
mod setup;
mod skills;
mod spaces;
pub mod stream;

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
        .routes(routes!(professions::list, professions::create))
        .routes(routes!(
            professions::get,
            professions::update,
            professions::delete
        ))
        .routes(routes!(professions::versions))
        .routes(routes!(professions::affected))
        .routes(routes!(environments::list, environments::create))
        .routes(routes!(
            environments::get,
            environments::update,
            environments::delete
        ))
        .routes(routes!(environments::affected))
        .routes(routes!(credentials::list, credentials::create))
        .routes(routes!(credentials::update, credentials::delete))
        .routes(routes!(credentials::set_secret))
        .routes(routes!(credentials::sign_in))
        .routes(routes!(credentials::finish_sign_in))
        .routes(routes!(credentials::check))
        .merge(skills::routes())
        .routes(routes!(memory::list, memory::create))
        .routes(routes!(memory::get, memory::update, memory::delete))
        .routes(routes!(memory::affected))
        .routes(routes!(memory::memories))
        .routes(routes!(
            memory::memory,
            memory::write_memory,
            memory::delete_memory
        ))
        .routes(routes!(memory::versions))
        .routes(routes!(crews::list, crews::start))
        .routes(routes!(crews::get))
        .routes(routes!(crews::set_budget))
        .routes(routes!(agents::get, agents::update, agents::delete))
        .routes(routes!(agents::setup))
        .routes(routes!(agents::send))
        .routes(routes!(agents::stop))
        .routes(routes!(agents::events))
        .routes(routes!(stream::follow))
        .routes(routes!(agents::loops))
        .routes(routes!(agents::end_loop))
        .routes(routes!(agents::cards))
        .routes(routes!(agents::click))
        .routes(routes!(agents::decide))
        .routes(routes!(agents::places))
        .merge(files::routes())
}

/// Workspaces and who may do what in them, the configurations of their MCP servers, channels, and what agents are
/// told about the models.
pub fn for_admins() -> ApiRouter {
    ApiRouter::new()
        .routes(routes!(models::set_note))
        .routes(routes!(channels::list))
        .routes(routes!(channels::assign))
        .routes(routes!(spaces::create))
        .routes(routes!(spaces::update, spaces::delete))
        .routes(routes!(spaces::members))
        .routes(routes!(spaces::set_member, spaces::remove_member))
        .routes(routes!(spaces::people))
        .routes(routes!(
            mcp_configurations::list,
            mcp_configurations::remove
        ))
        .routes(routes!(mcp_configurations::probe))
        .routes(routes!(mcp_configurations::page))
        .routes(routes!(mcp_configurations::call))
}

/// Addresses other services call; each checks its caller itself. They are not part of the API's description.
pub fn for_services() -> Router<Arc<AppState>> {
    services::router()
}

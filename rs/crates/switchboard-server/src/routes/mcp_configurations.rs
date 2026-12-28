//! Configuring the MCP servers of a workspace through the page each server brings (`spec/mcp-configuration.md`).
//! No route remembers anything: each reads the database and opens a connection of its own, so any pod answers.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, value::RawValue};
use switchboard_core::{
    Error,
    credential::{Credential, is_same_server},
    mcp_configuration::{Checked, McpConfiguration, is_error_result},
    space::Person,
};
use utoipa::{IntoParams, ToSchema};

use super::{DONE, List};
use crate::{
    AppState,
    error::{ApiResult, Body, Failures, Ids, Params},
    identity::Identity,
};

/// A server and how it is reached.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ServerChoice {
    /// The server's address; the workspace has to allow it.
    pub server: String,
    /// An environment of the workspace that names the server: the connection takes its credential for the server.
    /// A workspace has no credential of its own; without an environment Switchboard connects without one.
    pub environment_id: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ServerName {
    /// The server's address.
    pub server: String,
}

/// What a server says about its configuration.
#[derive(Debug, Serialize, ToSchema)]
pub struct ConfigurationOffer {
    /// The server brings a configuration page.
    pub has_page: bool,
    /// The server offers nothing without a configuration.
    pub is_required: bool,
}

/// What the web app needs to show a server's configuration page.
#[derive(Debug, Serialize, ToSchema)]
pub struct ConfigurationPage {
    /// The page: one HTML document of the server. It is not trusted and belongs into a frame that can reach nothing.
    pub html: String,
    /// What the server's tool was called with: the stored configuration, or none. It is the text the server wrote
    /// when it checked the configuration.
    #[schema(value_type = Value)]
    pub arguments: Box<RawValue>,
    /// What the tool answered: what can be configured. It is passed on as the server wrote it.
    #[schema(value_type = Value)]
    pub result: Box<RawValue>,
    pub is_required: bool,
    /// The revision of the stored configuration, which a change is based on; absent when there is none.
    pub revision: Option<i64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct PageCall {
    #[serde(flatten)]
    pub choice: ServerChoice,
    /// The tool the page calls. Only the tools the server lists for its configuration page can be called.
    pub name: String,
    #[serde(default)]
    pub arguments: Map<String, Value>,
    /// The revision of the configuration the page was opened with, absent when there was none. When the tool checks
    /// a configuration and another one is stored by now, nothing is saved.
    pub based_on: Option<i64>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct PageCallResult {
    /// What the tool answered, for the page. It is passed on as the server wrote it.
    #[schema(value_type = Value)]
    pub result: Box<RawValue>,
    /// What was stored: present when the tool checked a configuration and accepted it.
    pub saved: Option<McpConfiguration>,
}

/// The credential the connection takes, after checking that the workspace allows the server.
async fn credential_for(
    state: &AppState,
    space_id: &str,
    choice: &ServerChoice,
) -> ApiResult<Option<Credential>> {
    let space = state.db.space(space_id).await?;
    let space = space.ok_or_else(|| Error::not_found("the workspace"))?;
    space.spec.check_server(&choice.server)?;
    let Some(environment_id) = &choice.environment_id else {
        return Ok(None);
    };
    let environment = state.db.environment(environment_id).await?;
    let environment = environment
        .filter(|environment| environment.space_id == space.id)
        .ok_or_else(|| Error::invalid("environment_id: no environment of this workspace"))?;
    let servers = &environment.spec.mcp_servers;
    if !servers
        .iter()
        .any(|named| is_same_server(&named.url, &choice.server))
    {
        return Err(
            Error::invalid("environment_id: the environment does not use this MCP server").into(),
        );
    }
    let credential = state
        .db
        .credential_for_server(&environment.id, &choice.server);
    Ok(credential.await?)
}

/// What is stored for the MCP servers of a workspace, without asking any server and without the configurations
/// themselves.
#[utoipa::path(get, path = "/v1/spaces/{id}/mcp_configurations", tag = "spaces",
    operation_id = "list_mcp_configurations", params(("id" = String, Path)),
    responses((status = 200, body = List<McpConfiguration>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<McpConfiguration>>> {
    if state.db.space(&id).await?.is_none() {
        return Err(Error::not_found("the workspace").into());
    }
    let data = state.db.mcp_configurations(&id).await?;
    Ok(Json(List { data }))
}

/// Asks a server whether it brings a configuration page and whether it requires a configuration.
#[utoipa::path(post, path = "/v1/spaces/{id}/mcp_configurations/probe", tag = "spaces",
    operation_id = "probe_mcp_configuration", params(("id" = String, Path)), request_body = ServerChoice,
    responses((status = 200, body = ConfigurationOffer), Failures))]
pub async fn probe(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(choice): Body<ServerChoice>,
) -> ApiResult<Json<ConfigurationOffer>> {
    let credential = credential_for(&state, &id, &choice).await?;
    let mcp = state.engine.mcp();
    let declared = mcp.configuration_offer(&choice.server, credential).await?;
    Ok(Json(ConfigurationOffer {
        has_page: declared.is_some(),
        is_required: declared.is_some_and(|declaration| declaration.required),
    }))
}

/// Fetches a server's configuration page, with what can be configured and what is stored.
#[utoipa::path(post, path = "/v1/spaces/{id}/mcp_configurations/page", tag = "spaces",
    operation_id = "open_mcp_configuration", params(("id" = String, Path)), request_body = ServerChoice,
    responses((status = 200, body = ConfigurationPage), Failures))]
pub async fn page(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(choice): Body<ServerChoice>,
) -> ApiResult<Json<ConfigurationPage>> {
    let credential = credential_for(&state, &id, &choice).await?;
    let stored = state
        .db
        .mcp_configuration_value(&id, &choice.server)
        .await?;
    let value = stored.as_ref().map(|stored| stored.value.as_str());
    let mcp = state.engine.mcp();
    let page = mcp.configuration_page(&choice.server, credential, value);
    let page = page.await?;
    Ok(Json(ConfigurationPage {
        html: page.html,
        arguments: page.arguments,
        result: page.result,
        is_required: page.declaration.required,
        revision: stored.map(|stored| stored.revision),
    }))
}

/// Calls a tool of the server for its configuration page. When it is the tool that checks a configuration and the
/// server accepts it, the configuration is stored before the answer is given; when it cannot be stored, the request
/// fails and says why.
#[utoipa::path(post, path = "/v1/spaces/{id}/mcp_configurations/call", tag = "spaces",
    operation_id = "call_for_mcp_configuration", params(("id" = String, Path)), request_body = PageCall,
    responses((status = 200, body = PageCallResult), Failures))]
pub async fn call(
    State(state): State<Arc<AppState>>,
    identity: Identity,
    Ids(id): Ids<String>,
    Body(call): Body<PageCall>,
) -> ApiResult<Json<PageCallResult>> {
    let credential = credential_for(&state, &id, &call.choice).await?;
    let server = &call.choice.server;
    let mcp = state.engine.mcp();
    let called = mcp.call_for_page(server, credential, &call.name, &call.arguments);
    let called = called.await?;
    if !called.is_check || is_error_result(&called.result)? {
        return Ok(Json(PageCallResult {
            result: called.result,
            saved: None,
        }));
    }
    let checked = Checked::read(&called.result)?;
    let by = Person {
        id: identity.id,
        name: identity.name,
    };
    let saved = state
        .db
        .store_mcp_configuration(&id, server, call.based_on, &checked, &by)
        .await?;
    tracing::info!(space = %id, revision = saved.revision, bytes = checked.value.len(), "a configuration of an MCP server was stored");
    Ok(Json(PageCallResult {
        result: called.result,
        saved: Some(saved),
    }))
}

/// Removes the configuration of a server. A server that does not require one then offers everything it has.
#[utoipa::path(delete, path = "/v1/spaces/{id}/mcp_configurations", tag = "spaces",
    operation_id = "remove_mcp_configuration", params(("id" = String, Path), ServerName),
    responses((status = 204), Failures))]
pub async fn remove(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Params(name): Params<ServerName>,
) -> ApiResult<StatusCode> {
    if state.db.space(&id).await?.is_none() {
        return Err(Error::not_found("the workspace").into());
    }
    state.db.remove_mcp_configuration(&id, &name.server).await?;
    Ok(DONE)
}

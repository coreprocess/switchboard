//! Channels of integrations and the agents they belong to.

use std::sync::Arc;

use axum::{Json, extract::State};
use serde::Deserialize;
use switchboard_core::{Error, channel::Channel};
use utoipa::ToSchema;

use super::List;
use crate::{
    AppState,
    access::Access,
    error::{ApiResult, Body, Failures, Ids},
};

#[derive(Debug, Deserialize, ToSchema)]
pub struct ChannelAssignment {
    /// The agent that gets what nobody else is registered for; `null` takes the channel from the agent that has it.
    // without the attribute a forgotten field would count as `null`
    #[serde(deserialize_with = "Option::deserialize")]
    #[schema(required = true)]
    pub agent_id: Option<String>,
}

/// All channels Switchboard was added to, sorted by group and name.
#[utoipa::path(get, path = "/v1/channels", tag = "channels", operation_id = "list_channels",
    responses((status = 200, body = List<Channel>), Failures))]
pub async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<List<Channel>>> {
    let data = state.db.channels().await?;
    Ok(Json(List { data }))
}

/// Gives a channel to an agent or to none. The registrations of the crew that had it end.
#[utoipa::path(put, path = "/v1/channels/{id}/agent", tag = "channels", operation_id = "assign_channel",
    params(("id" = String, Path)), request_body = ChannelAssignment,
    responses((status = 200, body = Channel), Failures))]
pub async fn assign(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(ChannelAssignment { agent_id }): Body<ChannelAssignment>,
) -> ApiResult<Json<Channel>> {
    if state.db.channel(&id).await?.is_none() {
        return Err(Error::not_found("the channel").into());
    }
    if let Some(agent_id) = &agent_id
        && state.db.agent(agent_id).await?.is_none()
    {
        return Err(Error::invalid(format!("agent_id: there is no agent {agent_id}")).into());
    }
    let Some(channels) = &state.channels else {
        return Err(Error::conflict(
            "the integration this channel belongs to is switched off; no agent can get it",
        )
        .into());
    };
    let assigned = channels
        .assign(&id, agent_id.as_deref(), &access.person())
        .await?;
    Ok(Json(assigned))
}

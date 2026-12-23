//! The professions a client may start agents from, and the models it can choose.

use std::collections::HashMap;

use serde_json::{Value, json};
use switchboard_core::{Error, model::Processing, profession::ProfessionSummary, text::clip};

use crate::{
    AppState,
    access::{Access, START},
    error::{ApiError, ApiResult},
    routes::models::{ModelView, described},
};

const MAX_DESCRIPTION_CHARS: usize = 1_000;

/// The professions that are open to MCP clients, in the workspaces where the person may start agents.
async fn startable(state: &AppState, access: &Access) -> ApiResult<Vec<ProfessionSummary>> {
    let mut professions = state.db.professions().await?;
    professions.retain(|profession| profession.spec.setup.reachable_over_mcp);
    let professions = access.only(professions, START, None);
    Ok(professions
        .into_iter()
        .map(ProfessionSummary::from)
        .collect())
}

pub async fn list(state: &AppState, access: &Access) -> ApiResult<Value> {
    let workspaces = workspace_names(state).await?;
    // the professions are worth showing without the models
    let models = described(state).await.unwrap_or_else(|error| {
        tracing::warn!(error = error.message(), "the models could not be listed");
        Vec::new()
    });
    let places: HashMap<&str, &str> = models
        .iter()
        .map(|view| (view.model.id.as_str(), place(&view.model.processing)))
        .collect();
    let professions: Vec<Value> = startable(state, access)
        .await?
        .into_iter()
        .map(|profession| {
            json!({
                "id": profession.id,
                "name": profession.name,
                "workspace": workspaces.get(&profession.space_id),
                "description": profession.description.map(|text| clip(&text, MAX_DESCRIPTION_CHARS)),
                "processing": places.get(profession.model.id.as_str()).unwrap_or(&"unknown"),
                "model": profession.model,
            })
        })
        .collect();
    let models: Vec<Value> = models.iter().map(shown_model).collect();
    Ok(json!({"professions": professions, "models": models}))
}

pub async fn workspace_names(state: &AppState) -> ApiResult<HashMap<String, String>> {
    let spaces = state.db.spaces().await?.into_iter();
    Ok(spaces.map(|space| (space.id, space.spec.name)).collect())
}

fn shown_model(view: &ModelView) -> Value {
    json!({
        "id": view.model.id,
        "processing": place(&view.model.processing),
        "league": view.note.league,
        "strengths": view.note.strengths,
    })
}

/// `eu`, `us`, `global`, or the region's name.
fn place(processing: &Processing) -> &str {
    match processing {
        Processing::Eu => "eu",
        Processing::Us => "us",
        Processing::Global => "global",
        Processing::Region { name } => name,
    }
}

/// The profession with this ID or name, among those the person may start. A name can stand for one in each
/// workspace; then only the ID tells them apart.
pub async fn find(state: &AppState, access: &Access, wanted: &str) -> ApiResult<ProfessionSummary> {
    let wanted = wanted.trim();
    let mut professions = startable(state, access).await?;
    if let Some(index) = professions.iter().position(|known| known.id == wanted) {
        return Ok(professions.swap_remove(index));
    }
    let name = wanted.to_lowercase();
    professions.retain(|known| known.name.to_lowercase() == name);
    if professions.len() > 1 {
        return Err(ApiError::invalid(
            "profession: several workspaces have one with this name; use its ID (list_professions shows them)",
        ));
    }
    professions.pop().ok_or_else(|| {
        Error::not_found("a profession with this ID or name (list_professions shows them)").into()
    })
}

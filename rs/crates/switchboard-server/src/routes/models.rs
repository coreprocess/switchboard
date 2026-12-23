//! The deployed models an agent can use, and what admins say about them.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Serialize;
use switchboard_core::{
    Error,
    model::{ModelInfo, ModelNote},
};
use utoipa::ToSchema;

use super::{DONE, List};
use crate::{
    AppState,
    access::Access,
    error::{ApiResult, Body, Failures, Ids},
};

/// A deployed model with the note agents and people see when they choose one.
#[derive(Debug, Serialize, ToSchema)]
pub struct ModelView {
    #[serde(flatten)]
    pub model: ModelInfo,
    #[serde(flatten)]
    pub note: ModelNote,
}

/// The deployed models, with the place each one processes requests in.
#[utoipa::path(get, path = "/v1/models", tag = "models", operation_id = "list_models",
    responses((status = 200, body = List<ModelView>), Failures))]
pub async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<List<ModelView>>> {
    let data = described(&state).await?;
    Ok(Json(List { data }))
}

/// The deployed models with their notes, sorted by name.
pub async fn described(state: &AppState) -> ApiResult<Vec<ModelView>> {
    let models = state.models.list().await?;
    let mut notes = state.db.model_notes().await?;
    let views = models.into_iter().map(|model| ModelView {
        note: notes.remove(&model.id).unwrap_or(ModelNote {
            league: None,
            strengths: None,
        }),
        model,
    });
    Ok(views.collect())
}

/// Says how strong a model is and what it is good at. Agents read it when they choose a model for others.
#[utoipa::path(put, path = "/v1/models/{id}/note", tag = "models", operation_id = "set_model_note",
    params(("id" = String, Path)), request_body = ModelNote, responses((status = 204), Failures))]
pub async fn set_note(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(note): Body<ModelNote>,
) -> ApiResult<StatusCode> {
    if state.models.find(&id).await?.is_none() {
        return Err(Error::not_found("the model").into());
    }
    state
        .db
        .set_model_note(&id, &note, &access.person())
        .await?;
    Ok(DONE)
}

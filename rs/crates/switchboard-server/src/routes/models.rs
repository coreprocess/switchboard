//! The deployed models an agent can use.

use std::sync::Arc;

use axum::{Json, extract::State};
use switchboard_core::model::ModelInfo;

use super::List;
use crate::{
    AppState,
    error::{ApiResult, Failures},
};

/// The deployed models, with the place each one processes requests in.
#[utoipa::path(get, path = "/v1/models", tag = "models", operation_id = "list_models",
    responses((status = 200, body = List<ModelInfo>), Failures))]
pub async fn list(State(state): State<Arc<AppState>>) -> ApiResult<Json<List<ModelInfo>>> {
    let data = state.models.list().await?;
    Ok(Json(List { data }))
}

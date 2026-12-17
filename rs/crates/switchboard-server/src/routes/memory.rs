//! Memory stores and their files.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::Deserialize;
use switchboard_core::{
    Error,
    memory::{Memory, MemoryActor, MemoryStore, MemoryVersion},
};
use switchboard_db::memories::{Expected, Written};
use utoipa::{IntoParams, ToSchema};

use super::{Archived, DONE, List};
use crate::{
    AppState,
    error::{ApiResult, Body, Failures, Ids, Params},
    identity::Identity,
};

const MAX_VERSIONS: i64 = 100;

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemoryStoreSpec {
    /// Also the directory name in the sandbox: `/mnt/memory/<name>`.
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct File {
    /// The file's path inside the store.
    pub path: String,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemoryContent {
    pub content: String,
    /// The content the change is based on; empty for a file that must not exist yet. Without it, the file is
    /// written whatever it holds now.
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Deletion {
    /// The file's path inside the store.
    pub path: String,
    /// The content the deletion is based on.
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

#[utoipa::path(get, path = "/v1/memory_stores", tag = "memory", operation_id = "list_memory_stores",
    params(Archived), responses((status = 200, body = List<MemoryStore>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    Params(query): Params<Archived>,
) -> ApiResult<Json<List<MemoryStore>>> {
    let data = state.db.memory_stores(query.include_archived).await?;
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/memory_stores", tag = "memory", operation_id = "create_memory_store",
    request_body = MemoryStoreSpec, responses((status = 201, body = MemoryStore), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    Body(spec): Body<MemoryStoreSpec>,
) -> ApiResult<(StatusCode, Json<MemoryStore>)> {
    let store = state
        .db
        .create_memory_store(&spec.name, spec.description.as_deref())
        .await?;
    Ok((StatusCode::CREATED, Json(store)))
}

#[utoipa::path(get, path = "/v1/memory_stores/{id}", tag = "memory", operation_id = "get_memory_store",
    params(("id" = String, Path)), responses((status = 200, body = MemoryStore), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<MemoryStore>> {
    Ok(Json(store(&state, &id).await?))
}

#[utoipa::path(put, path = "/v1/memory_stores/{id}", tag = "memory", operation_id = "update_memory_store",
    params(("id" = String, Path)), request_body = MemoryStoreSpec,
    responses((status = 200, body = MemoryStore), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Body(spec): Body<MemoryStoreSpec>,
) -> ApiResult<Json<MemoryStore>> {
    let store = state
        .db
        .update_memory_store(&id, &spec.name, spec.description.as_deref())
        .await?;
    Ok(Json(store))
}

#[utoipa::path(post, path = "/v1/memory_stores/{id}/archive", tag = "memory", operation_id = "archive_memory_store",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn archive(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    state.db.archive_memory_store(&id).await?;
    Ok(DONE)
}

/// The files of a store, sorted by path and without their content.
#[utoipa::path(get, path = "/v1/memory_stores/{id}/memories", tag = "memory", operation_id = "list_memories",
    params(("id" = String, Path)), responses((status = 200, body = List<Memory>), Failures))]
pub async fn memories(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Memory>>> {
    let data = state.db.memories(&id, false).await?;
    Ok(Json(List { data }))
}

/// One file with its content.
#[utoipa::path(get, path = "/v1/memory_stores/{id}/memory", tag = "memory", operation_id = "get_memory",
    params(("id" = String, Path), File), responses((status = 200, body = Memory), Failures))]
pub async fn memory(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Params(file): Params<File>,
) -> ApiResult<Json<Memory>> {
    let memory = state.db.memory(&id, &file.path).await?;
    Ok(Json(memory.ok_or_else(|| Error::not_found("the memory"))?))
}

#[utoipa::path(put, path = "/v1/memory_stores/{id}/memory", tag = "memory", operation_id = "write_memory",
    params(("id" = String, Path), File), request_body = MemoryContent,
    responses((status = 200, body = Memory), Failures))]
pub async fn write(
    State(state): State<Arc<AppState>>,
    identity: Identity,
    Ids(id): Ids<String>,
    Params(file): Params<File>,
    Body(input): Body<MemoryContent>,
) -> ApiResult<Json<Memory>> {
    if store(&state, &id).await?.archived_at.is_some() {
        return Err(Error::conflict("the memory store is archived").into());
    }
    let expected = expected(input.expected_sha256.as_deref());
    let actor = MemoryActor::Person {
        name: identity.name,
    };
    let written = state
        .db
        .write_memory(&id, &file.path, &input.content, expected, &actor)
        .await?;
    refuse_change(&written)?;
    memory(State(state), Ids(id), Params(file)).await
}

#[utoipa::path(delete, path = "/v1/memory_stores/{id}/memory", tag = "memory", operation_id = "delete_memory",
    params(("id" = String, Path), Deletion), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    identity: Identity,
    Ids(id): Ids<String>,
    Params(deletion): Params<Deletion>,
) -> ApiResult<StatusCode> {
    let expected = expected(deletion.expected_sha256.as_deref());
    let actor = MemoryActor::Person {
        name: identity.name,
    };
    let deleted = state
        .db
        .delete_memory(&id, &deletion.path, expected, &actor)
        .await?;
    refuse_change(&deleted)?;
    Ok(DONE)
}

/// The latest changes of one file, newest first.
#[utoipa::path(get, path = "/v1/memory_stores/{id}/memory_versions", tag = "memory",
    operation_id = "list_memory_versions", params(("id" = String, Path), File),
    responses((status = 200, body = List<MemoryVersion>), Failures))]
pub async fn versions(
    State(state): State<Arc<AppState>>,
    Ids(id): Ids<String>,
    Params(file): Params<File>,
) -> ApiResult<Json<List<MemoryVersion>>> {
    let data = state
        .db
        .memory_versions(&id, &file.path, MAX_VERSIONS)
        .await?;
    Ok(Json(List { data }))
}

async fn store(state: &AppState, id: &str) -> Result<MemoryStore, Error> {
    state
        .db
        .memory_store(id)
        .await?
        .ok_or_else(|| Error::not_found("the memory store"))
}

fn expected(hash: Option<&str>) -> Expected<'_> {
    match hash {
        None => Expected::Anything,
        Some("") => Expected::Absent,
        Some(hash) => Expected::Hash(hash),
    }
}

fn refuse_change(written: &Written) -> Result<(), Error> {
    match written {
        Written::Done => Ok(()),
        Written::Changed(_) => Err(Error::conflict(
            "the memory was changed meanwhile; load it again",
        )),
    }
}

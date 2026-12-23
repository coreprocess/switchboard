//! Memory stores and their files.

use std::sync::Arc;

use axum::{Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Error, Timestamp,
    memory::{Memory, MemoryActor, MemoryStore, MemoryVersion},
    profession::Affected,
};
use switchboard_db::{
    memories::{Expected, Written},
    setups::Used,
};
use utoipa::{IntoParams, ToSchema};

use super::{DONE, List, Within};
use crate::{
    AppState,
    access::{Access, CONFIGURE, READ},
    error::{ApiResult, Body, Failures, Ids, Params},
};

const CHANGING: &str = "changing memory stores";

/// How many changes of a file one page has.
const VERSIONS_PAGE: usize = 30;

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemoryStoreCreate {
    /// The workspace the store belongs to.
    pub space_id: String,
    #[serde(flatten)]
    pub spec: MemoryStoreSpec,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemoryStoreSpec {
    /// Also the directory name in the sandbox: `/mnt/memory/<name>`.
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct MemoryStoreUpdate {
    /// The `updated_at` the change is based on; refused when someone saved since.
    pub expected_updated_at: Timestamp,
    #[serde(flatten)]
    pub spec: MemoryStoreSpec,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct File {
    /// The file's path inside the store.
    pub path: String,
}

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct History {
    /// The file's path inside the store.
    pub path: String,
    /// `next` of the page before.
    pub before: Option<String>,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct MemoryVersionPage {
    pub data: Vec<MemoryVersion>,
    /// What to pass as `before` for the next page; absent on the last one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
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

#[utoipa::path(get, path = "/v1/memory-stores", tag = "memory", operation_id = "list_memory_stores",
    params(Within), responses((status = 200, body = List<MemoryStore>), Failures))]
pub async fn list(
    State(state): State<Arc<AppState>>,
    access: Access,
    Params(query): Params<Within>,
) -> ApiResult<Json<List<MemoryStore>>> {
    let stores = state.db.memory_stores().await?;
    let data = access.only(stores, READ, query.space_id.as_deref());
    Ok(Json(List { data }))
}

#[utoipa::path(post, path = "/v1/memory-stores", tag = "memory", operation_id = "create_memory_store",
    request_body = MemoryStoreCreate, responses((status = 201, body = MemoryStore), Failures))]
pub async fn create(
    State(state): State<Arc<AppState>>,
    access: Access,
    Body(new): Body<MemoryStoreCreate>,
) -> ApiResult<(StatusCode, Json<MemoryStore>)> {
    access.require(&new.space_id, CONFIGURE, "the workspace", CHANGING)?;
    let store = state
        .db
        .create_memory_store(
            &new.space_id,
            &new.spec.name,
            new.spec.description.as_deref(),
        )
        .await?;
    Ok((StatusCode::CREATED, Json(store)))
}

#[utoipa::path(get, path = "/v1/memory-stores/{id}", tag = "memory", operation_id = "get_memory_store",
    params(("id" = String, Path)), responses((status = 200, body = MemoryStore), Failures))]
pub async fn get(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<MemoryStore>> {
    Ok(Json(readable(&state, &access, &id).await?))
}

#[utoipa::path(put, path = "/v1/memory-stores/{id}", tag = "memory", operation_id = "update_memory_store",
    params(("id" = String, Path)), request_body = MemoryStoreUpdate,
    responses((status = 200, body = MemoryStore), Failures))]
pub async fn update(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Body(MemoryStoreUpdate {
        expected_updated_at,
        spec,
    }): Body<MemoryStoreUpdate>,
) -> ApiResult<Json<MemoryStore>> {
    changeable(&state, &access, &id).await?;
    let store = state
        .db
        .update_memory_store(
            &id,
            expected_updated_at,
            &spec.name,
            spec.description.as_deref(),
        )
        .await?;
    Ok(Json(store))
}

/// Deletes the store with everything in it. Whoever used it goes on without it.
#[utoipa::path(delete, path = "/v1/memory-stores/{id}", tag = "memory", operation_id = "delete_memory_store",
    params(("id" = String, Path)), responses((status = 204), Failures))]
pub async fn delete(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<StatusCode> {
    changeable(&state, &access, &id).await?;
    state.db.delete_memory_store(&id).await?;
    Ok(DONE)
}

/// Who works with it now: whom a change reaches.
#[utoipa::path(get, path = "/v1/memory-stores/{id}/affected", tag = "memory", operation_id = "get_affected_by_memory_store",
    params(("id" = String, Path)), responses((status = 200, body = Affected), Failures))]
pub async fn affected(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<Affected>> {
    let space_id = changeable(&state, &access, &id).await?.space_id;
    let affected = state.db.affected(&space_id, Used::MemoryStore(&id)).await?;
    Ok(Json(affected))
}

/// The files of a store, sorted by path and without their content.
#[utoipa::path(get, path = "/v1/memory-stores/{id}/memories", tag = "memory", operation_id = "list_memories",
    params(("id" = String, Path)), responses((status = 200, body = List<Memory>), Failures))]
pub async fn memories(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
) -> ApiResult<Json<List<Memory>>> {
    readable(&state, &access, &id).await?;
    let data = state.db.memories(&id, false).await?;
    Ok(Json(List { data }))
}

/// One file with its content.
#[utoipa::path(get, path = "/v1/memory-stores/{id}/memory", tag = "memory", operation_id = "get_memory",
    params(("id" = String, Path), File), responses((status = 200, body = Memory), Failures))]
pub async fn memory(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(file): Params<File>,
) -> ApiResult<Json<Memory>> {
    readable(&state, &access, &id).await?;
    Ok(Json(file_of(&state, &id, &file.path).await?))
}

#[utoipa::path(put, path = "/v1/memory-stores/{id}/memory", tag = "memory", operation_id = "write_memory",
    params(("id" = String, Path), File), request_body = MemoryContent,
    responses((status = 200, body = Memory), Failures))]
pub async fn write_memory(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(file): Params<File>,
    Body(input): Body<MemoryContent>,
) -> ApiResult<Json<Memory>> {
    changeable(&state, &access, &id).await?;
    let expected = expected(input.expected_sha256.as_deref());
    let actor = MemoryActor::Person {
        name: access.identity.name,
    };
    let written = state
        .db
        .write_memory(&id, &file.path, &input.content, expected, &actor)
        .await?;
    refuse_change(&written)?;
    Ok(Json(file_of(&state, &id, &file.path).await?))
}

#[utoipa::path(delete, path = "/v1/memory-stores/{id}/memory", tag = "memory", operation_id = "delete_memory",
    params(("id" = String, Path), Deletion), responses((status = 204), Failures))]
pub async fn delete_memory(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(deletion): Params<Deletion>,
) -> ApiResult<StatusCode> {
    changeable(&state, &access, &id).await?;
    let expected = expected(deletion.expected_sha256.as_deref());
    let actor = MemoryActor::Person {
        name: access.identity.name,
    };
    let deleted = state
        .db
        .delete_memory(&id, &deletion.path, expected, &actor)
        .await?;
    refuse_change(&deleted)?;
    Ok(DONE)
}

/// The changes of one file, page by page, newest first.
#[utoipa::path(get, path = "/v1/memory-stores/{id}/memory_versions", tag = "memory",
    operation_id = "list_memory_versions", params(("id" = String, Path), History),
    responses((status = 200, body = MemoryVersionPage), Failures))]
pub async fn versions(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(history): Params<History>,
) -> ApiResult<Json<MemoryVersionPage>> {
    readable(&state, &access, &id).await?;
    let before = history.before.as_deref();
    // one more than a page has tells whether there are others
    let limit = i64::try_from(VERSIONS_PAGE + 1).unwrap_or(i64::MAX);
    let mut data = state
        .db
        .memory_versions(&id, &history.path, before, limit)
        .await?;
    let has_more = data.len() > VERSIONS_PAGE;
    data.truncate(VERSIONS_PAGE);
    let last = data.last().filter(|_| has_more);
    let next = last.map(|version| version.id.clone());
    Ok(Json(MemoryVersionPage { data, next }))
}

const WHAT: &str = "the memory store";

/// The store, for who may read what the workspace's agents remember.
async fn readable(state: &AppState, access: &Access, id: &str) -> ApiResult<MemoryStore> {
    let store = state.db.memory_store(id).await?;
    access.check(store, READ, WHAT, "reading memory stores")
}

/// The store, for who may configure its workspace.
async fn changeable(state: &AppState, access: &Access, id: &str) -> ApiResult<MemoryStore> {
    let store = state.db.memory_store(id).await?;
    access.check(store, CONFIGURE, WHAT, CHANGING)
}

async fn file_of(state: &AppState, store_id: &str, path: &str) -> Result<Memory, Error> {
    let memory = state.db.memory(store_id, path).await?;
    memory.ok_or_else(|| Error::not_found("the memory"))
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

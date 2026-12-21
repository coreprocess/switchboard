//! Memory stores, their files and the history of every file.

use std::collections::BTreeMap;

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    id::{Kind, new_id},
    memory::{
        Memory, MemoryActor, MemoryOperation, MemoryStore, MemoryVersion, content_hash,
        validate_memory_content, validate_memory_path, validate_store_name,
    },
};
use time::OffsetDateTime;

use crate::{Db, db_error};

#[derive(FromRow)]
struct StoreRow {
    id: String,
    space_id: String,
    name: String,
    description: Option<String>,
    metadata: Json<BTreeMap<String, String>>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    archived_at: Option<OffsetDateTime>,
}

impl From<StoreRow> for MemoryStore {
    fn from(row: StoreRow) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            name: row.name,
            description: row.description,
            metadata: row.metadata.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
            archived_at: row.archived_at.map(Into::into),
        }
    }
}

#[derive(FromRow)]
struct MemoryRow {
    id: String,
    store_id: String,
    path: String,
    content: Option<String>,
    content_sha256: String,
    size_bytes: i32,
    updated_at: OffsetDateTime,
}

impl From<MemoryRow> for Memory {
    fn from(row: MemoryRow) -> Self {
        Self {
            id: row.id,
            store_id: row.store_id,
            path: row.path,
            content_sha256: row.content_sha256,
            size_bytes: row.size_bytes,
            content: row.content,
            updated_at: row.updated_at.into(),
        }
    }
}

#[derive(FromRow)]
struct VersionRow {
    id: String,
    memory_id: String,
    path: String,
    operation: String,
    actor: Json<MemoryActor>,
    content: Option<String>,
    created_at: OffsetDateTime,
}

/// What a writer believes about the file it changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expected<'a> {
    Anything,
    Absent,
    /// The file has this content hash.
    Hash(&'a str),
}

/// The outcome of a conditional write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Written {
    Done,
    /// Someone else was faster; this is the file now (absent when they deleted it).
    Changed(Option<Memory>),
}

const WITH_CONTENT: &str =
    "id, store_id, path, content, content_sha256, octet_length(content) as size_bytes, updated_at";

impl Db {
    pub async fn memory_stores(&self, with_archived: bool) -> Result<Vec<MemoryStore>> {
        let rows: Vec<StoreRow> = sqlx::query_as(
            "select * from memory_stores where $1 or archived_at is null order by lower(name)",
        )
        .bind(with_archived)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(MemoryStore::from).collect())
    }

    pub async fn memory_store(&self, id: &str) -> Result<Option<MemoryStore>> {
        let row: Option<StoreRow> = sqlx::query_as("select * from memory_stores where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(MemoryStore::from))
    }

    pub async fn create_memory_store(
        &self,
        space_id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<MemoryStore> {
        validate_store_name(name)?;
        self.space_for(space_id).await?;
        let id = new_id(Kind::MemoryStore);
        let row: StoreRow = sqlx::query_as(
            "insert into memory_stores (id, space_id, name, description) values ($1, $2, $3, $4) returning *",
        )
        .bind(id)
        .bind(space_id)
        .bind(name)
        .bind(description)
        .fetch_one(&self.pool)
        .await
        .map_err(db_error("a memory store"))?;
        Ok(row.into())
    }

    pub async fn update_memory_store(
        &self,
        id: &str,
        name: &str,
        description: Option<&str>,
    ) -> Result<MemoryStore> {
        validate_store_name(name)?;
        let row: Option<StoreRow> = sqlx::query_as(
            "update memory_stores set name = $2, description = $3, updated_at = now()
             where id = $1 and archived_at is null returning *",
        )
        .bind(id)
        .bind(name)
        .bind(description)
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error("a memory store"))?;
        row.map(MemoryStore::from)
            .ok_or_else(|| Error::not_found("the memory store"))
    }

    pub async fn archive_memory_store(&self, id: &str) -> Result<()> {
        let used: Option<(String,)> = sqlx::query_as(
            "select name from deployments where archived_at is null
             and spec -> 'resources' @> jsonb_build_array(jsonb_build_object('memory_store_id', $1)) limit 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        if let Some((name,)) = used {
            return Err(Error::conflict(format!(
                "the deployment '{name}' still uses the memory store"
            )));
        }
        self.archive("memory_stores", id, "the memory store").await
    }

    /// The files of a store, sorted by path.
    pub async fn memories(&self, store_id: &str, with_content: bool) -> Result<Vec<Memory>> {
        let rows: Vec<MemoryRow> = sqlx::query_as(
            "select id, store_id, path, case when $2 then content end as content, content_sha256,
                    octet_length(content) as size_bytes, updated_at
             from memories where store_id = $1 order by path collate \"C\"",
        )
        .bind(store_id)
        .bind(with_content)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Memory::from).collect())
    }

    /// Some files of a store, with content.
    pub async fn memories_at(&self, store_id: &str, paths: &[String]) -> Result<Vec<Memory>> {
        let query =
            format!("select {WITH_CONTENT} from memories where store_id = $1 and path = any($2)");
        let rows: Vec<MemoryRow> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(store_id)
            .bind(paths)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Memory::from).collect())
    }

    pub async fn memory(&self, store_id: &str, path: &str) -> Result<Option<Memory>> {
        Ok(self.memories_at(store_id, &[path.to_owned()]).await?.pop())
    }

    /// Writes a file if it still is what the writer expects, and records the change.
    pub async fn write_memory(
        &self,
        store_id: &str,
        path: &str,
        content: &str,
        expected: Expected<'_>,
        actor: &MemoryActor,
    ) -> Result<Written> {
        validate_memory_path(path)?;
        validate_memory_content(content)?;
        let hash = content_hash(content);
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        lock_path(&mut tx, store_id, path).await?;
        let current = current_memory(&mut tx, store_id, path).await?;
        if !as_expected(expected, current.as_ref()) {
            return Ok(Written::Changed(current));
        }
        if current
            .as_ref()
            .is_some_and(|memory| memory.content_sha256 == hash)
        {
            return Ok(Written::Done);
        }
        let id = current.map_or_else(|| new_id(Kind::Memory), |memory| memory.id);
        sqlx::query(
            "insert into memories (id, store_id, path, content, content_sha256) values ($1, $2, $3, $4, $5)
             on conflict (store_id, path)
             do update set content = excluded.content, content_sha256 = excluded.content_sha256, updated_at = now()",
        )
        .bind(&id)
        .bind(store_id)
        .bind(path)
        .bind(content)
        .bind(&hash)
        .execute(&mut *tx)
        .await
        .map_err(db_error("a memory"))?;
        record(&mut tx, store_id, &id, path, "written", actor, content).await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(Written::Done)
    }

    /// Deletes a file if it still is what the writer expects; a file that is gone already counts as deleted.
    pub async fn delete_memory(
        &self,
        store_id: &str,
        path: &str,
        expected: Expected<'_>,
        actor: &MemoryActor,
    ) -> Result<Written> {
        let mut tx = self.pool.begin().await.map_err(Error::internal)?;
        lock_path(&mut tx, store_id, path).await?;
        let Some(current) = current_memory(&mut tx, store_id, path).await? else {
            return Ok(Written::Done);
        };
        if !as_expected(expected, Some(&current)) {
            return Ok(Written::Changed(Some(current)));
        }
        sqlx::query("delete from memories where id = $1")
            .bind(&current.id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let content = current.content.unwrap_or_default();
        record(
            &mut tx,
            store_id,
            &current.id,
            path,
            "deleted",
            actor,
            &content,
        )
        .await?;
        tx.commit().await.map_err(Error::internal)?;
        Ok(Written::Done)
    }

    /// The changes of one file, newest first.
    pub async fn memory_versions(
        &self,
        store_id: &str,
        path: &str,
        limit: i64,
    ) -> Result<Vec<MemoryVersion>> {
        let rows: Vec<VersionRow> = sqlx::query_as(
            "select id, memory_id, path, operation, actor, content, created_at from memory_versions
             where store_id = $1 and path = $2 order by created_at desc, id limit $3",
        )
        .bind(store_id)
        .bind(path)
        .bind(limit)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows
            .into_iter()
            .map(|row| MemoryVersion {
                id: row.id,
                memory_id: row.memory_id,
                path: row.path,
                operation: if row.operation == "deleted" {
                    MemoryOperation::Deleted
                } else {
                    MemoryOperation::Written
                },
                actor: row.actor.0,
                content: row.content,
                created_at: row.created_at.into(),
            })
            .collect())
    }
}

fn as_expected(expected: Expected<'_>, current: Option<&Memory>) -> bool {
    match (expected, current) {
        (Expected::Anything, _) | (Expected::Absent, None) => true,
        (Expected::Hash(hash), Some(memory)) => memory.content_sha256 == hash,
        (Expected::Absent, Some(_)) | (Expected::Hash(_), None) => false,
    }
}

/// Writers of one path take turns, also while the file does not exist yet.
async fn lock_path(tx: &mut sqlx::PgTransaction<'_>, store_id: &str, path: &str) -> Result<()> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(format!("{store_id}/{path}"))
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
    Ok(())
}

async fn current_memory(
    tx: &mut sqlx::PgTransaction<'_>,
    store_id: &str,
    path: &str,
) -> Result<Option<Memory>> {
    let query = format!("select {WITH_CONTENT} from memories where store_id = $1 and path = $2");
    let row: Option<MemoryRow> = sqlx::query_as(sqlx::AssertSqlSafe(query))
        .bind(store_id)
        .bind(path)
        .fetch_optional(&mut **tx)
        .await
        .map_err(Error::internal)?;
    Ok(row.map(Memory::from))
}

async fn record(
    tx: &mut sqlx::PgTransaction<'_>,
    store_id: &str,
    memory_id: &str,
    path: &str,
    operation: &str,
    actor: &MemoryActor,
    content: &str,
) -> Result<()> {
    sqlx::query(
        "insert into memory_versions (id, store_id, memory_id, path, operation, actor, content)
         values ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(new_id(Kind::MemoryVersion))
    .bind(store_id)
    .bind(memory_id)
    .bind(path)
    .bind(operation)
    .bind(Json(actor))
    .bind(content)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    Ok(())
}

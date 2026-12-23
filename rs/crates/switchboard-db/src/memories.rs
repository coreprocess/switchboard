//! Memory stores, their files and the history of every file.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    id::{Kind, new_id},
    memory::{
        Memory, MemoryActor, MemoryOperation, MemoryStore, MemoryVersion, content_hash,
        validate_memory_content, validate_memory_path, validate_store_name,
    },
    setup::Reference,
};
use time::OffsetDateTime;

use crate::{
    Db, commit, db_error,
    setups::{change_definitions, forget},
};

#[derive(FromRow)]
struct StoreRow {
    id: String,
    space_id: String,
    name: String,
    description: Option<String>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

impl From<StoreRow> for MemoryStore {
    fn from(row: StoreRow) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            name: row.name,
            description: row.description,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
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

fn no_store() -> Error {
    Error::not_found("the memory store")
}

impl Db {
    pub async fn memory_stores(&self) -> Result<Vec<MemoryStore>> {
        let rows: Vec<StoreRow> =
            sqlx::query_as("select * from memory_stores order by lower(name)")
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

    /// Changes name and description if nobody did since `expected`.
    pub async fn update_memory_store(
        &self,
        id: &str,
        expected: Timestamp,
        name: &str,
        description: Option<&str>,
    ) -> Result<MemoryStore> {
        validate_store_name(name)?;
        let row: Option<StoreRow> = sqlx::query_as(
            "update memory_stores set name = $2, description = $3, updated_at = now()
             where id = $1 and updated_at = $4 returning *",
        )
        .bind(id)
        .bind(name)
        .bind(description)
        .bind(OffsetDateTime::from(expected))
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error("a memory store"))?;
        row.map(MemoryStore::from)
            .ok_or_else(|| Error::conflict("the memory store was changed meanwhile; load it again"))
    }

    /// Deletes the store with everything in it; everyone who had it goes on without it.
    pub async fn delete_memory_store(&self, id: &str) -> Result<()> {
        let mut tx = self.begin().await?;
        let space_id: Option<String> =
            sqlx::query_scalar("select space_id from memory_stores where id = $1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Error::internal)?;
        let space_id = space_id.ok_or_else(no_store)?;
        change_definitions(&mut tx, &space_id).await?;
        forget(&mut tx, &space_id, Reference::MemoryStore(id)).await?;
        sqlx::query("delete from memory_stores where id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        commit(tx).await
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

    /// Writes a file for a person if it still is what the writer expects, and records the change.
    pub async fn write_memory(
        &self,
        store_id: &str,
        path: &str,
        content: &str,
        expected: Expected<'_>,
        actor: &MemoryActor,
    ) -> Result<Written> {
        let mut tx = self.begin().await?;
        let written = write(&mut tx, store_id, path, content, expected, actor).await?;
        commit(tx).await?;
        Ok(written)
    }

    /// Deletes a file for a person if it still is what the writer expects; a file that is gone already counts as
    /// deleted.
    pub async fn delete_memory(
        &self,
        store_id: &str,
        path: &str,
        expected: Expected<'_>,
        actor: &MemoryActor,
    ) -> Result<Written> {
        let mut tx = self.begin().await?;
        let written = delete(&mut tx, store_id, path, expected, actor).await?;
        commit(tx).await?;
        Ok(written)
    }

    /// The changes of one file, newest first; those before the one with the ID `before` when it is given.
    pub async fn memory_versions(
        &self,
        store_id: &str,
        path: &str,
        before: Option<&str>,
        limit: i64,
    ) -> Result<Vec<MemoryVersion>> {
        let rows: Vec<VersionRow> = sqlx::query_as(
            "select id, memory_id, path, operation, actor, content, created_at from memory_versions
             where store_id = $1 and path = $2
               and ($3::text is null
                    or (created_at, id) < (select created_at, id from memory_versions where id = $3))
             order by created_at desc, id desc limit $4",
        )
        .bind(store_id)
        .bind(path)
        .bind(before)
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

/// Writes a file if it still is what the writer expects, and records the change.
pub(crate) async fn write(
    tx: &mut sqlx::PgTransaction<'_>,
    store_id: &str,
    path: &str,
    content: &str,
    expected: Expected<'_>,
    actor: &MemoryActor,
) -> Result<Written> {
    validate_memory_path(path)?;
    validate_memory_content(content)?;
    let hash = content_hash(content);
    lock_store(tx, store_id).await?;
    let current = current_memory(tx, store_id, path).await?;
    if !as_expected(expected, current.as_ref()) {
        return Ok(Written::Changed(current));
    }
    if current
        .as_ref()
        .is_some_and(|memory| memory.content_sha256 == hash)
    {
        return Ok(Written::Done);
    }
    let id = match current {
        Some(memory) => memory.id,
        None => {
            check_place(tx, store_id, path).await?;
            new_id(Kind::Memory)
        }
    };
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
    .execute(&mut **tx)
    .await
    .map_err(db_error("a memory"))?;
    record(tx, store_id, &id, path, "written", actor, content).await?;
    Ok(Written::Done)
}

/// Deletes a file if it still is what the writer expects; a file that is gone already counts as deleted.
pub(crate) async fn delete(
    tx: &mut sqlx::PgTransaction<'_>,
    store_id: &str,
    path: &str,
    expected: Expected<'_>,
    actor: &MemoryActor,
) -> Result<Written> {
    lock_store(tx, store_id).await?;
    let Some(current) = current_memory(tx, store_id, path).await? else {
        return Ok(Written::Done);
    };
    if !as_expected(expected, Some(&current)) {
        return Ok(Written::Changed(Some(current)));
    }
    sqlx::query("delete from memories where id = $1")
        .bind(&current.id)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
    let content = current.content.unwrap_or_default();
    record(tx, store_id, &current.id, path, "deleted", actor, &content).await?;
    Ok(Written::Done)
}

/// Writers of one store take turns: whether a file may be written depends on the others.
async fn lock_store(tx: &mut sqlx::PgTransaction<'_>, store_id: &str) -> Result<()> {
    let known: Option<i32> =
        sqlx::query_scalar("select 1 from memory_stores where id = $1 for no key update")
            .bind(store_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(Error::internal)?;
    known.map(drop).ok_or_else(no_store)
}

/// Memories become files in sandboxes, where a path is either a file or a directory.
async fn check_place(tx: &mut sqlx::PgTransaction<'_>, store_id: &str, path: &str) -> Result<()> {
    let directories: Vec<&str> = path
        .match_indices('/')
        .map(|(end, _)| &path[..end])
        .collect();
    let clash: Option<String> = sqlx::query_scalar(
        "select path from memories where store_id = $1 and (path = any($2) or starts_with(path, $3 || '/'))
         order by path collate \"C\" limit 1",
    )
    .bind(store_id)
    .bind(directories)
    .bind(path)
    .fetch_optional(&mut **tx)
    .await
    .map_err(Error::internal)?;
    match clash {
        Some(other) => Err(Error::invalid(format!(
            "the store has the file '{other}', and a path cannot be a file and a directory"
        ))),
        None => Ok(()),
    }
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

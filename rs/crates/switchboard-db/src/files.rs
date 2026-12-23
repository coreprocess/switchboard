//! Files that come with messages. A file stays as long as a message refers to it.

use sqlx::FromRow;
use switchboard_core::{
    Error, Result,
    id::{Kind, new_id},
    message::FileRef,
};

use crate::{Db, commit};

#[derive(FromRow)]
struct Row {
    id: String,
    name: String,
    media_type: String,
    size_bytes: i64,
}

impl From<Row> for FileRef {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            name: row.name,
            media_type: row.media_type,
            size_bytes: row.size_bytes,
        }
    }
}

const SELECT: &str =
    "select f.id, f.name, f.media_type, octet_length(f.content)::bigint as size_bytes from files f";

pub(crate) async fn insert_file(
    executor: impl sqlx::PgExecutor<'_>,
    name: &str,
    media_type: &str,
    content: &[u8],
    uploaded_by: Option<&str>,
) -> Result<FileRef> {
    let id = new_id(Kind::File);
    sqlx::query(
        "insert into files (id, name, media_type, content, uploaded_by) values ($1, $2, $3, $4, $5)",
    )
    .bind(&id)
    .bind(name)
    .bind(media_type)
    .bind(content)
    .bind(uploaded_by)
    .execute(executor)
    .await
    .map_err(Error::internal)?;
    Ok(FileRef {
        id,
        name: name.to_owned(),
        media_type: media_type.to_owned(),
        size_bytes: i64::try_from(content.len()).map_err(Error::internal)?,
    })
}

/// Makes the files belong to a message of the agent, in this order; every one of them has to be there.
/// `is_for_agent`: they are put into its sandbox, once more when the agent got them before and may have removed them.
pub(crate) async fn refer(
    tx: &mut sqlx::PgTransaction<'_>,
    agent_id: &str,
    file_ids: &[String],
    is_for_agent: bool,
) -> Result<Vec<FileRef>> {
    let mut files = Vec::with_capacity(file_ids.len());
    for id in file_ids {
        // the lock keeps the cleanup from taking the file away meanwhile
        let query = format!("{SELECT} where f.id = $1 for share");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(Error::internal)?;
        let row = row.ok_or_else(|| {
            Error::invalid(format!("the file {id} is gone; upload the file again"))
        })?;
        sqlx::query(
            "insert into file_refs (file_id, agent_id, is_for_agent) values ($1, $2, $3)
             on conflict (file_id, agent_id) do update set
                 is_for_agent = file_refs.is_for_agent or excluded.is_for_agent,
                 placed_in = case when excluded.is_for_agent then null else file_refs.placed_in end",
        )
        .bind(id)
        .bind(agent_id)
        .bind(is_for_agent)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
        files.push(row.into());
    }
    Ok(files)
}

impl Db {
    /// Stores a file. Agents read the name as part of a path, so it must be neutral (`text::neutralise`) and name no
    /// folder. `uploaded_by` is the person who sent it over the API.
    pub async fn put_file(
        &self,
        name: &str,
        media_type: &str,
        content: &[u8],
        uploaded_by: Option<&str>,
    ) -> Result<FileRef> {
        insert_file(&self.pool, name, media_type, content, uploaded_by).await
    }

    /// The file with its content.
    pub async fn file(&self, id: &str) -> Result<Option<(FileRef, Vec<u8>)>> {
        let query = format!("{SELECT} where f.id = $1");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        let Some(row) = row else { return Ok(None) };
        let content: Option<Vec<u8>> =
            sqlx::query_scalar("select content from files where id = $1")
                .bind(id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(content.map(|content| (row.into(), content)))
    }

    /// Whether this person uploaded the file.
    pub async fn is_upload_of(&self, person_id: &str, file_id: &str) -> Result<bool> {
        sqlx::query_scalar("select exists (select 1 from files where id = $2 and uploaded_by = $1)")
            .bind(person_id)
            .bind(file_id)
            .fetch_one(&self.pool)
            .await
            .map_err(Error::internal)
    }

    /// Whether a message of the agent refers to the file. Whoever may read the agent may read these files, and no
    /// others.
    pub async fn agent_has_file(&self, agent_id: &str, file_id: &str) -> Result<bool> {
        sqlx::query_scalar(
            "select exists (select 1 from file_refs where agent_id = $1 and file_id = $2)",
        )
        .bind(agent_id)
        .bind(file_id)
        .fetch_one(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// The agent's files that the sandbox does not have yet.
    pub async fn missing_files(&self, agent_id: &str, provider_id: &str) -> Result<Vec<FileRef>> {
        let query = format!(
            "{SELECT} join file_refs r on r.file_id = f.id
             where r.agent_id = $1 and r.is_for_agent and r.placed_in is distinct from $2 order by r.created_at"
        );
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(agent_id)
            .bind(provider_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(FileRef::from).collect())
    }

    pub async fn set_file_placed(
        &self,
        agent_id: &str,
        file_id: &str,
        provider_id: &str,
    ) -> Result<()> {
        sqlx::query("update file_refs set placed_in = $3 where agent_id = $1 and file_id = $2")
            .bind(agent_id)
            .bind(file_id)
            .bind(provider_id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// Removes the files no message refers to any more, or a day after their upload still does not; returns how many.
    pub async fn remove_unused_files(&self) -> Result<u64> {
        let mut tx = self.begin().await?;
        let unused: Vec<String> = sqlx::query_scalar(
            "select id from files f where f.created_at < now() - interval '1 day'
             and not exists (select 1 from file_refs r where r.file_id = f.id) for update skip locked",
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(Error::internal)?;
        // a statement of its own: it sees the messages that took a file just before it was locked
        let done = sqlx::query(
            "delete from files f where f.id = any($1)
             and not exists (select 1 from file_refs r where r.file_id = f.id)",
        )
        .bind(unused)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        commit(tx).await?;
        Ok(done.rows_affected())
    }
}

//! Files: attachments, histories and other content sessions get.

use sqlx::FromRow;
use switchboard_core::{
    Error, Result, Timestamp,
    id::{Kind, new_id},
};

use crate::Db;

#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct FileInfo {
    pub id: String,
    pub name: String,
    pub media_type: String,
    pub size_bytes: i32,
    #[sqlx(try_from = "time::OffsetDateTime")]
    pub created_at: Timestamp,
}

/// What is said about files whose sender names no type.
const UNKNOWN_TYPE: &str = "application/octet-stream";

fn no_upload(id: &str) -> Error {
    Error::not_found(format!("the upload {id}"))
}

/// Hands uploads to a session. An upload stays with the first session that got it.
pub(crate) async fn give_uploads(
    tx: &mut sqlx::PgTransaction<'_>,
    session_id: &str,
    ids: &[String],
) -> Result<()> {
    for id in ids {
        let given = sqlx::query(
            "update files set session_id = $1 where id = $2 and direction = 'in'
             and coalesce(session_id, $1) = $1",
        )
        .bind(session_id)
        .bind(id)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
        if given.rows_affected() == 0 {
            return Err(Error::conflict(format!(
                "the upload {id} is gone or belongs to another conversation; upload the file again"
            )));
        }
    }
    Ok(())
}

/// Stores a file an agent shares and returns its ID.
pub(crate) async fn put_shared(
    tx: &mut sqlx::PgTransaction<'_>,
    session_id: &str,
    name: &str,
    content: &[u8],
) -> Result<String> {
    let id = new_id(Kind::File);
    sqlx::query(
        "insert into files (id, name, media_type, content, session_id, direction)
         values ($1, $2, $3, $4, $5, 'out')",
    )
    .bind(&id)
    .bind(name)
    .bind(UNKNOWN_TYPE)
    .bind(content)
    .bind(session_id)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    Ok(id)
}

impl Db {
    /// Stores a file. `uploaded_by` is the person who sent it over the API; files Switchboard makes have none.
    pub async fn put_file(
        &self,
        name: &str,
        media_type: &str,
        content: &[u8],
        uploaded_by: Option<&str>,
    ) -> Result<String> {
        let id = new_id(Kind::File);
        sqlx::query(
            "insert into files (id, name, media_type, content, uploaded_by) values ($1, $2, $3, $4, $5)",
        )
        .bind(&id)
        .bind(name)
        .bind(media_type)
        .bind(content)
        .bind(uploaded_by)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(id)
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

    pub async fn file_info(&self, id: &str) -> Result<Option<FileInfo>> {
        sqlx::query_as(
            "select id, name, media_type, length(content) as size_bytes, created_at from files where id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Stores a file for the sandbox of a session that is named later. Agents read the name as part of a path, so
    /// it must be neutral (`text::neutralise`). Uploads nobody used within a day are dropped.
    pub async fn put_upload(&self, name: &str, content: &[u8]) -> Result<String> {
        sqlx::query(
            "delete from files where direction = 'in' and session_id is null
             and created_at < now() - interval '1 day'",
        )
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        let id = new_id(Kind::File);
        sqlx::query(
            "insert into files (id, name, media_type, content, direction) values ($1, $2, $3, $4, 'in')",
        )
        .bind(&id)
        .bind(name)
        .bind(UNKNOWN_TYPE)
        .bind(content)
        .execute(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(id)
    }

    /// These uploads, in this order; every one of them has to be there.
    pub async fn uploads(&self, ids: &[String]) -> Result<Vec<FileInfo>> {
        let mut uploads = Vec::with_capacity(ids.len());
        for id in ids {
            let upload = sqlx::query_as(
                "select id, name, media_type, length(content) as size_bytes, created_at from files
                 where id = $1 and direction = 'in'",
            )
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
            uploads.push(upload.ok_or_else(|| no_upload(id))?);
        }
        Ok(uploads)
    }

    /// The session's uploads that its sandbox does not have yet: their IDs and names.
    pub async fn missing_uploads(
        &self,
        session_id: &str,
        sandbox_id: &str,
    ) -> Result<Vec<(String, String)>> {
        sqlx::query_as(
            "select id, name from files where session_id = $1 and direction = 'in'
             and placed_in is distinct from $2 order by created_at",
        )
        .bind(session_id)
        .bind(sandbox_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)
    }

    pub async fn set_upload_placed(&self, id: &str, sandbox_id: &str) -> Result<()> {
        sqlx::query("update files set placed_in = $2 where id = $1")
            .bind(id)
            .bind(sandbox_id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    /// The file's media type and content.
    pub async fn file_content(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        sqlx::query_as("select media_type, content from files where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)
    }

    /// Whether the session has the file: as an upload or a file its agent shared, as a resource, or in something
    /// that was sent to it. Whoever may read the session may read these files, and no others. What the model
    /// writes does not count: an ID in a tool's input opens nothing.
    pub async fn session_has_file(&self, session_id: &str, file_id: &str) -> Result<bool> {
        sqlx::query_scalar(
            "select exists (select 1 from files where id = $2 and session_id = $1)
                 or exists (select 1 from sessions where id = $1
                            and resources @> jsonb_build_array(jsonb_build_object('file_id', $2::text)))
                 or exists (select 1 from events where session_id = $1 and type like 'user.%'
                            and jsonb_path_exists(body, '$.**.file_id ? (@ == $id)',
                                                  jsonb_build_object('id', $2::text)))",
        )
        .bind(session_id)
        .bind(file_id)
        .fetch_one(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Deletes the file; a file that is gone already counts as deleted.
    pub async fn delete_file(&self, id: &str) -> Result<()> {
        sqlx::query("delete from files where id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }
}

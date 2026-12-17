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

impl Db {
    pub async fn put_file(&self, name: &str, media_type: &str, content: &[u8]) -> Result<String> {
        let id = new_id(Kind::File);
        sqlx::query("insert into files (id, name, media_type, content) values ($1, $2, $3, $4)")
            .bind(&id)
            .bind(name)
            .bind(media_type)
            .bind(content)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(id)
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

    /// The file's media type and content.
    pub async fn file_content(&self, id: &str) -> Result<Option<(String, Vec<u8>)>> {
        sqlx::query_as("select media_type, content from files where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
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

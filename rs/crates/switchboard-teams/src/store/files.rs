//! Files stored for a conversation; they are deleted with it.

use time::OffsetDateTime;

use super::{Store, text_enum};

text_enum! {
    FileKind {
        History = "history",
        Image = "image",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    pub file_id: String,
    pub channel_id: String,
    pub root_id: String,
    pub kind: FileKind,
    pub media_type: String,
    pub name: String,
    pub size_bytes: usize,
}

impl Store {
    pub async fn record_file(&self, file: &StoredFile, now: OffsetDateTime) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_files
                 (file_id, channel_id, root_id, kind, media_type, name, size_bytes, created_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8)",
        )
        .bind(&file.file_id)
        .bind(&file.channel_id)
        .bind(&file.root_id)
        .bind(file.kind.as_str())
        .bind(&file.media_type)
        .bind(&file.name)
        .bind(i64::try_from(file.size_bytes).unwrap_or(i64::MAX))
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn file_ids(&self, channel_id: &str, root_id: &str) -> sqlx::Result<Vec<String>> {
        sqlx::query_scalar("select file_id from teams_files where channel_id = $1 and root_id = $2")
            .bind(channel_id)
            .bind(root_id)
            .fetch_all(&self.pool)
            .await
    }

    pub async fn delete_file_record(&self, file_id: &str) -> sqlx::Result<()> {
        sqlx::query("delete from teams_files where file_id = $1")
            .bind(file_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

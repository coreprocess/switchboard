//! Files agents posted, found by the token in their link.

use sha2::{Digest, Sha256};
use switchboard_core::{id::random_token, service::PostedFile};

use super::Store;

const TOKEN_CHARS: usize = 40;

fn hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

impl Store {
    /// Keeps a file; returns the token that opens it.
    pub async fn keep_file(
        &self,
        channel_id: &str,
        name: &str,
        content: &[u8],
    ) -> sqlx::Result<String> {
        let token = random_token(TOKEN_CHARS);
        sqlx::query(
            "insert into teams_files (token_hash, channel_id, name, content) values ($1, $2, $3, $4)",
        )
        .bind(hash(&token))
        .bind(channel_id)
        .bind(name)
        .bind(content)
        .execute(&self.pool)
        .await?;
        Ok(token)
    }

    pub async fn posted_file(&self, token: &str) -> sqlx::Result<Option<PostedFile>> {
        let row: Option<(String, Vec<u8>)> =
            sqlx::query_as("select name, content from teams_files where token_hash = $1")
                .bind(hash(token))
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(name, content)| PostedFile { name, content }))
    }

    pub async fn prune_files(&self, days: i32) -> sqlx::Result<()> {
        sqlx::query("delete from teams_files where created_at < now() - make_interval(days => $1)")
            .bind(days)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

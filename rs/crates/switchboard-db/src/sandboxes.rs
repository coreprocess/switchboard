//! What a session knows about its sandbox.

use std::collections::BTreeMap;

use sqlx::types::Json;
use switchboard_core::{Error, Result};

use crate::Db;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxState {
    pub id: String,
    /// Packages, skills and files are in place.
    pub ready: bool,
}

/// A request of a sandbox's egress hook, resolved to the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSession {
    pub session_id: String,
    /// Placeholder → credential ID.
    pub placeholders: BTreeMap<String, String>,
}

impl Db {
    pub async fn sandbox(&self, session_id: &str) -> Result<Option<SandboxState>> {
        let row: Option<(Option<String>, bool)> =
            sqlx::query_as("select sandbox_id, sandbox_ready from sessions where id = $1")
                .bind(session_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(row.and_then(|(id, ready)| id.map(|id| SandboxState { id, ready })))
    }

    /// Stores what the hook of a sandbox needs, before the sandbox exists: its first request may be fast.
    pub async fn prepare_hook(
        &self,
        session_id: &str,
        owner: &str,
        token_hash: &str,
        placeholders: &BTreeMap<String, String>,
    ) -> Result<()> {
        self.update_sandbox(
            sqlx::query("update sessions set hook_token_hash = $3, placeholders = $4 where id = $1 and lease_owner = $2")
                .bind(session_id)
                .bind(owner)
                .bind(token_hash)
                .bind(Json(placeholders)),
        )
        .await
    }

    /// Records the session's sandbox; `None` when it is gone.
    pub async fn set_sandbox(
        &self,
        session_id: &str,
        owner: &str,
        sandbox_id: Option<&str>,
    ) -> Result<()> {
        self.update_sandbox(
            sqlx::query(
                "update sessions set sandbox_id = $3, sandbox_ready = false where id = $1 and lease_owner = $2",
            )
            .bind(session_id)
            .bind(owner)
            .bind(sandbox_id),
        )
        .await
    }

    pub async fn set_sandbox_ready(&self, session_id: &str, owner: &str) -> Result<()> {
        self.update_sandbox(
            sqlx::query(
                "update sessions set sandbox_ready = true where id = $1 and lease_owner = $2",
            )
            .bind(session_id)
            .bind(owner),
        )
        .await
    }

    async fn update_sandbox(
        &self,
        query: sqlx::query::Query<'_, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> Result<()> {
        let done = query.execute(&self.pool).await.map_err(Error::internal)?;
        if done.rows_affected() == 0 {
            return Err(Error::conflict("another pod runs the session now"));
        }
        Ok(())
    }

    pub async fn session_by_hook_token(&self, token_hash: &str) -> Result<Option<HookSession>> {
        let row: Option<(String, Json<BTreeMap<String, String>>)> =
            sqlx::query_as("select id, placeholders from sessions where hook_token_hash = $1")
                .bind(token_hash)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(row.map(|(session_id, placeholders)| HookSession {
            session_id,
            placeholders: placeholders.0,
        }))
    }

    /// The sandboxes sessions still use.
    pub async fn used_sandboxes(&self) -> Result<Vec<String>> {
        let rows: Vec<(String,)> =
            sqlx::query_as("select sandbox_id from sessions where sandbox_id is not null")
                .fetch_all(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(rows.into_iter().map(|(id,)| id).collect())
    }
}

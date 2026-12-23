//! What is known about the agents' sandboxes. Only the pod that holds the lease of the crew writes here.

use std::collections::BTreeMap;

use sqlx::types::Json;
use switchboard_core::{Error, Result};

use crate::Db;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxState {
    /// The provider's ID; absent until the provider has created it.
    pub provider_id: Option<String>,
    /// Packages are in place.
    pub ready: bool,
    /// What it was made from.
    pub fingerprint: String,
    /// What it was last allowed to reach, in the engine's words.
    pub access: String,
}

/// A request of a sandbox's egress hook, resolved to the sandbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookSandbox {
    pub agent_id: String,
    /// Placeholder → credential ID.
    pub placeholders: BTreeMap<String, String>,
}

/// What is stored of a sandbox before it exists: its first request may be fast.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSandbox<'a> {
    pub fingerprint: &'a str,
    pub access: &'a str,
    pub hook_token_hash: Option<&'a str>,
    pub placeholders: &'a BTreeMap<String, String>,
}

/// Holds while the pod still runs the crew of the agent `$1`; `$2` is the pod.
const RUNS_CREW: &str = "exists (select 1 from agents a join crews c on c.id = a.crew_id
    where a.id = $1 and c.lease_owner = $2)";

impl Db {
    pub async fn sandbox(&self, agent_id: &str) -> Result<Option<SandboxState>> {
        let row: Option<(Option<String>, bool, String, String)> = sqlx::query_as(
            "select provider_id, ready, fingerprint, access from sandboxes where agent_id = $1",
        )
        .bind(agent_id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(
            row.map(|(provider_id, ready, fingerprint, access)| SandboxState {
                provider_id,
                ready,
                fingerprint,
                access,
            }),
        )
    }

    /// Records that a sandbox is about to be created; it replaces what was known about an earlier one.
    pub async fn prepare_sandbox(
        &self,
        agent_id: &str,
        owner: &str,
        new: &NewSandbox<'_>,
    ) -> Result<()> {
        let query = format!(
            "insert into sandboxes (agent_id, fingerprint, hook_token_hash, placeholders, access)
             select $1, $3, $4, $5, $6 where {RUNS_CREW}
             on conflict (agent_id) do update set provider_id = null, ready = false,
                 fingerprint = excluded.fingerprint, hook_token_hash = excluded.hook_token_hash,
                 placeholders = excluded.placeholders, access = excluded.access, created_at = now()"
        );
        checked(
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(agent_id)
                .bind(owner)
                .bind(new.fingerprint)
                .bind(new.hook_token_hash)
                .bind(Json(new.placeholders))
                .bind(new.access)
                .execute(&self.pool)
                .await,
        )
    }

    pub async fn set_sandbox_created(
        &self,
        agent_id: &str,
        owner: &str,
        provider_id: &str,
    ) -> Result<()> {
        let query =
            format!("update sandboxes set provider_id = $3 where agent_id = $1 and {RUNS_CREW}");
        checked(
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(agent_id)
                .bind(owner)
                .bind(provider_id)
                .execute(&self.pool)
                .await,
        )
    }

    pub async fn set_sandbox_ready(&self, agent_id: &str, owner: &str) -> Result<()> {
        let query =
            format!("update sandboxes set ready = true where agent_id = $1 and {RUNS_CREW}");
        checked(
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(agent_id)
                .bind(owner)
                .execute(&self.pool)
                .await,
        )
    }

    /// The hook's new token and the placeholders, before the sandbox gets a new network: the credentials of its
    /// environment changed since it was created.
    pub async fn set_sandbox_hook(
        &self,
        agent_id: &str,
        owner: &str,
        hook_token_hash: Option<&str>,
        placeholders: &BTreeMap<String, String>,
    ) -> Result<()> {
        let query = format!(
            "update sandboxes set hook_token_hash = $3, placeholders = $4 where agent_id = $1 and {RUNS_CREW}"
        );
        checked(
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(agent_id)
                .bind(owner)
                .bind(hook_token_hash)
                .bind(Json(placeholders))
                .execute(&self.pool)
                .await,
        )
    }

    /// The sandbox has its new network.
    pub async fn set_sandbox_access(
        &self,
        agent_id: &str,
        owner: &str,
        access: &str,
    ) -> Result<()> {
        let query = format!("update sandboxes set access = $3 where agent_id = $1 and {RUNS_CREW}");
        checked(
            sqlx::query(sqlx::AssertSqlSafe(query))
                .bind(agent_id)
                .bind(owner)
                .bind(access)
                .execute(&self.pool)
                .await,
        )
    }

    pub async fn placeholders(&self, agent_id: &str) -> Result<BTreeMap<String, String>> {
        let row: Option<Json<BTreeMap<String, String>>> =
            sqlx::query_scalar("select placeholders from sandboxes where agent_id = $1")
                .bind(agent_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::internal)?;
        Ok(row.map(|placeholders| placeholders.0).unwrap_or_default())
    }

    /// Forgets the sandbox: it is gone, or about to be deleted.
    pub async fn remove_sandbox(&self, agent_id: &str, owner: &str) -> Result<()> {
        let query = format!("delete from sandboxes where agent_id = $1 and {RUNS_CREW}");
        sqlx::query(sqlx::AssertSqlSafe(query))
            .bind(agent_id)
            .bind(owner)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }

    pub async fn sandbox_by_hook_token(&self, token_hash: &str) -> Result<Option<HookSandbox>> {
        let row: Option<(String, Json<BTreeMap<String, String>>)> = sqlx::query_as(
            "select agent_id, placeholders from sandboxes where hook_token_hash = $1",
        )
        .bind(token_hash)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(row.map(|(agent_id, placeholders)| HookSandbox {
            agent_id,
            placeholders: placeholders.0,
        }))
    }

    /// The provider's IDs of the sandboxes in use.
    pub async fn used_sandboxes(&self) -> Result<Vec<String>> {
        sqlx::query_scalar("select provider_id from sandboxes where provider_id is not null")
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)
    }
}

fn checked(done: std::result::Result<sqlx::postgres::PgQueryResult, sqlx::Error>) -> Result<()> {
    if done.map_err(Error::internal)?.rows_affected() == 0 {
        return Err(Error::conflict("another pod runs the crew now"));
    }
    Ok(())
}

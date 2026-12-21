//! Vaults.

use std::collections::BTreeMap;

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    id::{Kind, new_id},
    vault::Vault,
};
use time::OffsetDateTime;

use crate::{Db, db_error};

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    display_name: String,
    metadata: Json<BTreeMap<String, String>>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    archived_at: Option<OffsetDateTime>,
}

impl From<Row> for Vault {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            display_name: row.display_name,
            metadata: row.metadata.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
            archived_at: row.archived_at.map(Into::into),
        }
    }
}

impl Db {
    pub async fn vaults(&self, with_archived: bool) -> Result<Vec<Vault>> {
        let rows: Vec<Row> = sqlx::query_as(
            "select * from vaults where $1 or archived_at is null order by lower(display_name)",
        )
        .bind(with_archived)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Vault::from).collect())
    }

    pub async fn vault(&self, id: &str) -> Result<Option<Vault>> {
        let row: Option<Row> = sqlx::query_as("select * from vaults where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Vault::from))
    }

    pub async fn create_vault(
        &self,
        space_id: &str,
        display_name: &str,
        metadata: &BTreeMap<String, String>,
    ) -> Result<Vault> {
        if display_name.trim().is_empty() {
            return Err(Error::invalid("display_name: it is empty"));
        }
        self.space_for(space_id).await?;
        let id = new_id(Kind::Vault);
        let row: Row = sqlx::query_as(
            "insert into vaults (id, space_id, display_name, metadata) values ($1, $2, $3, $4) returning *",
        )
        .bind(id)
        .bind(space_id)
        .bind(display_name.trim())
        .bind(Json(metadata))
        .fetch_one(&self.pool)
        .await
        .map_err(db_error("a vault"))?;
        Ok(row.into())
    }

    pub async fn rename_vault(&self, id: &str, display_name: &str) -> Result<Vault> {
        if display_name.trim().is_empty() {
            return Err(Error::invalid("display_name: it is empty"));
        }
        let row: Option<Row> = sqlx::query_as(
            "update vaults set display_name = $2, updated_at = now() where id = $1 and archived_at is null returning *",
        )
        .bind(id)
        .bind(display_name.trim())
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error("a vault"))?;
        row.map(Vault::from)
            .ok_or_else(|| Error::not_found("the vault"))
    }

    /// Archives the vault and removes its secrets for good.
    pub async fn archive_vault(&self, id: &str) -> Result<()> {
        let used: Option<(String,)> = sqlx::query_as(
            "select name from deployments where spec -> 'vault_ids' ? $1 and archived_at is null limit 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        if let Some((name,)) = used {
            return Err(Error::conflict(format!(
                "the deployment '{name}' still uses the vault"
            )));
        }
        self.archive("vaults", id, "the vault").await?;
        sqlx::query("delete from credentials where vault_id = $1")
            .bind(id)
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }
}

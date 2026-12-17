//! Environments.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    environment::{Environment, EnvironmentSpec},
    id::{Kind, new_id},
};
use time::OffsetDateTime;

use crate::{Db, db_error};

#[derive(FromRow)]
struct Row {
    id: String,
    spec: Json<EnvironmentSpec>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    archived_at: Option<OffsetDateTime>,
}

impl From<Row> for Environment {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            spec: row.spec.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
            archived_at: row.archived_at.map(Into::into),
        }
    }
}

impl Db {
    pub async fn environments(&self, with_archived: bool) -> Result<Vec<Environment>> {
        let rows: Vec<Row> = sqlx::query_as(
            "select * from environments where $1 or archived_at is null order by lower(name)",
        )
        .bind(with_archived)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Environment::from).collect())
    }

    pub async fn environment(&self, id: &str) -> Result<Option<Environment>> {
        let row: Option<Row> = sqlx::query_as("select * from environments where id = $1")
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Environment::from))
    }

    pub async fn create_environment(
        &self,
        id: Option<&str>,
        spec: &EnvironmentSpec,
    ) -> Result<Environment> {
        spec.validate()?;
        let id = id.map_or_else(|| new_id(Kind::Environment), str::to_owned);
        let row: Row = sqlx::query_as(
            "insert into environments (id, name, spec) values ($1, $2, $3) returning *",
        )
        .bind(id)
        .bind(&spec.name)
        .bind(Json(spec))
        .fetch_one(&self.pool)
        .await
        .map_err(db_error("an environment"))?;
        Ok(row.into())
    }

    pub async fn update_environment(
        &self,
        id: &str,
        spec: &EnvironmentSpec,
    ) -> Result<Environment> {
        spec.validate()?;
        let row: Option<Row> = sqlx::query_as(
            "update environments set name = $2, spec = $3, updated_at = now()
             where id = $1 and archived_at is null returning *",
        )
        .bind(id)
        .bind(&spec.name)
        .bind(Json(spec))
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error("an environment"))?;
        row.map(Environment::from)
            .ok_or_else(|| Error::not_found("the environment"))
    }

    pub async fn archive_environment(&self, id: &str) -> Result<()> {
        let used: Option<(String,)> = sqlx::query_as(
            "select name from deployments where environment_id = $1 and archived_at is null limit 1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)?;
        if let Some((name,)) = used {
            return Err(Error::conflict(format!(
                "the deployment '{name}' still uses the environment"
            )));
        }
        self.archive("environments", id, "the environment").await
    }
}

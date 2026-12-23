//! Environments.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    environment::{Environment, EnvironmentSpec},
    id::{Kind, new_id},
};
use time::OffsetDateTime;

use crate::{
    Db, commit, db_error,
    setups::{Used, affected, change_definitions},
};

#[derive(FromRow)]
struct Row {
    id: String,
    space_id: String,
    spec: Json<EnvironmentSpec>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
}

impl From<Row> for Environment {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            space_id: row.space_id,
            spec: row.spec.0,
            created_at: row.created_at.into(),
            updated_at: row.updated_at.into(),
        }
    }
}

fn no_environment() -> Error {
    Error::not_found("the environment")
}

impl Db {
    pub async fn environments(&self) -> Result<Vec<Environment>> {
        let rows: Vec<Row> = sqlx::query_as("select * from environments order by lower(name)")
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
        space_id: &str,
        spec: &EnvironmentSpec,
    ) -> Result<Environment> {
        self.check_environment(space_id, spec).await?;
        let id = new_id(Kind::Environment);
        let row: Row = sqlx::query_as(
            "insert into environments (id, space_id, name, spec) values ($1, $2, $3, $4) returning *",
        )
        .bind(id)
        .bind(space_id)
        .bind(&spec.name)
        .bind(Json(spec))
        .fetch_one(&self.pool)
        .await
        .map_err(db_error("an environment"))?;
        Ok(row.into())
    }

    /// Replaces the environment, if it was last changed at the moment `expected`. Agents that work with it follow.
    pub async fn update_environment(
        &self,
        id: &str,
        expected: Timestamp,
        spec: &EnvironmentSpec,
    ) -> Result<Environment> {
        let current = self.environment(id).await?.ok_or_else(no_environment)?;
        self.check_environment(&current.space_id, spec).await?;
        let row: Option<Row> = sqlx::query_as(
            "update environments set name = $2, spec = $3, updated_at = now()
             where id = $1 and updated_at = $4 returning *",
        )
        .bind(id)
        .bind(&spec.name)
        .bind(Json(spec))
        .bind(OffsetDateTime::from(expected))
        .fetch_optional(&self.pool)
        .await
        .map_err(db_error("an environment"))?;
        row.map(Environment::from)
            .ok_or_else(|| Error::conflict("the environment was changed meanwhile; load it again"))
    }

    async fn check_environment(&self, space_id: &str, spec: &EnvironmentSpec) -> Result<()> {
        spec.validate()?;
        let space = self.space_for(space_id).await?;
        spec.mcp_servers
            .iter()
            .try_for_each(|server| space.spec.check_server(&server.url))
    }

    /// Deletes an environment nobody works with, and its credentials with it.
    pub async fn delete_environment(&self, id: &str) -> Result<()> {
        let mut tx = self.begin().await?;
        let space_id: Option<String> =
            sqlx::query_scalar("select space_id from environments where id = $1")
                .bind(id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Error::internal)?;
        let space_id = space_id.ok_or_else(no_environment)?;
        change_definitions(&mut tx, &space_id).await?;
        let users = affected(&mut tx, &space_id, Used::Environment(id)).await?;
        if !users.is_nobody() {
            return Err(Error::conflict(format!(
                "{} professions and {} agents still work with the environment",
                users.professions.len(),
                users.agents
            )));
        }
        sqlx::query("delete from environments where id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .map_err(Error::internal)?;
        commit(tx).await
    }
}

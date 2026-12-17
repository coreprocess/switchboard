//! Deployments.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result, Timestamp,
    deployment::{Deployment, DeploymentSpec},
    id::{Kind, new_id},
    session::Resource,
};
use time::OffsetDateTime;

use crate::{Db, db_error};

#[derive(FromRow)]
struct Row {
    id: String,
    spec: Json<DeploymentSpec>,
    created_at: OffsetDateTime,
    updated_at: OffsetDateTime,
    archived_at: Option<OffsetDateTime>,
}

impl From<Row> for Deployment {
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

const COLUMNS: &str = "id, spec, created_at, updated_at, archived_at";

impl Db {
    pub async fn deployments(&self, with_archived: bool) -> Result<Vec<Deployment>> {
        let query = format!(
            "select {COLUMNS} from deployments where $1 or archived_at is null order by lower(name)"
        );
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(with_archived)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Deployment::from).collect())
    }

    pub async fn deployment(&self, id: &str) -> Result<Option<Deployment>> {
        let query = format!("select {COLUMNS} from deployments where id = $1");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Deployment::from))
    }

    pub async fn create_deployment(&self, spec: &DeploymentSpec) -> Result<Deployment> {
        self.check_deployment(spec).await?;
        let id = new_id(Kind::Deployment);
        let query = format!(
            "insert into deployments (id, name, agent_id, environment_id, spec) values ($1, $2, $3, $4, $5)
             returning {COLUMNS}"
        );
        let row: Row = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .bind(&spec.name)
            .bind(&spec.agent.id)
            .bind(&spec.environment_id)
            .bind(Json(spec))
            .fetch_one(&self.pool)
            .await
            .map_err(db_error("a deployment"))?;
        Ok(row.into())
    }

    /// Replaces the deployment; when `expected` is given, only if it was last changed at that moment.
    pub async fn update_deployment(
        &self,
        id: &str,
        expected: Option<Timestamp>,
        spec: &DeploymentSpec,
    ) -> Result<Deployment> {
        self.check_deployment(spec).await?;
        let query = format!(
            "update deployments set name = $2, agent_id = $3, environment_id = $4, spec = $5, updated_at = now()
             where id = $1 and archived_at is null and ($6::timestamptz is null or updated_at = $6)
             returning {COLUMNS}"
        );
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .bind(&spec.name)
            .bind(&spec.agent.id)
            .bind(&spec.environment_id)
            .bind(Json(spec))
            .bind(expected.map(OffsetDateTime::from))
            .fetch_optional(&self.pool)
            .await
            .map_err(db_error("a deployment"))?;
        match row {
            Some(row) => Ok(row.into()),
            None => Err(self
                .refused_update("deployments", id, "the deployment")
                .await),
        }
    }

    pub async fn archive_deployment(&self, id: &str) -> Result<()> {
        self.archive("deployments", id, "the deployment").await
    }

    /// Everything the deployment names must exist, so that a mistake shows when it is saved, not when a session
    /// starts at night.
    async fn check_deployment(&self, spec: &DeploymentSpec) -> Result<()> {
        spec.validate()?;
        let agent = self.agent(&spec.agent.id, spec.agent.version).await?;
        if agent.is_none_or(|agent| agent.archived_at.is_some()) {
            return Err(Error::invalid("agent: there is no such agent (or version)"));
        }
        let environment = self.environment(&spec.environment_id).await?;
        if environment.is_none_or(|environment| environment.archived_at.is_some()) {
            return Err(Error::invalid(
                "environment_id: there is no such environment",
            ));
        }
        for id in &spec.vault_ids {
            if self
                .vault(id)
                .await?
                .is_none_or(|vault| vault.archived_at.is_some())
            {
                return Err(Error::invalid(format!("vault_ids: there is no vault {id}")));
            }
        }
        self.check_resources(&spec.resources).await
    }

    pub async fn check_resources(&self, resources: &[Resource]) -> Result<()> {
        for resource in resources {
            match resource {
                Resource::MemoryStore {
                    memory_store_id: id,
                    ..
                } => {
                    if self
                        .memory_store(id)
                        .await?
                        .is_none_or(|store| store.archived_at.is_some())
                    {
                        return Err(Error::invalid(format!(
                            "resources: there is no memory store {id}"
                        )));
                    }
                }
                Resource::File { file_id, .. } => {
                    if self.file_info(file_id).await?.is_none() {
                        return Err(Error::invalid(format!(
                            "resources: there is no file {file_id}"
                        )));
                    }
                }
            }
        }
        Ok(())
    }
}

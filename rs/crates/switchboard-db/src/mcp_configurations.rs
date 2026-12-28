//! The configurations of MCP servers, per workspace. Switchboard keeps a configuration as text and never reads it.

use sqlx::{FromRow, types::Json};
use switchboard_core::{
    Error, Result,
    credential::{is_same_server, server_key},
    mcp_configuration::{Checked, McpConfiguration},
    space::Person,
};
use time::OffsetDateTime;

use crate::{Db, commit};

const STATE: &str = "server, summary, revision, saved_by, saved_at";

#[derive(FromRow)]
struct Row {
    server: String,
    summary: String,
    revision: i64,
    saved_by: Json<Person>,
    saved_at: OffsetDateTime,
}

impl From<Row> for McpConfiguration {
    fn from(row: Row) -> Self {
        Self {
            server: row.server,
            summary: row.summary,
            revision: row.revision,
            saved_by: row.saved_by.0,
            saved_at: row.saved_at.into(),
        }
    }
}

/// A configuration as requests carry it.
#[derive(Debug, Clone, PartialEq, Eq, FromRow)]
pub struct StoredValue {
    /// The JSON value, as text.
    pub value: String,
    pub revision: i64,
}

impl Db {
    /// What is stored for the servers of a workspace, sorted by address.
    pub async fn mcp_configurations(&self, space_id: &str) -> Result<Vec<McpConfiguration>> {
        let query =
            format!("select {STATE} from mcp_configurations where space_id = $1 order by server");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(space_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(McpConfiguration::from).collect())
    }

    /// The configuration a workspace keeps for a server.
    pub async fn mcp_configuration_value(
        &self,
        space_id: &str,
        server: &str,
    ) -> Result<Option<StoredValue>> {
        sqlx::query_as(
            "select value, revision from mcp_configurations where space_id = $1 and server = $2",
        )
        .bind(space_id)
        .bind(server_key(server))
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// The configuration that applies to a server when an agent of the environment calls it: the one of the
    /// environment's workspace.
    pub async fn mcp_configuration_for(
        &self,
        environment_id: &str,
        server: &str,
    ) -> Result<Option<StoredValue>> {
        sqlx::query_as(
            "select c.value, c.revision from environments e
             join mcp_configurations c on c.space_id = e.space_id
             where e.id = $1 and c.server = $2",
        )
        .bind(environment_id)
        .bind(server_key(server))
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Only the revision of that configuration: it tells whether a pod still works with the current one.
    pub async fn mcp_configuration_revision(
        &self,
        environment_id: &str,
        server: &str,
    ) -> Result<Option<i64>> {
        sqlx::query_scalar(
            "select c.revision from environments e
             join mcp_configurations c on c.space_id = e.space_id
             where e.id = $1 and c.server = $2",
        )
        .bind(environment_id)
        .bind(server_key(server))
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::internal)
    }

    /// Keeps what a server checked, if the workspace still allows the server and `based_on` is still the revision of
    /// what is stored: none when the person saw no configuration.
    pub async fn store_mcp_configuration(
        &self,
        space_id: &str,
        server: &str,
        based_on: Option<i64>,
        checked: &Checked,
        by: &Person,
    ) -> Result<McpConfiguration> {
        let mut tx = self.begin().await?;
        // the workspace's row is held as for its other definitions: its list of servers stays until this is stored
        let allowed: Option<Vec<String>> =
            sqlx::query_scalar("select mcp_servers from spaces where id = $1 for share")
                .bind(space_id)
                .fetch_optional(&mut *tx)
                .await
                .map_err(Error::internal)?;
        let allowed = allowed.ok_or_else(|| Error::not_found("the workspace"))?;
        if !allowed.iter().any(|known| is_same_server(known, server)) {
            return Err(Error::invalid(
                "the workspace does not allow this MCP server any more; nothing was saved",
            ));
        }
        let query = match based_on {
            None => format!(
                "insert into mcp_configurations (space_id, server, value, summary, saved_by)
                 values ($1, $2, $3, $4, $5) on conflict do nothing returning {STATE}"
            ),
            Some(_) => format!(
                "update mcp_configurations set value = $3, summary = $4, saved_by = $5, saved_at = now(),
                     revision = nextval('mcp_configuration_revisions')
                 where space_id = $1 and server = $2 and revision = $6 returning {STATE}"
            ),
        };
        let mut query = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(space_id)
            .bind(server_key(server))
            .bind(&checked.value)
            .bind(&checked.summary)
            .bind(Json(by));
        if let Some(revision) = based_on {
            query = query.bind(revision);
        }
        let row: Option<Row> = query
            .fetch_optional(&mut *tx)
            .await
            .map_err(Error::internal)?;
        let row = row.ok_or_else(|| {
            Error::conflict(
                "somebody else changed the configuration of this server meanwhile; nothing was saved. Open it again",
            )
        })?;
        commit(tx).await?;
        Ok(row.into())
    }

    /// Removes the configuration of a server; one that has none counts as removed.
    pub async fn remove_mcp_configuration(&self, space_id: &str, server: &str) -> Result<()> {
        sqlx::query("delete from mcp_configurations where space_id = $1 and server = $2")
            .bind(space_id)
            .bind(server_key(server))
            .execute(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(())
    }
}

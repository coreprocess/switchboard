//! Channels of integrations, as everyone sees them. The integrations write them.

use sqlx::FromRow;
use switchboard_core::{Error, Result, channel::Channel};
use time::OffsetDateTime;

use crate::Db;

#[derive(FromRow)]
struct Row {
    id: String,
    name: String,
    group_name: String,
    url: Option<String>,
    problem: Option<String>,
    agent_id: Option<String>,
    created_at: OffsetDateTime,
}

impl From<Row> for Channel {
    fn from(row: Row) -> Self {
        Self {
            id: row.id,
            name: row.name,
            group_name: row.group_name,
            url: row.url,
            problem: row.problem,
            agent_id: row.agent_id,
            created_at: row.created_at.into(),
        }
    }
}

const SELECT: &str =
    "select id, name, group_name, url, problem, agent_id, created_at from channels";

impl Db {
    /// All channels, sorted by group and name.
    pub async fn channels(&self) -> Result<Vec<Channel>> {
        let query = format!("{SELECT} order by lower(group_name), lower(name), id");
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Channel::from).collect())
    }

    pub async fn channel(&self, id: &str) -> Result<Option<Channel>> {
        let query = format!("{SELECT} where id = $1");
        let row: Option<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(row.map(Channel::from))
    }

    /// The channels that agents of the crew are assigned to.
    pub async fn channels_of_crew(&self, crew_id: &str) -> Result<Vec<Channel>> {
        let query = format!(
            "{SELECT} where agent_id in (select id from agents where crew_id = $1)
             order by lower(group_name), lower(name), id"
        );
        let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(crew_id)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::internal)?;
        Ok(rows.into_iter().map(Channel::from).collect())
    }
}

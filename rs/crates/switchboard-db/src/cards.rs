//! Cards in the agents' own conversations. Placing and changing them is a step of the agent (`run`), a click a
//! message to it (`messages`).

use sqlx::{FromRow, types::Json};
use switchboard_core::{Error, Result, card::Card, space::Person};
use time::OffsetDateTime;

use crate::Db;

#[derive(FromRow)]
struct Row {
    id: String,
    agent_id: String,
    content: String,
    version: i32,
    answered_by: Option<Json<Person>>,
    created_at: OffsetDateTime,
}

impl TryFrom<Row> for Card {
    type Error = Error;

    fn try_from(row: Row) -> Result<Self> {
        Ok(Self {
            id: row.id,
            agent_id: row.agent_id,
            content: serde_json::from_str(&row.content).map_err(Error::internal)?,
            version: row.version,
            answered_by: row.answered_by.map(|person| person.0),
            created_at: row.created_at.into(),
        })
    }
}

impl Db {
    /// The cards of an agent as they are now, oldest first.
    pub async fn cards(&self, agent_id: &str) -> Result<Vec<Card>> {
        let rows: Vec<Row> = sqlx::query_as(
            "select id, agent_id, content::text as content, version, answered_by, created_at from cards
             where agent_id = $1 order by created_at, id",
        )
        .bind(agent_id)
        .fetch_all(&self.pool)
        .await
        .map_err(Error::internal)?;
        rows.into_iter().map(Card::try_from).collect()
    }
}

//! Cards of agents. A change names the revision it is based on, so the first click wins and no change undoes what its
//! author did not know of.

use sqlx::types::Json;
use switchboard_core::space::Person;

use super::{Store, text_enum, threads::ThreadKey};
use crate::platform::CardJson;

text_enum! {
    CardState {
        Open = "open",
        /// Someone clicked; the card takes no other click until its agent changes it.
        Locked = "locked",
    }
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Card {
    pub card_id: String,
    pub channel_id: String,
    pub root_id: String,
    pub agent_id: Option<String>,
    /// The message that shows the card; absent until it is posted.
    pub message_id: Option<String>,
    /// The card as the agent set it.
    pub content: Json<CardJson>,
    /// Names the content; its buttons carry it.
    pub version: String,
    /// Grows with every change.
    pub revision: i32,
    #[sqlx(try_from = "String")]
    pub state: CardState,
    pub locked_by: Option<Json<Person>>,
    pub locked_choice: Option<String>,
    /// The activity that brought the click.
    pub locked_with: Option<String>,
}

impl Card {
    pub fn thread(&self) -> ThreadKey {
        ThreadKey::new(&self.channel_id, &self.root_id)
    }
}

const COLUMNS: &str = "card_id, channel_id, root_id, agent_id, message_id, content, version, revision, state, \
    locked_by, locked_choice, locked_with";

fn content_text(content: &CardJson) -> String {
    serde_json::Value::Object(content.clone()).to_string()
}

impl Store {
    pub async fn insert_card(
        &self,
        card_id: &str,
        thread: &ThreadKey,
        agent_id: &str,
        version: &str,
        content: &CardJson,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "insert into teams_cards (card_id, channel_id, root_id, agent_id, content, version)
             values ($1, $2, $3, $4, $5::json, $6)",
        )
        .bind(card_id)
        .bind(&thread.channel_id)
        .bind(&thread.root_id)
        .bind(agent_id)
        .bind(content_text(content))
        .bind(version)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub async fn card(&self, card_id: &str) -> sqlx::Result<Option<Card>> {
        let query = format!("select {COLUMNS} from teams_cards where card_id = $1");
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(card_id)
            .fetch_optional(&self.pool)
            .await
    }

    /// The card is posted; returns it as it is now, since someone may have clicked already.
    pub async fn set_card_message(
        &self,
        card_id: &str,
        message_id: &str,
    ) -> sqlx::Result<Option<Card>> {
        let query = format!(
            "update teams_cards set message_id = $2 where card_id = $1 returning {COLUMNS}"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(card_id)
            .bind(message_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn delete_card(&self, card_id: &str) -> sqlx::Result<()> {
        sqlx::query("delete from teams_cards where card_id = $1")
            .bind(card_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Replaces the card, which opens it again; from now on it is this agent's. `None` when it is not as it was
    /// `before` any more.
    pub async fn replace_card(
        &self,
        before: &Card,
        agent_id: &str,
        version: &str,
        content: &CardJson,
    ) -> sqlx::Result<Option<Card>> {
        let query = format!(
            "update teams_cards set
                 content = $4::json, version = $5, agent_id = $3, state = 'open', locked_by = null,
                 locked_choice = null, locked_with = null, revision = revision + 1
             where card_id = $1 and revision = $2 returning {COLUMNS}"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&before.card_id)
            .bind(before.revision)
            .bind(agent_id)
            .bind(content_text(content))
            .bind(version)
            .fetch_optional(&self.pool)
            .await
    }

    /// A click, which this activity brought, locks an open card as the clicker saw it; `None` when another click or a
    /// change came first.
    pub async fn lock_card(
        &self,
        card: &Card,
        by: &Person,
        choice: Option<&str>,
        activity: &str,
    ) -> sqlx::Result<Option<Card>> {
        let query = format!(
            "update teams_cards set state = 'locked', locked_by = $3, locked_choice = $4, locked_with = $5,
                 revision = revision + 1
             where card_id = $1 and revision = $2 and state = 'open' returning {COLUMNS}"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&card.card_id)
            .bind(card.revision)
            .bind(Json(by))
            .bind(choice)
            .bind(activity)
            .fetch_optional(&self.pool)
            .await
    }

    /// The click this activity brought reaches nobody, so the card takes one again. `None` when it is not locked by that
    /// click.
    pub async fn reopen_card(&self, card_id: &str, activity: &str) -> sqlx::Result<Option<Card>> {
        let query = format!(
            "update teams_cards set state = 'open', locked_by = null, locked_choice = null, locked_with = null,
                 revision = revision + 1
             where card_id = $1 and locked_with = $2 returning {COLUMNS}"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(card_id)
            .bind(activity)
            .fetch_optional(&self.pool)
            .await
    }

    /// Makes the card what it was before the change that led to `revision`; `None` when it was changed again since.
    pub async fn restore_card(&self, before: &Card, revision: i32) -> sqlx::Result<Option<Card>> {
        let query = format!(
            "update teams_cards set
                 content = $3::json, agent_id = $4, state = $5, locked_by = $6, locked_choice = $7,
                 locked_with = $8, version = $9, revision = revision + 1
             where card_id = $1 and revision = $2 returning {COLUMNS}"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(query))
            .bind(&before.card_id)
            .bind(revision)
            .bind(content_text(&before.content))
            .bind(&before.agent_id)
            .bind(before.state.as_str())
            .bind(&before.locked_by)
            .bind(&before.locked_choice)
            .bind(&before.locked_with)
            .bind(&before.version)
            .fetch_optional(&self.pool)
            .await
    }
}

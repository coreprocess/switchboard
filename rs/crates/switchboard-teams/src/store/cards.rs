//! Agent cards and tool confirmations. A change names the revision it is based on, so the first click wins.

use sqlx::types::Json;
use time::OffsetDateTime;

use super::{Store, text_enum};
use crate::platform::{CardJson, ChannelRef};

text_enum! {
    CardKind {
        Agent = "agent",
        /// A tool call that waits for a person.
        Confirmation = "confirmation",
    }
}

text_enum! {
    CardState {
        Open = "open",
        /// Someone clicked; for a confirmation, the decision.
        Locked = "locked",
        Closed = "closed",
    }
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Card {
    pub card_id: String,
    #[sqlx(try_from = "String")]
    pub kind: CardKind,
    pub session_id: String,
    pub team_id: String,
    pub channel_id: String,
    pub root_id: String,
    /// The message that shows the card; absent until it is posted.
    pub message_id: Option<String>,
    pub revision: i32,
    #[sqlx(try_from = "String")]
    pub state: CardState,
    /// Agent cards: the card as the agent set it.
    pub content: Option<Json<CardJson>>,
    pub tool_use_id: Option<String>,
    pub tool_name: Option<String>,
    pub tool_input: Option<String>,
    pub locked_by: Option<String>,
    pub locked_choice: Option<String>,
    pub last_click_verb: Option<String>,
    pub last_click_by: Option<String>,
    pub last_click_aad: Option<String>,
    pub last_click_at: Option<OffsetDateTime>,
    pub last_click_data: Option<String>,
    pub created_at: OffsetDateTime,
}

impl Card {
    pub fn channel(&self) -> ChannelRef {
        ChannelRef {
            team_id: self.team_id.clone(),
            channel_id: self.channel_id.clone(),
        }
    }
}

/// A click that locks a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    /// The name shown on the locked card.
    pub by: String,
    pub aad: String,
    /// The button's title, or the decision.
    pub choice: String,
    pub verb: String,
    pub data: String,
    pub at: OffsetDateTime,
}

impl Store {
    /// Records a new card; `false` when the card is known already.
    pub async fn insert_card(&self, card: &Card) -> sqlx::Result<bool> {
        let inserted = sqlx::query(
            "insert into teams_cards
                 (card_id, kind, session_id, team_id, channel_id, root_id, state, content, tool_use_id, tool_name,
                  tool_input, created_at)
             values ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)
             on conflict do nothing",
        )
        .bind(&card.card_id)
        .bind(card.kind.as_str())
        .bind(&card.session_id)
        .bind(&card.team_id)
        .bind(&card.channel_id)
        .bind(&card.root_id)
        .bind(card.state.as_str())
        .bind(&card.content)
        .bind(&card.tool_use_id)
        .bind(&card.tool_name)
        .bind(&card.tool_input)
        .bind(card.created_at)
        .execute(&self.pool)
        .await?;
        Ok(inserted.rows_affected() == 1)
    }

    pub async fn card(&self, card_id: &str) -> sqlx::Result<Option<Card>> {
        sqlx::query_as("select * from teams_cards where card_id = $1")
            .bind(card_id)
            .fetch_optional(&self.pool)
            .await
    }

    pub async fn thread_cards(&self, channel_id: &str, root_id: &str) -> sqlx::Result<Vec<Card>> {
        sqlx::query_as("select * from teams_cards where channel_id = $1 and root_id = $2")
            .bind(channel_id)
            .bind(root_id)
            .fetch_all(&self.pool)
            .await
    }

    pub async fn set_card_message(&self, card_id: &str, message_id: &str) -> sqlx::Result<()> {
        sqlx::query("update teams_cards set message_id = $2 where card_id = $1")
            .bind(card_id)
            .bind(message_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// The agent replaces its card, which unlocks it; `None` unless the card is the session's and not closed.
    pub async fn replace_card(
        &self,
        card_id: &str,
        session_id: &str,
        content: &CardJson,
    ) -> sqlx::Result<Option<Card>> {
        sqlx::query_as(
            "update teams_cards set
                 content = $3, state = 'open', locked_by = null, locked_choice = null, revision = revision + 1
             where card_id = $1 and session_id = $2 and kind = 'agent' and state <> 'closed'
             returning *",
        )
        .bind(card_id)
        .bind(session_id)
        .bind(Json(content))
        .fetch_optional(&self.pool)
        .await
    }

    /// A click locks an open card as the clicker saw it; `None` when another click or a change came first.
    pub async fn lock_card(&self, card: &Card, lock: &Lock) -> sqlx::Result<Option<Card>> {
        sqlx::query_as(
            "update teams_cards set
                 state = 'locked', locked_by = $3, locked_choice = $4, last_click_verb = $5, last_click_by = $3,
                 last_click_aad = $6, last_click_at = $7, last_click_data = $8, undelivered = kind = 'confirmation',
                 revision = revision + 1
             where card_id = $1 and revision = $2 and state = 'open'
             returning *",
        )
        .bind(&card.card_id)
        .bind(card.revision)
        .bind(&lock.by)
        .bind(&lock.choice)
        .bind(&lock.verb)
        .bind(&lock.aad)
        .bind(lock.at)
        .bind(&lock.data)
        .fetch_optional(&self.pool)
        .await
    }

    /// Takes a lock back, because the click did not reach the session: the card is open again, or closed when nobody
    /// waits for a decision. `before` is the card without the click.
    pub async fn unlock_card(
        &self,
        locked: &Card,
        before: &Card,
        state: CardState,
    ) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_cards set
                 state = $8, locked_by = null, locked_choice = null, last_click_verb = $3, last_click_by = $4,
                 last_click_aad = $5, last_click_at = $6, last_click_data = $7, undelivered = false,
                 revision = revision + 1
             where card_id = $1 and revision = $2 and state = 'locked'",
        )
        .bind(&locked.card_id)
        .bind(locked.revision)
        .bind(&before.last_click_verb)
        .bind(&before.last_click_by)
        .bind(&before.last_click_aad)
        .bind(before.last_click_at)
        .bind(&before.last_click_data)
        .bind(state.as_str())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The decision on a confirmation reached its session.
    pub async fn set_decision_delivered(&self, card_id: &str) -> sqlx::Result<()> {
        sqlx::query(
            "update teams_cards set undelivered = false, revision = revision + 1
             where card_id = $1 and undelivered",
        )
        .bind(card_id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Confirmations decided before a moment whose session has not heard of it.
    pub async fn undelivered_decisions(&self, before: OffsetDateTime) -> sqlx::Result<Vec<Card>> {
        sqlx::query_as(
            "select * from teams_cards as card
             where undelivered and last_click_at <= $1
               and exists (select from teams_sessions as session
                           where session.session_id = card.session_id and session.state = 'active')",
        )
        .bind(before)
        .fetch_all(&self.pool)
        .await
    }

    /// A confirmation decided outside Teams; `None` when it was decided here or never asked.
    pub async fn decide_card(
        &self,
        card_id: &str,
        decision: &str,
        by: &str,
    ) -> sqlx::Result<Option<Card>> {
        sqlx::query_as(
            "update teams_cards set
                 state = 'locked', locked_choice = $2, locked_by = $3, revision = revision + 1
             where card_id = $1 and kind = 'confirmation' and state <> 'locked'
             returning *",
        )
        .bind(card_id)
        .bind(decision)
        .bind(by)
        .fetch_optional(&self.pool)
        .await
    }

    /// Whether a tool call of the session waits for a person.
    pub async fn confirmation_open(&self, session_id: &str) -> sqlx::Result<bool> {
        sqlx::query_scalar(
            "select exists (select from teams_cards
                            where session_id = $1 and kind = 'confirmation' and state = 'open')",
        )
        .bind(session_id)
        .fetch_one(&self.pool)
        .await
    }

    /// Closes the confirmations of a session that nobody has decided.
    pub async fn close_confirmations(&self, session_id: &str) -> sqlx::Result<Vec<Card>> {
        sqlx::query_as(
            "update teams_cards set state = 'closed', revision = revision + 1
             where session_id = $1 and kind = 'confirmation' and state = 'open'
             returning *",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await
    }

    /// Closes the cards of a session that ended; decided confirmations keep their decision.
    pub async fn close_cards(&self, session_id: &str) -> sqlx::Result<Vec<Card>> {
        sqlx::query_as(
            "update teams_cards set state = 'closed', revision = revision + 1
             where session_id = $1 and state <> 'closed' and not (kind = 'confirmation' and state = 'locked')
             returning *",
        )
        .bind(session_id)
        .fetch_all(&self.pool)
        .await
    }
}

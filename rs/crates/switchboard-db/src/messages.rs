//! Messages to agents. A message is an event the agent has not read yet.

use std::collections::BTreeSet;

use sqlx::types::Json;
use switchboard_core::{
    Error, Result,
    event::EventBody,
    message::{CardAction, MessageArtifact, NewMessage, Sender},
    space::Person,
};

use crate::{
    Db,
    agents::{By, Locked, activate, is_above, lock, lock_by, no_agent},
    commit,
    events::EventLog,
    files::refer,
};

/// Puts a message into the agent's log, where it is unread.
async fn append(
    tx: &mut sqlx::PgTransaction<'_>,
    log: &mut EventLog,
    agent: &Locked,
    message: &NewMessage,
) -> Result<String> {
    if message.is_empty() {
        return Err(Error::invalid("the message is empty"));
    }
    let files = refer(tx, &agent.id, &message.file_ids, true).await?;
    let id = log
        .append(
            tx,
            &EventBody::MessageReceived {
                from: message.from.clone(),
                text: message.text.clone(),
                files,
                card: message.card.clone(),
                artifacts: message.artifacts.clone(),
            },
        )
        .await?;
    if let Some(key) = &message.delivery_key {
        sqlx::query("update events set delivery_key = $2 where id = $1")
            .bind(&id)
            .bind(key)
            .execute(&mut **tx)
            .await
            .map_err(Error::internal)?;
    }
    Ok(id)
}

/// The event of the message that was delivered with this key. Nobody else delivers one with it until the transaction
/// ends; taken before the rows of agents.
async fn delivered(tx: &mut sqlx::PgTransaction<'_>, key: &str) -> Result<Option<String>> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1, 0))")
        .bind(key)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
    sqlx::query_scalar("select id from events where delivery_key = $1")
        .bind(key)
        .fetch_optional(&mut **tx)
        .await
        .map_err(Error::internal)
}

/// Hands the agent a message and makes it work. An agent above it that writes to it waits for its answer from then on.
/// Returns the ID of the event.
pub(crate) async fn deliver(
    tx: &mut sqlx::PgTransaction<'_>,
    log: &mut EventLog,
    agent: &Locked,
    message: &NewMessage,
) -> Result<String> {
    let id = append(tx, log, agent, message).await?;
    let asker = match &message.from {
        Sender::Agent { agent_id, .. } if is_above(tx, agent_id, &agent.id).await? => {
            Some(agent_id)
        }
        _ => None,
    };
    sqlx::query(
        "update agents set is_stopped = false,
                answers_to = case when $2 = any(answers_to) or $2 is null then answers_to
                                  else array_append(answers_to, $2) end
         where id = $1",
    )
    .bind(&agent.id)
    .bind(asker)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    set_working(tx, log, agent).await?;
    Ok(id)
}

/// Tells the agent of something that nobody wrote to it. An agent that was stopped reads it when it is asked to go on.
pub(crate) async fn tell(
    tx: &mut sqlx::PgTransaction<'_>,
    log: &mut EventLog,
    agent: &Locked,
    message: &NewMessage,
) -> Result<()> {
    if agent.is_stopped {
        append(tx, log, agent, message).await?;
    } else {
        deliver(tx, log, agent, message).await?;
    }
    Ok(())
}

/// Makes the agent work.
pub(crate) async fn set_working(
    tx: &mut sqlx::PgTransaction<'_>,
    log: &mut EventLog,
    agent: &Locked,
) -> Result<()> {
    sqlx::query(
        "update agents set status = 'working', blocked = null, last_active_at = now() where id = $1",
    )
    .bind(&agent.id)
    .execute(&mut **tx)
    .await
    .map_err(Error::internal)?;
    if agent.status != "working" {
        log.append(tx, &EventBody::Working {}).await?;
    }
    activate(tx, &agent.crew_id).await
}

impl Db {
    /// Whether a message with this key was delivered.
    pub async fn is_delivered(&self, key: &str) -> Result<bool> {
        sqlx::query_scalar("select exists (select 1 from events where delivery_key = $1)")
            .bind(key)
            .fetch_one(&self.pool)
            .await
            .map_err(Error::internal)
    }

    /// See `AgentService::send`.
    pub async fn send(&self, agent_id: &str, message: &NewMessage, by: By<'_>) -> Result<String> {
        let mut tx = self.begin().await?;
        if let Some(key) = &message.delivery_key
            && let Some(id) = delivered(&mut tx, key).await?
        {
            return Ok(id);
        }
        let ids = BTreeSet::from([agent_id.to_owned()]);
        let locked = lock_by(&mut tx, &ids, by).await?;
        let agent = locked.iter().find(|agent| agent.id == agent_id);
        let agent = agent.ok_or_else(no_agent)?;
        let mut log = EventLog::of(agent);
        let id = deliver(&mut tx, &mut log, agent, message).await?;
        log.close(&mut tx).await?;
        commit(tx).await?;
        Ok(id)
    }

    /// Hands a click on a card of the agent's conversation to the agent. A card takes one click until the agent
    /// changes it, and none that was made on an earlier version.
    pub async fn click_card(
        &self,
        agent_id: &str,
        action: CardAction,
        version: i32,
        by: &Person,
        artifacts: Vec<MessageArtifact>,
    ) -> Result<String> {
        let mut tx = self.begin().await?;
        let agent = lock(&mut tx, agent_id).await?;
        let taken = sqlx::query(
            "update cards set answered_by = $3
             where id = $1 and agent_id = $2 and version = $4 and answered_by is null",
        )
        .bind(&action.card_id)
        .bind(agent_id)
        .bind(Json(by))
        .bind(version)
        .execute(&mut *tx)
        .await
        .map_err(Error::internal)?;
        if taken.rows_affected() == 0 {
            let current: Option<i32> =
                sqlx::query_scalar("select version from cards where id = $1 and agent_id = $2")
                    .bind(&action.card_id)
                    .bind(agent_id)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(Error::internal)?;
            return Err(match current {
                Some(current) if current == version => {
                    Error::conflict("someone answered this card already")
                }
                Some(_) => Error::conflict("the agent changed this card meanwhile"),
                None => Error::not_found("the card"),
            });
        }
        let message = NewMessage {
            card: Some(action),
            artifacts,
            ..NewMessage::text(Sender::Person { person: by.clone() }, "")
        };
        let mut log = EventLog::of(&agent);
        let id = deliver(&mut tx, &mut log, &agent, &message).await?;
        log.close(&mut tx).await?;
        commit(tx).await?;
        Ok(id)
    }
}

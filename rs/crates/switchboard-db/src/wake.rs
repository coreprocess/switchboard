//! Signals between pods over PostgreSQL's LISTEN/NOTIFY. They only wake; the tables decide. A lost signal is made
//! up for by periodic sweeps.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::postgres::PgListener;
use switchboard_core::{Error, Result, service::Signal, text::cut_bytes};
use tokio::sync::broadcast;

use crate::{Db, json_text};

const EVENTS: &str = "switchboard_events";
const TEXT: &str = "switchboard_text";
/// PostgreSQL takes at most 8000 bytes per notification; JSON writes a control character with six.
const MAX_TEXT_BYTES: usize = 1_250;
const RECONNECT: Duration = Duration::from_secs(2);

/// Text a model is writing at this moment. It is only a preview: the complete message follows as an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextDelta {
    pub agent_id: String,
    pub text: String,
}

/// Receives the signals of all pods and hands them to this pod's followers.
#[derive(Clone)]
pub struct Wake {
    events: broadcast::Sender<Signal>,
    text: broadcast::Sender<TextDelta>,
}

impl Wake {
    /// Starts listening; the task ends with the runtime.
    pub fn start(db: &Db) -> Self {
        let wake = Self {
            events: broadcast::channel(4_096).0,
            text: broadcast::channel(4_096).0,
        };
        tokio::spawn(listen(db.clone(), wake.clone()));
        wake
    }

    /// Agents something happened to.
    pub fn events(&self) -> broadcast::Receiver<Signal> {
        self.events.subscribe()
    }

    pub fn text(&self) -> broadcast::Receiver<TextDelta> {
        self.text.subscribe()
    }
}

async fn listen(db: Db, wake: Wake) {
    loop {
        if let Err(error) = receive(&db, &wake).await {
            tracing::warn!(%error, "listening for signals failed; trying again");
        }
        tokio::time::sleep(RECONNECT).await;
    }
}

async fn receive(db: &Db, wake: &Wake) -> std::result::Result<(), sqlx::Error> {
    let mut listener = PgListener::connect_with(db.pool()).await?;
    listener.listen_all([EVENTS, TEXT]).await?;
    loop {
        let signal = listener.recv().await?;
        // sending fails only while nobody follows
        if signal.channel() == EVENTS {
            if let Ok(event) = serde_json::from_str(signal.payload()) {
                let _ = wake.events.send(event);
            }
        } else if let Ok(delta) = serde_json::from_str(signal.payload()) {
            let _ = wake.text.send(delta);
        }
    }
}

/// Wakes everyone who follows the agent, once the transaction is committed.
pub(crate) async fn notify(tx: &mut sqlx::PgTransaction<'_>, signal: &Signal) -> Result<()> {
    sqlx::query("select pg_notify($1, $2)")
        .bind(EVENTS)
        .bind(json_text(signal)?)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
    Ok(())
}

impl Db {
    /// Shows everyone who follows the agent the text that was just written.
    pub async fn send_text(&self, agent_id: &str, text: &str) -> Result<()> {
        let mut rest = text;
        while !rest.is_empty() {
            let part = cut_bytes(rest, MAX_TEXT_BYTES);
            rest = &rest[part.len()..];
            let delta = TextDelta {
                agent_id: agent_id.to_owned(),
                text: part.to_owned(),
            };
            sqlx::query("select pg_notify($1, $2)")
                .bind(TEXT)
                .bind(json_text(&delta)?)
                .execute(&self.pool)
                .await
                .map_err(Error::internal)?;
        }
        Ok(())
    }
}

//! Signals between pods over PostgreSQL's LISTEN/NOTIFY. They only wake; the tables decide. A lost signal is made
//! up for by periodic sweeps.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use sqlx::postgres::PgListener;
use switchboard_core::{Error, Result, text::cut_bytes};
use tokio::sync::broadcast;

use crate::Db;

const EVENTS: &str = "switchboard_events";
const TEXT: &str = "switchboard_text";
/// PostgreSQL takes at most 8000 bytes per notification; JSON escapes can double the text.
const MAX_TEXT_BYTES: usize = 3_500;
const RECONNECT: Duration = Duration::from_secs(2);

/// Text a model is writing at this moment. It is only a preview: the complete message follows as an event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TextDelta {
    pub session_id: String,
    /// Absent for the session's main thread.
    pub thread_id: Option<String>,
    pub text: String,
}

/// Receives the signals of all pods and hands them to this pod's followers.
#[derive(Clone)]
pub struct Wake {
    events: broadcast::Sender<String>,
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

    /// IDs of sessions with new events.
    pub fn events(&self) -> broadcast::Receiver<String> {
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
            let _ = wake.events.send(signal.payload().to_owned());
        } else if let Ok(delta) = serde_json::from_str(signal.payload()) {
            let _ = wake.text.send(delta);
        }
    }
}

pub(crate) async fn notify_events(
    tx: &mut sqlx::PgTransaction<'_>,
    session_id: &str,
) -> Result<()> {
    sqlx::query("select pg_notify($1, $2)")
        .bind(EVENTS)
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .map_err(Error::internal)?;
    Ok(())
}

impl Db {
    /// Shows everyone who follows the session the text that was just written.
    pub async fn send_text(
        &self,
        session_id: &str,
        thread_id: Option<&str>,
        text: &str,
    ) -> Result<()> {
        let mut rest = text;
        while !rest.is_empty() {
            let part = cut_bytes(rest, MAX_TEXT_BYTES);
            rest = &rest[part.len()..];
            let delta = TextDelta {
                session_id: session_id.to_owned(),
                thread_id: thread_id.map(str::to_owned),
                text: part.to_owned(),
            };
            sqlx::query("select pg_notify($1, $2)")
                .bind(TEXT)
                .bind(serde_json::to_string(&delta).map_err(Error::internal)?)
                .execute(&self.pool)
                .await
                .map_err(Error::internal)?;
        }
        Ok(())
    }
}

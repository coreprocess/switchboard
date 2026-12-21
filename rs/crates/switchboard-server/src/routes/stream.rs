//! Following a session live, as server-sent events.

use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use futures::{Stream, stream};
use serde::{Deserialize, Serialize};
use switchboard_core::{Error, event::SessionEvent, service::EventQuery};
use switchboard_db::wake::TextDelta;
use tokio::{
    sync::{
        broadcast::{self, error::RecvError},
        mpsc,
    },
    time::Instant,
};
use utoipa::{IntoParams, ToSchema};

use crate::{
    AppState,
    access::Access,
    error::{ApiResult, Failures, Ids, Params},
};

/// Finds events whose signal was lost.
pub const SWEEP: Duration = Duration::from_secs(10);
/// Ends a stream before the sign-in and the rights it was opened with get old; the browser opens the next one.
const MAX_AGE: Duration = Duration::from_secs(30 * 60);
const BUFFER: usize = 64;

#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Start {
    /// Begin after this event; with the first one when absent.
    #[serde(default)]
    pub after_seq: i64,
}

/// Text a model is writing at this moment.
#[derive(Debug, Serialize, ToSchema)]
pub struct TextPreview {
    /// The subagent's thread; absent for the session's main thread.
    #[serde(skip_serializing_if = "Option::is_none")]
    session_thread_id: Option<String>,
    /// Follows what came before.
    text: String,
}

/// Follows a session: `event` messages carry a `SessionEvent`, `text` messages a `TextPreview` of what the model is
/// writing. Text is only a preview; the complete message follows as an event.
#[utoipa::path(get, path = "/v1/sessions/{id}/events/stream", tag = "sessions", operation_id = "follow_session",
    params(("id" = String, Path), Start),
    responses((status = 200, body = SessionEvent, content_type = "text/event-stream"), Failures))]
pub async fn follow(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(start): Params<Start>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    // the right is checked when the stream opens; a stream ends by itself after `MAX_AGE`
    access.readable(state.db.session(&id).await?)?;
    let (sender, receiver) = mpsc::channel(BUFFER);
    tokio::spawn(async move {
        if let Err(error) = send_all(&state, &id, start.after_seq, &sender).await {
            tracing::warn!(session = %id, %error, "following a session failed");
        }
    });
    let messages = stream::unfold(receiver, async |mut receiver| {
        receiver.recv().await.map(|event| (Ok(event), receiver))
    });
    Ok(Sse::new(messages).keep_alive(KeepAlive::default()))
}

/// Sends until the browser leaves, the session is deleted or the stream gets too old.
async fn send_all(
    state: &AppState,
    id: &str,
    mut seq: i64,
    sender: &mpsc::Sender<Event>,
) -> switchboard_core::Result<()> {
    let end = Instant::now() + MAX_AGE;
    // listen first, read then: nothing can fall in between
    let mut signals = state.wake.events();
    let mut texts = state.wake.text();
    let mut sweep = tokio::time::interval(SWEEP);
    loop {
        let query = EventQuery {
            after_seq: Some(seq),
            ..EventQuery::default()
        };
        let events = state.db.events(id, &query).await?;
        let complete = events.is_empty();
        for event in events {
            seq = event.seq;
            if sender.send(event_message(&event)?).await.is_err() {
                return Ok(());
            }
        }
        if !complete {
            continue;
        }
        loop {
            tokio::select! {
                () = sender.closed() => return Ok(()),
                () = tokio::time::sleep_until(end) => return Ok(()),
                _ = sweep.tick() => break,
                () = news_of(id, &mut signals) => break,
                text = texts.recv() => {
                    if let Ok(text) = text
                        && text.session_id == id
                        && sender.send(text_message(text)?).await.is_err()
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Returns when the session may have new events; never when there are no signals any more.
pub async fn news_of(id: &str, signals: &mut broadcast::Receiver<String>) {
    loop {
        match signals.recv().await {
            Ok(session) if session != id => {}
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

fn event_message(event: &SessionEvent) -> switchboard_core::Result<Event> {
    Event::default()
        .event("event")
        .id(event.seq.to_string())
        .json_data(event)
        .map_err(Error::internal)
}

fn text_message(text: TextDelta) -> switchboard_core::Result<Event> {
    let preview = TextPreview {
        session_thread_id: text.thread_id,
        text: text.text,
    };
    Event::default()
        .event("text")
        .json_data(preview)
        .map_err(Error::internal)
}

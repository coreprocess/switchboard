//! Following an agent live, as server-sent events.

use std::{convert::Infallible, sync::Arc, time::Duration};

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
};
use futures::{Stream, stream};
use serde::{Deserialize, Serialize};
use switchboard_core::{
    Error,
    event::Event as AgentEvent,
    service::{EventQuery, Signal},
};
use switchboard_db::wake::TextDelta;
use tokio::{
    sync::{
        broadcast::{
            self,
            error::{RecvError, TryRecvError},
        },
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
    /// Follows what came before.
    text: String,
}

/// Follows an agent: `event` messages carry an `Event`, `text` messages a `TextPreview` of what the model is writing.
/// Text is only a preview; the complete text follows as an event. The stream ends by itself after a while, and when
/// the agent is deleted.
#[utoipa::path(get, path = "/v1/agents/{id}/stream", tag = "agents", operation_id = "follow_agent",
    params(("id" = String, Path), Start),
    responses((status = 200, body = AgentEvent, content_type = "text/event-stream"), Failures))]
pub async fn follow(
    State(state): State<Arc<AppState>>,
    access: Access,
    Ids(id): Ids<String>,
    Params(start): Params<Start>,
) -> ApiResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    // the right is checked when the stream opens; a stream ends by itself after `MAX_AGE`
    access.readable(state.db.agent(&id).await?)?;
    let (sender, receiver) = mpsc::channel(BUFFER);
    tokio::spawn(async move {
        if let Err(error) = send_all(&state, &id, start.after_seq, &sender).await {
            tracing::warn!(agent = %id, %error, "following an agent failed");
        }
    });
    let messages = stream::unfold(receiver, async |mut receiver| {
        receiver.recv().await.map(|event| (Ok(event), receiver))
    });
    Ok(Sse::new(messages).keep_alive(KeepAlive::default()))
}

/// Sends until the browser leaves, the agent is deleted or the stream gets too old.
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
        // what was written before an event goes out before it, or it would look like the start of the next text
        for text in waiting_texts(&mut texts, id) {
            if sender.send(text_message(text)?).await.is_err() {
                return Ok(());
            }
        }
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
        // nothing new: it may be gone
        if state.db.agent(id).await?.is_none() {
            return Ok(());
        }
        loop {
            tokio::select! {
                () = sender.closed() => return Ok(()),
                () = tokio::time::sleep_until(end) => return Ok(()),
                _ = sweep.tick() => break,
                () = news_of(&mut signals, |signal| signal.agent_id == id) => break,
                text = texts.recv() => {
                    if let Ok(text) = text
                        && text.agent_id == id
                        && sender.send(text_message(text)?).await.is_err()
                    {
                        return Ok(());
                    }
                }
            }
        }
    }
}

/// Returns when something may have happened that `concerns` the caller; never when there are no signals any more.
pub async fn news_of(
    signals: &mut broadcast::Receiver<Signal>,
    concerns: impl Fn(&Signal) -> bool,
) {
    loop {
        match signals.recv().await {
            Ok(signal) if !concerns(&signal) => {}
            Ok(_) | Err(RecvError::Lagged(_)) => return,
            Err(RecvError::Closed) => std::future::pending().await,
        }
    }
}

/// The agent's text that has arrived but was not sent yet.
fn waiting_texts(texts: &mut broadcast::Receiver<TextDelta>, id: &str) -> Vec<TextDelta> {
    let mut waiting = Vec::new();
    loop {
        match texts.try_recv() {
            Ok(text) if text.agent_id == id => waiting.push(text),
            // a preview may have gaps
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(TryRecvError::Empty | TryRecvError::Closed) => return waiting,
        }
    }
}

fn event_message(event: &AgentEvent) -> switchboard_core::Result<Event> {
    Event::default()
        .event("event")
        .id(event.seq.to_string())
        .json_data(event)
        .map_err(Error::internal)
}

fn text_message(text: TextDelta) -> switchboard_core::Result<Event> {
    let preview = TextPreview { text: text.text };
    Event::default()
        .event("text")
        .json_data(preview)
        .map_err(Error::internal)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_text_is_the_agents_own_and_in_order() {
        let (sender, mut texts) = broadcast::channel(4);
        let write = |agent_id: &str, text: &str| {
            let (agent_id, text) = (agent_id.to_owned(), text.to_owned());
            sender.send(TextDelta { agent_id, text }).expect("sent");
        };
        assert!(waiting_texts(&mut texts, "a").is_empty());
        // the first one no longer fits and is lost
        for (agent_id, text) in [("a", "1"), ("a", "2"), ("b", "3"), ("a", "4"), ("a", "5")] {
            write(agent_id, text);
        }
        let waiting = waiting_texts(&mut texts, "a");
        let waiting: Vec<&str> = waiting.iter().map(|text| text.text.as_str()).collect();
        assert_eq!(waiting, ["2", "4", "5"]);
        assert!(waiting_texts(&mut texts, "a").is_empty());
    }
}

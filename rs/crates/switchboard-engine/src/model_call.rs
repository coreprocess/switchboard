//! Requests to an agent's model: when to ask again, and what follows from an answer.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use switchboard_core::{
    agent::{Block as Blocked, BlockKind},
    content::{Block, Message},
    event::ProblemKind,
    model::{ModelError, ModelInfo, ModelRequest, ModelResponse, TextSink},
    usage::Usage,
};
use switchboard_db::run::Worker;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    compaction,
    crew::Member,
    files,
    flow::{Flow, Halt},
    live::{Basis, Prefix},
    media::{forget_media, has_media},
    record::{book, cut_offs, estimate},
};

/// The most an answer may have. Azure counts this against the rate limit before the answer is written, so the models'
/// own maximum would use up the limit with few requests.
const MAX_OUTPUT_TOKENS: i64 = 32_000;

const ATTEMPTS: u32 = 8;
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

const TOO_LONG: &str = "The message is too long for the model, even without the conversation before it. Send it in \
                        smaller parts.";

/// How often the text a model is writing is passed on.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(150);

pub(crate) enum Asked {
    /// The agent has something to do next, or something changed that decides about it.
    GoOn,
    /// The model answered with nothing at all.
    Silent,
    Blocked(Blocked),
}

/// What became of a request, after all tries.
pub(crate) enum Reply {
    Answer(ModelResponse, Duration),
    TooLong,
    Stale,
    /// The provider refuses the request, maybe for an image or a document in it.
    Unshowable(String),
    /// Somebody stopped the agent.
    Stopped,
    /// The crew may ask no model any more.
    Blocked(Blocked),
    Failed(String),
}

pub(crate) fn failed(reason: impl Into<String>) -> Asked {
    Asked::Blocked(Blocked {
        kind: BlockKind::ModelFailed,
        reason: reason.into(),
    })
}

/// Passes on what the model writes, and counts it.
struct Preview<'a> {
    sender: mpsc::UnboundedSender<String>,
    written: &'a AtomicUsize,
}

impl TextSink for Preview<'_> {
    fn text(&self, delta: &str) {
        self.written.fetch_add(delta.len(), Ordering::Relaxed);
        // without a receiver nobody watches any more
        let _ = self.sender.send(delta.to_owned());
    }
}

impl Member {
    pub async fn ask(
        &self,
        worker: &Worker,
        basis: &Basis,
        prefix: Prefix,
        messages: Vec<Message>,
        stop: &CancellationToken,
    ) -> Flow<Asked> {
        let ask = Request {
            worker,
            basis,
            prefix: &prefix,
        };
        if worker.context_tokens > compaction::limit(&basis.model) {
            return self.compact(&ask, messages, stop).await;
        }
        let cut_offs = cut_offs(&messages);
        let request = self.request(&ask, messages.clone()).await?;
        let reply = match self.respond(worker, request, stop, true).await? {
            Reply::Unshowable(reason) => {
                self.ask_without_media(&ask, &messages, &reason, stop)
                    .await?
            }
            reply => reply,
        };
        match reply {
            Reply::Answer(response, duration) => {
                self.record(&basis.model, &prefix, response, duration, cut_offs)
                    .await
            }
            // a summary keeps the unanswered message as it is, so it would not make this one shorter
            Reply::TooLong if messages.len() == 1 => Ok(failed(TOO_LONG)),
            Reply::TooLong => self.compact(&ask, messages, stop).await,
            Reply::Stale => self.forget_reasoning(&ask, messages).await,
            Reply::Stopped => Ok(Asked::GoOn),
            Reply::Blocked(block) => Ok(Asked::Blocked(block)),
            Reply::Failed(reason) | Reply::Unshowable(reason) => Ok(failed(reason)),
        }
    }

    pub async fn request(&self, ask: &Request<'_>, messages: Vec<Message>) -> Flow<ModelRequest> {
        let model = &ask.basis.model;
        Ok(ModelRequest {
            model: model.id.clone(),
            system: ask.prefix.system.clone(),
            tools: ask.prefix.tools.clone(),
            messages: files::resolve(&self.engine().db, messages).await?,
            effort: ask.basis.setup.model.effort,
            max_output_tokens: model.max_output_tokens.min(MAX_OUTPUT_TOKENS),
            cache_key: self.id.clone(),
        })
    }

    /// Sends the request until it gets an answer or no further try makes sense.
    pub async fn respond(
        &self,
        worker: &Worker,
        request: ModelRequest,
        stop: &CancellationToken,
        with_preview: bool,
    ) -> Flow<Reply> {
        let mut pause = FIRST_PAUSE;
        let mut attempt = 1;
        loop {
            // other agents of the crew spend from the same budget
            if let Some(block) = self.engine().check_budget(&worker.crew_id).await? {
                return Ok(Reply::Blocked(block));
            }
            let started = Instant::now();
            let written = AtomicUsize::new(0);
            let error = match self
                .attempt(request.clone(), stop, &written, with_preview)
                .await
            {
                Ok(response) => return Ok(Reply::Answer(response, started.elapsed())),
                Err(error) => error,
            };
            let written = written.into_inner();
            if written > 0 || matches!(error, ModelError::Cancelled) {
                self.book_interrupted(worker, &request, written, started.elapsed())
                    .await?;
            }
            let error = match error {
                // nothing of the answer is stored: the next pod asks again
                ModelError::Cancelled if self.crew.drain.is_cancelled() => {
                    return Err(Halt::Draining);
                }
                ModelError::Cancelled => return Ok(Reply::Stopped),
                ModelError::ContextTooLong => return Ok(Reply::TooLong),
                ModelError::StaleReasoning(_) if has_reasoning(&request.messages) => {
                    return Ok(Reply::Stale);
                }
                ModelError::Invalid(reason) if has_media(&request.messages) => {
                    return Ok(Reply::Unshowable(reason));
                }
                error => error,
            };
            let retrying = error.is_transient() && attempt < ATTEMPTS;
            let kind = match error {
                ModelError::Overloaded => ProblemKind::ModelOverloaded,
                ModelError::RateLimited { .. } => ProblemKind::ModelRateLimited,
                _ => ProblemKind::ModelRequestFailed,
            };
            self.report(kind, error.to_string(), retrying).await?;
            if !retrying {
                return Ok(Reply::Failed(error.to_string()));
            }
            let wait = match error {
                ModelError::RateLimited {
                    retry_after: Some(wait),
                } => wait.clamp(FIRST_PAUSE, 2 * LONGEST_PAUSE),
                _ => pause,
            };
            attempt += 1;
            pause = (pause * 2).min(LONGEST_PAUSE);
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = stop.cancelled() => return Ok(Reply::Stopped),
                () = self.crew.drain.cancelled() => return Err(Halt::Draining),
            }
        }
    }

    async fn attempt(
        &self,
        request: ModelRequest,
        stop: &CancellationToken,
        written: &AtomicUsize,
        with_preview: bool,
    ) -> Result<ModelResponse, ModelError> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let ask = async {
            // dropped at the end of this block, which ends the preview
            let preview = Preview { sender, written };
            self.engine().models.respond(request, &preview, stop).await
        };
        let both = async { tokio::join!(ask, self.preview(receiver, with_preview)).0 };
        tokio::select! {
            response = both => response,
            () = self.crew.drain.cancelled() => Err(ModelError::Cancelled),
        }
    }

    /// Providers charge for a request that was interrupted, but don't say how much: they tell it at the end of the
    /// answer. Without an estimate a crew could pass its budget unnoticed.
    async fn book_interrupted(
        &self,
        worker: &Worker,
        request: &ModelRequest,
        written: usize,
        duration: Duration,
    ) -> Flow<()> {
        let mut usage: Usage = estimate(request, worker.context_tokens, written);
        // without a price the cost stays open, as it does for complete answers
        if let Ok(Some(ModelInfo {
            price: Some(price), ..
        })) = self.engine().models.find(&request.model).await
        {
            usage.list_cost_usd = price.cost(&usage);
        }
        let mut step = self.step().await?;
        book(&mut step, &request.model, usage, duration).await?;
        step.commit().await?;
        Ok(())
    }

    /// Shows followers the text while it is written, in portions.
    async fn preview(&self, mut text: mpsc::UnboundedReceiver<String>, shown: bool) {
        while let Some(mut portion) = text.recv().await {
            tokio::time::sleep(PREVIEW_INTERVAL).await;
            while let Ok(more) = text.try_recv() {
                portion.push_str(&more);
            }
            if !shown {
                continue;
            }
            if let Err(error) = self.engine().db.send_text(&self.id, &portion).await {
                tracing::debug!(%error, "a preview was not sent");
            }
        }
    }

    /// Goes on without the reasoning a provider does not take back any more.
    async fn forget_reasoning(&self, ask: &Request<'_>, mut messages: Vec<Message>) -> Flow<Asked> {
        tracing::warn!(agent = %self.id, "the model's earlier reasoning was dropped");
        for message in &mut messages {
            message
                .content
                .retain(|block| !matches!(block, Block::Opaque { .. }));
        }
        messages.retain(|message| !message.content.is_empty());
        self.replace_transcript(ask, &messages).await
    }

    /// Asks once more without images and documents: the one the provider refuses would make it refuse every later
    /// request. They are given up only when this helps, since a request may be refused for another reason.
    async fn ask_without_media(
        &self,
        ask: &Request<'_>,
        messages: &[Message],
        reason: &str,
        stop: &CancellationToken,
    ) -> Flow<Reply> {
        let mut messages = messages.to_vec();
        forget_media(&mut messages);
        let request = self.request(ask, messages.clone()).await?;
        let reply = self.respond(ask.worker, request, stop, true).await?;
        if matches!(reply, Reply::Answer(..)) {
            tracing::warn!(agent = %self.id, "images and documents were dropped");
            tracing::debug!(agent = %self.id, reason, "the provider refused them");
            self.replace_transcript(ask, &messages).await?;
        }
        Ok(reply)
    }

    async fn replace_transcript(&self, ask: &Request<'_>, messages: &[Message]) -> Flow<Asked> {
        let mut step = self.step().await?;
        step.restart_transcript(messages).await?;
        step.set_prefix(ask.prefix).await?;
        step.set_context_tokens(ask.worker.context_tokens).await?;
        step.commit().await?;
        Ok(Asked::GoOn)
    }
}

/// What every request of an agent has in common.
pub(crate) struct Request<'a> {
    pub worker: &'a Worker,
    pub basis: &'a Basis,
    pub prefix: &'a Prefix,
}

fn has_reasoning(messages: &[Message]) -> bool {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| matches!(block, Block::Opaque { .. }))
}

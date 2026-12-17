//! One request to a thread's model, and what follows from its answer.

use std::{
    sync::atomic::{AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use switchboard_core::{
    agent::PermissionPolicy,
    content::{Block, ContentBlock, Message, Role, text_of},
    event::{EventBody, SessionErrorKind, StopReason},
    id::{Kind, new_id},
    model::{ModelError, ModelInfo, ModelRequest, ModelResponse, ModelStop, TextSink},
    session::Usage,
    text::cut_bytes,
    tool_input::unreadable_text,
};
use switchboard_db::run::{CallKind, CallStatus, Step, Thread, ToolCall};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::{
    compaction,
    media::{forget_media, has_media},
    run::{Flow, Halt, Run},
    toolbox::{Prefix, Route},
    transcript::{storable, storable_value},
};

/// The most an answer may have. Azure counts this against the rate limit before the answer is written, so the models'
/// own maximum would use up the limit with few requests.
const MAX_OUTPUT_TOKENS: i64 = 32_000;

const ATTEMPTS: u32 = 8;
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(60);

const TOO_LONG: &str = "The message is too long for the model, even without the conversation before it. Send it in \
                        smaller parts.";

/// Roughly what a token of text takes in bytes.
const BYTES_PER_TOKEN: usize = 4;

/// How often the text a model is writing is passed on.
const PREVIEW_INTERVAL: Duration = Duration::from_millis(150);

const CUT_OFF: &str = "[switchboard:notice] Your answer reached the limit for one message and was cut off there. Go \
                       on where it stopped, and write long files in several parts.";
/// An agent that is cut off this often in a row does not get anywhere.
const MAX_CUT_OFFS: usize = 5;

pub(crate) enum Asked {
    /// The thread has something to do next.
    GoOn,
    Stop(StopReason),
}

/// What became of a request, after all tries.
pub(crate) enum Reply {
    Answer(ModelResponse, Duration),
    TooLong,
    Stale,
    /// The provider refuses the request, maybe for an image or a document in it.
    Unshowable(String),
    Interrupted,
    /// The session's log says why.
    Failed,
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

impl Run {
    pub async fn ask(
        &self,
        thread: &mut Thread,
        messages: Vec<Message>,
        interrupt: &CancellationToken,
    ) -> Flow<Asked> {
        if self.budget_is_spent().await? {
            return Ok(Asked::Stop(StopReason::BudgetReached));
        }
        let model = match self.engine.deployed_model(&thread.agent.model).await {
            Ok(model) => model,
            Err(error) => {
                let kind = SessionErrorKind::ModelRequestFailed;
                self.report_error(thread, kind, error.to_string(), false)
                    .await?;
                return Ok(Asked::Stop(StopReason::RetriesExhausted));
            }
        };
        if thread.context_tokens > compaction::limit(&model) {
            return self.compact(thread, &model, messages, interrupt).await;
        }
        // it waits for MCP servers
        let prefix = tokio::select! {
            prefix = self.prefix(thread) => prefix?,
            () = interrupt.cancelled() => return Ok(Asked::Stop(StopReason::EndTurn)),
            () = self.drain.cancelled() => return Err(Halt::Draining),
        };
        let cut_offs = cut_offs(&messages);
        let request = self
            .request(thread, &model, &prefix, messages.clone())
            .await?;
        match self.respond(thread, request, interrupt, true).await? {
            Reply::Answer(response, duration) => {
                self.record(thread, &model, &prefix, response, duration, cut_offs)
                    .await
            }
            // a summary keeps the unanswered message as it is, so it would not make this one shorter
            Reply::TooLong if messages.len() == 1 => {
                let kind = SessionErrorKind::ModelRequestFailed;
                self.report_error(thread, kind, TOO_LONG.to_owned(), false)
                    .await?;
                Ok(Asked::Stop(StopReason::RetriesExhausted))
            }
            Reply::TooLong => self.compact(thread, &model, messages, interrupt).await,
            Reply::Stale => self.forget_reasoning(thread, messages).await,
            Reply::Unshowable(reason) => self.forget_media(thread, messages, &reason).await,
            Reply::Interrupted => Ok(Asked::Stop(StopReason::EndTurn)),
            Reply::Failed => Ok(Asked::Stop(StopReason::RetriesExhausted)),
        }
    }

    pub async fn request(
        &self,
        thread: &Thread,
        model: &ModelInfo,
        prefix: &Prefix,
        messages: Vec<Message>,
    ) -> Flow<ModelRequest> {
        Ok(ModelRequest {
            model: model.id.clone(),
            system: prefix.system.clone(),
            tools: prefix.tools.clone(),
            messages: self.files.resolve(messages).await?,
            effort: thread.agent.model.effort,
            max_output_tokens: model.max_output_tokens.min(MAX_OUTPUT_TOKENS),
            cache_key: thread.id.clone(),
        })
    }

    /// Sends the request until it gets an answer or no further try makes sense.
    pub async fn respond(
        &self,
        thread: &Thread,
        request: ModelRequest,
        interrupt: &CancellationToken,
        with_preview: bool,
    ) -> Flow<Reply> {
        let mut pause = FIRST_PAUSE;
        for attempt in 1..=ATTEMPTS {
            let started = Instant::now();
            let written = AtomicUsize::new(0);
            let error = match self
                .attempt(thread, request.clone(), interrupt, &written, with_preview)
                .await?
            {
                Ok(response) => return Ok(Reply::Answer(response, started.elapsed())),
                Err(ModelError::Cancelled) => {
                    self.book_interrupted(
                        thread,
                        &request,
                        written.into_inner(),
                        started.elapsed(),
                    )
                    .await?;
                    return Ok(Reply::Interrupted);
                }
                Err(ModelError::ContextTooLong) => return Ok(Reply::TooLong),
                Err(ModelError::StaleReasoning(_)) if has_reasoning(&request.messages) => {
                    return Ok(Reply::Stale);
                }
                Err(ModelError::Invalid(reason)) if has_media(&request.messages) => {
                    return Ok(Reply::Unshowable(reason));
                }
                Err(error) => error,
            };
            let retrying = error.is_transient() && attempt < ATTEMPTS;
            let kind = match error {
                ModelError::Overloaded => SessionErrorKind::ModelOverloaded,
                ModelError::RateLimited { .. } => SessionErrorKind::ModelRateLimited,
                _ => SessionErrorKind::ModelRequestFailed,
            };
            self.report_error(thread, kind, error.to_string(), retrying)
                .await?;
            if !retrying {
                return Ok(Reply::Failed);
            }
            let wait = match error {
                ModelError::RateLimited {
                    retry_after: Some(wait),
                } => wait.clamp(FIRST_PAUSE, 2 * LONGEST_PAUSE),
                _ => pause,
            };
            pause = (pause * 2).min(LONGEST_PAUSE);
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = interrupt.cancelled() => return Ok(Reply::Interrupted),
                () = self.drain.cancelled() => return Err(Halt::Draining),
            }
        }
        Ok(Reply::Failed)
    }

    async fn attempt(
        &self,
        thread: &Thread,
        request: ModelRequest,
        interrupt: &CancellationToken,
        written: &AtomicUsize,
        with_preview: bool,
    ) -> Flow<Result<ModelResponse, ModelError>> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let ask = async {
            // dropped at the end of this block, which ends the preview
            let preview = Preview { sender, written };
            self.engine
                .models
                .respond(request, &preview, interrupt)
                .await
        };
        let both = async { tokio::join!(ask, self.preview(thread, receiver, with_preview)).0 };
        tokio::select! {
            response = both => Ok(response),
            // nothing of the request is stored yet: the next pod asks again
            () = self.drain.cancelled() => Err(Halt::Draining),
        }
    }

    /// Providers charge for a request that was interrupted, but don't say how much: they tell it at the end of the
    /// answer. Without an estimate a session could pass its budget unnoticed.
    async fn book_interrupted(
        &self,
        thread: &Thread,
        request: &ModelRequest,
        written: usize,
        duration: Duration,
    ) -> Flow<()> {
        let mut usage = estimate(request, thread.context_tokens, written);
        // without a price the cost stays open, as it does for complete answers
        if let Ok(Some(model)) = self.engine.models.find(&request.model).await
            && let Some(price) = &model.price
        {
            usage.list_cost_usd = price.cost(&usage);
        }
        let mut step = self.step().await?;
        book(&mut step, thread, &request.model, usage, duration).await?;
        step.commit().await?;
        Ok(())
    }

    /// Shows followers the text while it is written, in portions.
    async fn preview(
        &self,
        thread: &Thread,
        mut text: mpsc::UnboundedReceiver<String>,
        shown: bool,
    ) {
        while let Some(mut portion) = text.recv().await {
            tokio::time::sleep(PREVIEW_INTERVAL).await;
            while let Ok(more) = text.try_recv() {
                portion.push_str(&more);
            }
            if !shown {
                continue;
            }
            let sent = self
                .engine
                .db
                .send_text(&self.session.id, thread.event_id(), &portion);
            if let Err(error) = sent.await {
                tracing::debug!(%error, "a preview was not sent");
            }
        }
    }

    async fn budget_is_spent(&self) -> Flow<bool> {
        let Some(budget) = &self.session.budget else {
            return Ok(false);
        };
        let session = self.engine.db.session(&self.session.id).await?;
        Ok(session.is_some_and(|session| session.usage.list_cost_usd >= budget.max_list_cost_usd))
    }

    /// Stores the answer, its tool calls and its cost in one step.
    async fn record(
        &self,
        thread: &mut Thread,
        model: &ModelInfo,
        prefix: &Prefix,
        response: ModelResponse,
        duration: Duration,
        cut_offs: usize,
    ) -> Flow<Asked> {
        let context_tokens = response.usage.context_tokens();
        let mut step = self.step().await?;
        book(&mut step, thread, &model.id, response.usage, duration).await?;
        if let ModelStop::Refusal { explanation } = response.stop {
            // what was written before a refusal is not to be continued
            step.commit().await?;
            return Ok(Asked::Stop(StopReason::Refusal { explanation }));
        }
        if let Some(summary) = response.thinking_summary.map(storable) {
            let summary = Some(summary);
            step.event(thread, &EventBody::AgentThinking { summary })
                .await?;
        }
        let content: Vec<Block> = response.content.into_iter().map(storable_block).collect();
        if !content.is_empty() {
            let message = Message {
                role: Role::Assistant,
                content: content.clone(),
            };
            step.append_message(thread, &message).await?;
        }
        step.set_context_tokens(thread, context_tokens).await?;
        let calls = record_content(&mut step, thread, prefix, content).await?;
        let cut_off = response.stop == ModelStop::MaxTokens && calls == 0;
        if cut_off && cut_offs < MAX_CUT_OFFS {
            let notice = Message::user([ContentBlock::text(CUT_OFF)]);
            step.append_message(thread, &notice).await?;
        }
        step.commit().await?;
        if calls > 0 || (cut_off && cut_offs < MAX_CUT_OFFS) {
            return Ok(Asked::GoOn);
        }
        Ok(Asked::Stop(StopReason::EndTurn))
    }

    /// Goes on without the reasoning a provider does not take back any more.
    async fn forget_reasoning(
        &self,
        thread: &mut Thread,
        mut messages: Vec<Message>,
    ) -> Flow<Asked> {
        tracing::warn!(session = %self.session.id, "the model's earlier reasoning was dropped");
        for message in &mut messages {
            message
                .content
                .retain(|block| !matches!(block, Block::Opaque { .. }));
        }
        messages.retain(|message| !message.content.is_empty());
        self.replace_transcript(thread, &messages).await
    }

    /// Goes on without images and documents: the one the provider refuses would make it refuse every later request.
    async fn forget_media(
        &self,
        thread: &mut Thread,
        mut messages: Vec<Message>,
        reason: &str,
    ) -> Flow<Asked> {
        tracing::warn!(session = %self.session.id, reason, "images and documents were dropped");
        forget_media(&mut messages);
        self.replace_transcript(thread, &messages).await
    }

    async fn replace_transcript(&self, thread: &mut Thread, messages: &[Message]) -> Flow<Asked> {
        let context_tokens = thread.context_tokens;
        let mut step = self.step().await?;
        step.restart_transcript(thread, messages).await?;
        step.set_context_tokens(thread, context_tokens).await?;
        step.commit().await?;
        Ok(Asked::GoOn)
    }
}

/// Adds a request to what the session used.
pub(crate) async fn book(
    step: &mut Step,
    thread: &Thread,
    model: &str,
    usage: Usage,
    duration: Duration,
) -> Flow<()> {
    step.add_usage(&usage).await?;
    let body = EventBody::ModelRequestEnd {
        model: model.to_owned(),
        usage,
        duration_ms: i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
    };
    step.event(thread, &body).await?;
    Ok(())
}

/// What a request used up to its interruption: the conversation so far from the provider's cache, the newest message,
/// and the text that had arrived.
fn estimate(request: &ModelRequest, context_tokens: i64, written: usize) -> Usage {
    let tokens = |bytes: usize| i64::try_from(bytes / BYTES_PER_TOKEN).unwrap_or(i64::MAX);
    let size = |messages: &[Message]| -> usize {
        messages
            .iter()
            .flat_map(|message| &message.content)
            .map(|block| match block {
                Block::Text { text } => text.len(),
                Block::ToolResult { content, .. } => text_of(content).len(),
                _ => 0,
            })
            .sum()
    };
    let new = match request.messages.last() {
        Some(last) if context_tokens > 0 => size(std::slice::from_ref(last)),
        _ => request.system.len() + size(&request.messages),
    };
    Usage {
        input_tokens: tokens(new),
        cache_read_input_tokens: context_tokens,
        output_tokens: tokens(written),
        ..Usage::default()
    }
}

/// Shows the answer's text as messages and records its tool calls; returns how many there are.
async fn record_content(
    step: &mut Step,
    thread: &Thread,
    prefix: &Prefix,
    content: Vec<Block>,
) -> Flow<usize> {
    let mut calls = 0;
    let mut text = Vec::new();
    for block in content {
        match block {
            Block::Text { text: part } => {
                if !part.trim().is_empty() {
                    text.push(ContentBlock::Text { text: part });
                }
            }
            Block::ToolUse { id, name, input } => {
                show_message(step, thread, &mut text).await?;
                record_call(step, thread, prefix.routes.get(&name), id, name, input).await?;
                calls += 1;
            }
            _ => {}
        }
    }
    show_message(step, thread, &mut text).await?;
    Ok(calls)
}

async fn show_message(step: &mut Step, thread: &Thread, text: &mut Vec<ContentBlock>) -> Flow<()> {
    if !text.is_empty() {
        let content = std::mem::take(text);
        step.event(thread, &EventBody::AgentMessage { content })
            .await?;
    }
    Ok(())
}

async fn record_call(
    step: &mut Step,
    thread: &Thread,
    route: Option<&Route>,
    provider_call_id: String,
    name: String,
    input: serde_json::Value,
) -> Flow<()> {
    let asks = matches!(
        route,
        Some(
            Route::Toolset {
                policy: PermissionPolicy::AlwaysAsk,
            } | Route::Mcp {
                policy: PermissionPolicy::AlwaysAsk,
                ..
            }
        )
    );
    let (kind, status) = match route {
        Some(Route::Custom) => (CallKind::Custom, CallStatus::NeedsResult),
        Some(Route::Platform) => (CallKind::Platform, CallStatus::Pending),
        Some(Route::Mcp { .. }) if asks => (CallKind::Mcp, CallStatus::NeedsConfirmation),
        Some(Route::Mcp { .. }) => (CallKind::Mcp, CallStatus::Pending),
        Some(Route::Toolset { .. }) if asks => (CallKind::Toolset, CallStatus::NeedsConfirmation),
        Some(Route::Toolset { .. }) | None => (CallKind::Toolset, CallStatus::Pending),
    };
    let (mcp_server_name, shown_name) = match route {
        Some(Route::Mcp { server, tool, .. }) => (Some(server.clone()), tool.clone()),
        _ => (None, name),
    };
    let body = match (&mcp_server_name, kind) {
        (Some(server), _) => EventBody::AgentMcpToolUse {
            mcp_server_name: server.clone(),
            name: shown_name.clone(),
            input: input.clone(),
            requires_confirmation: asks,
        },
        (None, CallKind::Custom) => EventBody::AgentCustomToolUse {
            name: shown_name.clone(),
            input: input.clone(),
        },
        (None, _) => EventBody::AgentToolUse {
            name: shown_name.clone(),
            input: input.clone(),
            requires_confirmation: asks,
        },
    };
    let call = ToolCall {
        id: new_id(Kind::Event),
        thread_id: thread.id.clone(),
        provider_call_id,
        kind,
        mcp_server_name,
        name: shown_name,
        input,
        status,
        result: Vec::new(),
        is_error: false,
    };
    step.new_call(thread, &call, &body).await?;
    let refusal = if route.is_none() {
        Some(format!(
            "There is no tool '{}'.",
            cut_bytes(&call.name, 100)
        ))
    } else {
        unreadable_text(&call.input)
            .map(|_| "The call was not carried out: its input is not a JSON object.".to_owned())
    };
    if let Some(text) = refusal {
        step.finish_call(thread, &call, vec![ContentBlock::text(text)], true)
            .await?;
    }
    Ok(())
}

fn storable_block(block: Block) -> Block {
    match block {
        Block::Text { text } => Block::Text {
            text: storable(text),
        },
        Block::ToolUse { id, name, input } => Block::ToolUse {
            id,
            name: storable(name),
            input: storable_value(input),
        },
        other => other,
    }
}

fn has_reasoning(messages: &[Message]) -> bool {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| matches!(block, Block::Opaque { .. }))
}

/// How many answers in a row were cut off, counted from the end.
fn cut_offs(messages: &[Message]) -> usize {
    messages
        .iter()
        .rev()
        .filter(|message| message.role == Role::User)
        .take_while(|message| message.text() == CUT_OFF)
        .count()
}

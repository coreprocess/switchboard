//! Storing what a model answered: its text, its tool calls and its cost, in one step.

use std::time::Duration;

use switchboard_core::{
    agent::{Block as Blocked, BlockKind},
    content::{Block, ContentBlock, Message, Role, text_of},
    event::EventBody,
    id::{Kind, new_id},
    model::{ModelInfo, ModelRequest, ModelResponse, ModelStop},
    text::cut_bytes,
    tool_input::unreadable_text,
    usage::Usage,
};
use switchboard_db::{
    calls::{CallKind, CallStatus, Outcome, ToolCall},
    run::Step,
};

use crate::{
    crew::Member,
    flow::Flow,
    live::{Prefix, Route},
    model_call::{Asked, failed},
    transcript::{storable, storable_value},
};

/// Roughly what a token of text takes in bytes.
const BYTES_PER_TOKEN: usize = 4;

const CUT_OFF: &str = "[switchboard:notice] Your answer reached the limit for one message and was cut off there. Go \
                       on where it stopped, and write long files in several parts.";
/// An agent that is cut off this often in a row does not get anywhere.
const MAX_CUT_OFFS: usize = 5;

impl Member {
    pub async fn record(
        &self,
        model: &ModelInfo,
        prefix: &Prefix,
        response: ModelResponse,
        duration: Duration,
        cut_offs: usize,
    ) -> Flow<Asked> {
        let context_tokens = response.usage.context_tokens();
        let mut step = self.step().await?;
        book(&mut step, &model.id, response.usage, duration).await?;
        if let ModelStop::Refusal { explanation } = response.stop {
            // what was written before a refusal is not to be continued
            step.commit().await?;
            let reason = match explanation {
                Some(explanation) => format!("The model declined to go on: {explanation}"),
                None => "The model declined to go on.".to_owned(),
            };
            return Ok(Asked::Blocked(Blocked {
                kind: BlockKind::Refused,
                reason,
            }));
        }
        if let Some(summary) = response.thinking_summary.map(storable) {
            let summary = Some(summary);
            step.event(&EventBody::AgentThinking { summary }).await?;
        }
        let content: Vec<Block> = response.content.into_iter().map(storable_block).collect();
        let is_silent = content.is_empty();
        if !is_silent {
            let message = Message {
                role: Role::Assistant,
                content: content.clone(),
            };
            step.append_message(&message).await?;
        }
        step.set_context_tokens(context_tokens).await?;
        let calls = self.record_content(&mut step, prefix, content).await?;
        let is_cut_off = response.stop == ModelStop::MaxTokens && calls == 0;
        let is_hopeless = is_cut_off && cut_offs >= MAX_CUT_OFFS;
        if is_cut_off && !is_hopeless {
            let notice = Message::user([ContentBlock::text(CUT_OFF)]);
            step.append_message(&notice).await?;
        }
        step.commit().await?;
        if is_hopeless {
            return Ok(failed(format!(
                "The model's answer reached the limit for one message {} times in a row.",
                cut_offs + 1
            )));
        }
        if is_silent && !is_cut_off {
            return Ok(Asked::Silent);
        }
        Ok(Asked::GoOn)
    }

    /// Shows the answer's text and records its tool calls; returns how many there are.
    async fn record_content(
        &self,
        step: &mut Step,
        prefix: &Prefix,
        content: Vec<Block>,
    ) -> Flow<usize> {
        let mut calls = 0;
        let mut texts = Vec::new();
        for block in content {
            match block {
                Block::Text { text } if !text.trim().is_empty() => texts.push(text),
                Block::ToolUse { id, name, input } => {
                    show_text(step, &mut texts).await?;
                    let route = prefix.routes.get(&name);
                    self.record_call(step, route, id, name, input).await?;
                    calls += 1;
                }
                _ => {}
            }
        }
        show_text(step, &mut texts).await?;
        Ok(calls)
    }

    async fn record_call(
        &self,
        step: &mut Step,
        route: Option<&Route>,
        provider_call_id: String,
        name: String,
        input: serde_json::Value,
    ) -> Flow<()> {
        let refusal = if route.is_none() {
            Some(format!("There is no tool '{}'.", cut_bytes(&name, 100)))
        } else {
            unreadable_text(&input)
                .map(|_| "The call was not carried out: its input is not a JSON object.".to_owned())
        };
        let kind = match route {
            Some(Route::Mcp { .. }) => CallKind::Mcp,
            Some(Route::Platform) => CallKind::Platform,
            Some(Route::Integration) => CallKind::Integration,
            Some(Route::BuiltIn { .. }) | None => CallKind::BuiltIn,
        };
        let (mcp_server, mcp_server_url, name) = match route {
            Some(Route::Mcp {
                server, url, tool, ..
            }) => (Some(server.clone()), Some(url.clone()), tool.clone()),
            _ => (None, None, name),
        };
        let needs_approval = refusal.is_none() && route.is_some_and(Route::asks);
        let call = ToolCall {
            id: new_id(Kind::Event),
            agent_id: self.id.clone(),
            provider_call_id,
            kind,
            mcp_server,
            mcp_server_url,
            name,
            input,
            status: if needs_approval {
                CallStatus::NeedsApproval
            } else {
                CallStatus::Pending
            },
            result: Vec::new(),
            notes: Vec::new(),
            is_error: false,
            answered: false,
        };
        step.new_call(&call).await?;
        if let Some(text) = refusal {
            step.finish_call(&call.id, Outcome::error(text)).await?;
        }
        Ok(())
    }
}

/// Adds a request to what the crew used.
pub(crate) async fn book(
    step: &mut Step,
    model: &str,
    usage: Usage,
    duration: Duration,
) -> Flow<()> {
    step.book(model, &usage).await?;
    step.event(&EventBody::ModelRequest {
        model: model.to_owned(),
        usage,
        duration_ms: i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
    })
    .await?;
    Ok(())
}

/// What a request used up to its interruption: the conversation so far from the provider's cache, the newest message,
/// and the text that had arrived.
pub(crate) fn estimate(request: &ModelRequest, context_tokens: i64, written: usize) -> Usage {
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

async fn show_text(step: &mut Step, texts: &mut Vec<String>) -> Flow<()> {
    if !texts.is_empty() {
        let text = std::mem::take(texts).join("\n\n");
        step.event(&EventBody::AgentText { text }).await?;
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

/// How many answers in a row were cut off, counted from the end.
pub(crate) fn cut_offs(messages: &[Message]) -> usize {
    messages
        .iter()
        .rev()
        .filter(|message| message.role == Role::User)
        .take_while(|message| message.text() == CUT_OFF)
        .count()
}

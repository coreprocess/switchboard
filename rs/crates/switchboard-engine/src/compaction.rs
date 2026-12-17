//! Replacing a conversation that grew too long by a summary its own model writes.

use switchboard_core::{
    content::{Block, ContentBlock, Message, Role},
    event::{EventBody, StopReason},
    model::{ModelInfo, ModelRequest, ModelResponse},
};
use switchboard_db::run::Thread;
use tokio_util::sync::CancellationToken;

use crate::{
    model_call::{Asked, Reply},
    run::{Flow, Run},
    transcript::{is_spoken, render, storable},
};

/// Beyond this a conversation is summarised even when the model could take more: every further request pays for all
/// of it, and models lose track in very long conversations.
const LARGEST_CONTEXT: i64 = 250_000;

/// Roughly what a token takes in bytes, on the safe side.
const BYTES_PER_TOKEN: i64 = 3;

const INSTRUCTION: &str = "[switchboard:compaction] This conversation is getting too long and will be replaced by a \
summary that you write now. You will go on working with nothing but that summary, your instructions and the files in \
your sandbox. Don't call tools. Write down:

1. The task: what was asked, by whom, with every requirement and limit that still applies, word for word where the \
wording matters.
2. What has been done, and with which results. Name files, IDs, numbers and links exactly.
3. What you found out, including what did not work and why.
4. The state right now: what is in progress, what waits for someone, which tool calls had effects outside.
5. The next steps.

Leave out what no longer matters. Write only the summary.";

const INTRODUCTION: &str = "[switchboard:summary] The earlier part of this session became too long. This is your own \
summary of it; go on from here without mentioning it.";

/// The size from which a conversation is summarised.
pub(crate) fn limit(model: &ModelInfo) -> i64 {
    (model.context_window / 10 * 7).min(LARGEST_CONTEXT)
}

impl Run {
    pub async fn compact(
        &self,
        thread: &mut Thread,
        model: &ModelInfo,
        messages: Vec<Message>,
        interrupt: &CancellationToken,
    ) -> Flow<Asked> {
        tracing::info!(
            session = %self.session.id,
            tokens = thread.context_tokens,
            "summarising the conversation"
        );
        let prefix = self.prefix(thread).await?;
        // the same request with one more message finds the conversation in the provider's cache
        let mut whole = messages.clone();
        whole.push(Message::user([ContentBlock::text(INSTRUCTION)]));
        let request = self.request(thread, model, &prefix, whole).await?;
        let mut reply = self.respond(thread, request, interrupt, false).await?;
        if !matches!(&reply, Reply::Answer(response, _) if summary_of(response).is_some())
            && !matches!(reply, Reply::Interrupted | Reply::Failed)
        {
            let request = excerpt_request(thread, model, &messages);
            reply = self.respond(thread, request, interrupt, false).await?;
        }
        let (response, duration) = match reply {
            Reply::Answer(response, duration) => (response, duration),
            Reply::Interrupted => return Ok(Asked::Stop(StopReason::EndTurn)),
            Reply::TooLong | Reply::Stale | Reply::Failed => {
                return Ok(Asked::Stop(StopReason::RetriesExhausted));
            }
        };
        let Some(summary) = summary_of(&response) else {
            return Ok(Asked::Stop(StopReason::RetriesExhausted));
        };

        let mut step = self.step().await?;
        step.add_usage(&response.usage).await?;
        step.event(
            thread,
            &EventBody::ModelRequestEnd {
                model: model.id.clone(),
                usage: response.usage,
                duration_ms: i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
            },
        )
        .await?;
        step.restart_transcript(thread, &[beginning(&storable(summary), messages.last())])
            .await?;
        step.event(thread, &EventBody::AgentThreadContextCompacted {})
            .await?;
        step.commit().await?;
        Ok(Asked::GoOn)
    }
}

/// The text of an answer that is a summary and nothing else.
fn summary_of(response: &ModelResponse) -> Option<String> {
    let calls_tools = response
        .content
        .iter()
        .any(|block| matches!(block, Block::ToolUse { .. }));
    let message = Message {
        role: Role::Assistant,
        content: response.content.clone(),
    };
    let text = message.text();
    (!calls_tools && !text.trim().is_empty()).then_some(text)
}

/// Asks for the summary with the conversation as a text that surely fits; for conversations the model does not take
/// any more as they are.
fn excerpt_request(thread: &Thread, model: &ModelInfo, messages: &[Message]) -> ModelRequest {
    let bytes = limit(model) / 2 * BYTES_PER_TOKEN;
    let conversation = render(messages, usize::try_from(bytes).unwrap_or(usize::MAX));
    let text = format!("<conversation>\n{conversation}\n</conversation>\n\n{INSTRUCTION}");
    ModelRequest {
        model: model.id.clone(),
        system: thread.agent.system.clone().unwrap_or_default(),
        tools: Vec::new(),
        messages: vec![Message::user([ContentBlock::text(text)])],
        effort: thread.agent.model.effort,
        max_output_tokens: model.max_output_tokens.min(32_000),
        cache_key: format!("{}-summary", thread.id),
    }
}

/// The message the conversation goes on with. What a person said last is kept as it was: nobody has answered it yet.
fn beginning(summary: &str, last: Option<&Message>) -> Message {
    let mut message = Message::user([ContentBlock::text(format!("{INTRODUCTION}\n\n{summary}"))]);
    if let Some(last) = last.filter(|message| is_spoken(message)) {
        message.content.push(Block::Text {
            text: "[switchboard:summary] The latest message, not answered yet:".to_owned(),
        });
        message.content.extend(last.content.iter().cloned());
    }
    message
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unanswered_message_survives_the_summary() {
        let question = Message::user([ContentBlock::text("And tomorrow?")]);
        let kept = beginning("All fine today.", Some(&question));
        assert!(kept.text().contains("All fine today."));
        assert!(kept.text().ends_with("And tomorrow?"));

        let results = Message {
            role: Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: "1".into(),
                content: vec![ContentBlock::text("rows")],
                is_error: false,
            }],
        };
        assert_eq!(beginning("All fine.", Some(&results)).content.len(), 1);
    }
}

//! Replacing a conversation that grew too long by a summary its own model writes.

use switchboard_core::{
    content::{Block, ContentBlock, Message, Role},
    event::EventBody,
    model::{ModelInfo, ModelRequest, ModelResponse, ModelStop},
};
use tokio_util::sync::CancellationToken;

use crate::{
    crew::Member,
    flow::Flow,
    model_call::{Asked, Reply, Request, failed},
    record::book,
    transcript::{render, storable},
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
4. The state right now: what is in progress (tool calls that still run and subagents that work, with \
their IDs), what waits for someone, which tool calls had effects outside.
5. The next steps.

Leave out what no longer matters. Write only the summary.";

const INTRODUCTION: &str = "[switchboard:summary] The earlier part of this conversation became too long. This is your \
own summary of it; go on from here without mentioning it.";

const NOT_SUMMARISED: &str = "The conversation got too long, and the model wrote no summary of it.";

/// The size from which a conversation is summarised.
pub(crate) fn limit(model: &ModelInfo) -> i64 {
    (model.context_window / 10 * 7).min(LARGEST_CONTEXT)
}

impl Member {
    pub async fn compact(
        &self,
        ask: &Request<'_>,
        messages: Vec<Message>,
        stop: &CancellationToken,
    ) -> Flow<Asked> {
        tracing::info!(
            agent = %self.id,
            tokens = ask.worker.context_tokens,
            "summarising the conversation"
        );
        // the same request with one more message finds the conversation in the provider's cache
        let mut whole = messages.clone();
        whole.push(Message::user([ContentBlock::text(INSTRUCTION)]));
        let request = self.request(ask, whole).await?;
        let mut written = self.summary(ask, request, stop).await?;
        if matches!(written, Summary::Unusable) {
            let request = self.excerpt_request(ask, &messages);
            written = self.summary(ask, request, stop).await?;
        }
        let summary = match written {
            Summary::Text(summary) => summary,
            Summary::Instead(asked) => return Ok(asked),
            Summary::Unusable => return Ok(failed(NOT_SUMMARISED)),
        };

        let mut step = self.step().await?;
        step.restart_transcript(&[beginning(&storable(summary), messages.last())])
            .await?;
        step.set_prefix(ask.prefix).await?;
        step.event(&EventBody::ContextCompacted {}).await?;
        step.commit().await?;
        Ok(Asked::GoOn)
    }

    /// Asks for a summary. What the request cost counts, whether its answer is of use or not.
    async fn summary(
        &self,
        ask: &Request<'_>,
        request: ModelRequest,
        stop: &CancellationToken,
    ) -> Flow<Summary> {
        let model = request.model.clone();
        let reply = self.respond(ask.worker, request, stop, false).await?;
        Ok(match reply {
            Reply::Answer(response, duration) => {
                let mut step = self.step().await?;
                book(&mut step, &model, response.usage, duration).await?;
                step.commit().await?;
                summary_of(&response).map_or(Summary::Unusable, Summary::Text)
            }
            Reply::TooLong | Reply::Stale | Reply::Unshowable(_) => Summary::Unusable,
            Reply::Stopped => Summary::Instead(Asked::GoOn),
            Reply::Blocked(block) => Summary::Instead(Asked::Blocked(block)),
            Reply::Failed(reason) => Summary::Instead(failed(reason)),
        })
    }

    /// Asks for the summary with the conversation as a text that surely fits; for conversations the model does not
    /// take any more as they are.
    fn excerpt_request(&self, ask: &Request<'_>, messages: &[Message]) -> ModelRequest {
        let model = &ask.basis.model;
        let bytes = limit(model) / 2 * BYTES_PER_TOKEN;
        let conversation = render(messages, usize::try_from(bytes).unwrap_or(usize::MAX));
        let text = format!("<conversation>\n{conversation}\n</conversation>\n\n{INSTRUCTION}");
        ModelRequest {
            model: model.id.clone(),
            system: ask.basis.setup.system.clone().unwrap_or_default(),
            tools: Vec::new(),
            messages: vec![Message::user([ContentBlock::text(text)])],
            effort: ask.basis.setup.model.effort,
            max_output_tokens: model.max_output_tokens.min(32_000),
            cache_key: format!("{}-summary", self.id),
        }
    }
}

enum Summary {
    Text(String),
    /// There was an answer without a summary, or the conversation was too long for the request.
    Unusable,
    /// There is none, and this follows from it.
    Instead(Asked),
}

/// The text of an answer that is a complete summary and nothing else.
fn summary_of(response: &ModelResponse) -> Option<String> {
    let message = Message {
        role: Role::Assistant,
        content: response.content.clone(),
    };
    let text = message.text();
    (response.stop == ModelStop::EndTurn && !text.trim().is_empty()).then_some(text)
}

/// The message the conversation goes on with. What was said last is kept as it was: nobody has answered it yet.
fn beginning(summary: &str, last: Option<&Message>) -> Message {
    let mut message = Message::user([ContentBlock::text(format!("{INTRODUCTION}\n\n{summary}"))]);
    let Some(last) = last.filter(|message| message.role == Role::User) else {
        return message;
    };
    // results of tools need the calls before them, which are gone
    let said: Vec<Block> = last
        .content
        .iter()
        .filter(|block| !matches!(block, Block::ToolResult { .. }))
        .cloned()
        .collect();
    if !said.is_empty() {
        message.content.push(Block::Text {
            text: "[switchboard:summary] What came last and is not answered yet:".to_owned(),
        });
        message.content.extend(said);
    }
    message
}

#[cfg(test)]
mod tests {
    use switchboard_core::usage::Usage;

    use super::*;

    #[test]
    fn only_a_complete_answer_is_a_summary() {
        let answer = |stop| ModelResponse {
            content: vec![Block::Text {
                text: "The task: ".into(),
            }],
            thinking_summary: None,
            stop,
            usage: Usage::default(),
        };
        let refusal = ModelStop::Refusal { explanation: None };
        for stop in [ModelStop::MaxTokens, ModelStop::ToolUse, refusal] {
            assert_eq!(summary_of(&answer(stop)), None);
        }
        assert!(summary_of(&answer(ModelStop::EndTurn)).is_some());
    }

    #[test]
    fn an_unanswered_message_survives_the_summary() {
        let results = Message {
            role: Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: "1".into(),
                content: vec![ContentBlock::text("rows")],
                is_error: false,
            }],
        };
        assert_eq!(beginning("All fine.", Some(&results)).content.len(), 1);

        let mut question = results;
        question.content.push(Block::Text {
            text: "And tomorrow?".into(),
        });
        let kept = beginning("All fine today.", Some(&question));
        assert!(kept.text().contains("All fine today."));
        assert!(kept.text().ends_with("And tomorrow?"));
        assert_eq!(kept.content.len(), 3);
    }
}

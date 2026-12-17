//! The advisor: another model that reads the conversation and gives an opinion.

use serde_json::json;
use switchboard_core::{
    content::{ContentBlock, Message, Role},
    event::EventBody,
    model::{ModelRequest, ModelStop, ToolSpec},
};
use switchboard_db::run::{Thread, ToolCall};
use tokio_util::sync::CancellationToken;

use crate::{
    calls::CallEnd,
    model_call::Reply,
    run::{Flow, Run},
    transcript::render,
};

const MAX_OUTPUT_TOKENS: i64 = 16_000;
/// Bytes of the conversation per token of the advisor's context window that are used for it.
const BYTES_PER_TOKEN: i64 = 2;
const MAX_CONVERSATION_BYTES: i64 = 1_000_000;

const INSTRUCTIONS: &str = "You advise an AI agent that works on a task. You see its instructions and the \
conversation so far, including its tool calls and their results; you can't call tools yourself. Say what you would \
do: the approach, what the agent overlooks, mistakes you see, and what to check before it goes on. Be concrete and \
brief, and say so if the agent is on the right way.";

pub(crate) fn spec() -> ToolSpec {
    ToolSpec {
        name: "consult_advisor".to_owned(),
        description: "Asks a stronger model for advice. It sees your instructions and this whole conversation, so you \
                      don't have to repeat anything. Ask before you commit to an approach that is hard to undo, when \
                      you are stuck or errors keep coming back, and before you declare a difficult task done. Take \
                      the advice seriously, but check it against what you have seen yourself."
            .to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "question": {
                    "type": "string",
                    "description": "What you want advice on; leave it out for a general opinion.",
                },
            },
            "additionalProperties": false,
        }),
    }
}

impl Run {
    pub async fn consult_advisor(
        &self,
        thread: &Thread,
        call: &ToolCall,
        interrupt: &CancellationToken,
    ) -> Flow<CallEnd> {
        let Some(config) = &thread.agent.advisor else {
            return Ok(CallEnd::error("This agent has no advisor."));
        };
        let model = match self.engine.deployed_model(config).await {
            Ok(model) => model,
            Err(error) => {
                return Ok(CallEnd::error(format!(
                    "The advisor is not available: {error}"
                )));
            }
        };
        let mut messages = self.engine.db.transcript(&thread.id).await?;
        // the latest answer is the one that asks for advice
        let asks = messages
            .pop_if(|message| message.role == Role::Assistant)
            .map(|message| message.text())
            .unwrap_or_default();
        let question = call.input.get("question").and_then(|value| value.as_str());
        let bytes = (model.context_window * BYTES_PER_TOKEN).min(MAX_CONVERSATION_BYTES);
        let text = format!(
            "<instructions>\n{}\n</instructions>\n\n<conversation>\n{}{asks}\n</conversation>\n\n{}",
            thread.agent.system.as_deref().unwrap_or_default(),
            render(&messages, usize::try_from(bytes).unwrap_or(usize::MAX)),
            question.unwrap_or("What do you advise?"),
        );
        let request = ModelRequest {
            model: model.id.clone(),
            system: INSTRUCTIONS.to_owned(),
            tools: Vec::new(),
            messages: vec![Message::user([ContentBlock::text(text)])],
            effort: config.effort,
            max_output_tokens: model.max_output_tokens.min(MAX_OUTPUT_TOKENS),
            cache_key: format!("{}-advisor", thread.id),
        };
        let (response, duration) = match self.respond(thread, request, interrupt, false).await? {
            Reply::Answer(response, duration) => (response, duration),
            Reply::Interrupted => return Ok(CallEnd::error("The user interrupted the advisor.")),
            Reply::TooLong | Reply::Stale | Reply::Unshowable(_) | Reply::Failed => {
                return Ok(CallEnd::error("The advisor could not be reached."));
            }
        };
        let mut step = self.step().await?;
        step.add_usage(&response.usage).await?;
        step.event(
            thread,
            &EventBody::ModelRequestEnd {
                model: model.id,
                usage: response.usage,
                duration_ms: i64::try_from(duration.as_millis()).unwrap_or(i64::MAX),
            },
        )
        .await?;
        step.commit().await?;
        let advice = Message {
            role: Role::Assistant,
            content: response.content,
        }
        .text();
        Ok(match response.stop {
            ModelStop::Refusal { .. } => CallEnd::error("The advisor declined to answer."),
            _ if advice.trim().is_empty() => CallEnd::error("The advisor had nothing to say."),
            _ => CallEnd::text(advice),
        })
    }
}

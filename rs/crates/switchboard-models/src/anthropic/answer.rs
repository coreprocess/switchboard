//! Answers of the Messages API.

use serde_json::{Map, Value, json};
use switchboard_core::{
    content::Block,
    model::{ModelError, ModelResponse, ModelStop, Provider, TextSink},
    tool_input,
    usage::Usage,
};

use crate::{
    answer::{Answer, join_summary},
    failure::ProviderError,
};

/// A content block while it arrives.
struct Part {
    /// The block as the stream began it, with texts and signatures added to it.
    block: Map<String, Value>,
    /// The JSON text of a tool call's input, which is readable only as a whole.
    input: String,
    is_complete: bool,
}

pub struct ClaudeAnswer {
    model: String,
    /// The API sends blocks one after another, each with its index.
    parts: Vec<Part>,
    usage: Usage,
    stop_reason: Option<String>,
    explanation: Option<String>,
}

impl ClaudeAnswer {
    pub fn new(model: String) -> Self {
        Self {
            model,
            parts: Vec::new(),
            usage: Usage::default(),
            stop_reason: None,
            explanation: None,
        }
    }

    fn add_delta(&mut self, delta: &Value, sink: &dyn TextSink) -> Result<(), ModelError> {
        let part = self
            .parts
            .last_mut()
            .ok_or_else(|| ModelError::Failed("content before its block began".into()))?;
        let text = |key: &str| delta[key].as_str().unwrap_or_default();
        match delta["type"].as_str() {
            Some("text_delta") => {
                sink.text(text("text"));
                append(&mut part.block, "text", text("text"));
            }
            Some("thinking_delta") => append(&mut part.block, "thinking", text("thinking")),
            Some("signature_delta") => append(&mut part.block, "signature", text("signature")),
            Some("input_json_delta") => part.input.push_str(text("partial_json")),
            _ => {}
        }
        Ok(())
    }

    /// Counts are totals; the last event repeats those of the first one, sometimes corrected.
    fn set_usage(&mut self, usage: &Value) {
        let set = |count: &mut i64, key: &str| {
            if let Some(tokens) = usage[key].as_i64() {
                *count = tokens;
            }
        };
        set(&mut self.usage.input_tokens, "input_tokens");
        set(
            &mut self.usage.cache_read_input_tokens,
            "cache_read_input_tokens",
        );
        set(
            &mut self.usage.cache_creation_input_tokens,
            "cache_creation_input_tokens",
        );
        set(&mut self.usage.output_tokens, "output_tokens");
    }

    fn stop(&self) -> ModelStop {
        match self.stop_reason.as_deref() {
            Some("tool_use") => ModelStop::ToolUse,
            // A full context window cuts the answer like the limit does; the next request then fails as too long.
            Some("max_tokens" | "model_context_window_exceeded") => ModelStop::MaxTokens,
            Some("refusal") => ModelStop::Refusal {
                explanation: self.explanation.clone(),
            },
            // `pause_turn` only concerns tools that run at the provider, which Switchboard does not use.
            _ => ModelStop::EndTurn,
        }
    }
}

fn append(block: &mut Map<String, Value>, key: &str, delta: &str) {
    if let Some(Value::String(text)) = block.get_mut(key) {
        text.push_str(delta);
    } else {
        block.insert(key.into(), json!(delta));
    }
}

/// The finished block. Blocks the limit cut off are left out, except texts: an unfinished tool call must not run, and
/// the API does not take back thinking without its signature.
fn finish(part: Part, model: &str) -> Option<Block> {
    let Part {
        block,
        input,
        is_complete,
    } = part;
    let text = |key: &str| {
        let text = block.get(key).and_then(Value::as_str);
        text.unwrap_or_default().to_owned()
    };
    match block.get("type").and_then(Value::as_str) {
        Some("text") => Some(text("text"))
            .filter(|text| !text.is_empty())
            .map(|text| Block::Text { text }),
        Some("tool_use") if is_complete => Some(Block::ToolUse {
            id: text("id"),
            name: text("name"),
            input: tool_input::parse(&input),
        }),
        Some("thinking" | "redacted_thinking") if is_complete => Some(Block::Opaque {
            provider: Provider::Anthropic,
            model: model.to_owned(),
            data: Value::Object(block),
        }),
        _ => None,
    }
}

impl Answer for ClaudeAnswer {
    fn take(&mut self, event: &Value, sink: &dyn TextSink) -> Result<bool, ModelError> {
        match event["type"].as_str() {
            Some("message_start") => self.set_usage(&event["message"]["usage"]),
            Some("content_block_start") => self.parts.push(Part {
                block: event["content_block"]
                    .as_object()
                    .cloned()
                    .unwrap_or_default(),
                input: String::new(),
                is_complete: false,
            }),
            Some("content_block_delta") => self.add_delta(&event["delta"], sink)?,
            Some("content_block_stop") => {
                if let Some(part) = self.parts.last_mut() {
                    part.is_complete = true;
                }
            }
            Some("message_delta") => {
                self.set_usage(&event["usage"]);
                let delta = &event["delta"];
                self.stop_reason = delta["stop_reason"].as_str().map(str::to_owned);
                self.explanation = delta["stop_details"]["explanation"]
                    .as_str()
                    .map(str::to_owned);
            }
            Some("message_stop") => return Ok(true),
            Some("error") => return Err(ProviderError::from_json(event).into_model_error()),
            _ => {}
        }
        Ok(false)
    }

    fn finish(self) -> ModelResponse {
        let stop = self.stop();
        let summary: Vec<String> = self
            .parts
            .iter()
            .filter_map(|part| part.block.get("thinking")?.as_str().map(str::to_owned))
            .collect();
        ModelResponse {
            thinking_summary: join_summary(&summary),
            content: self
                .parts
                .into_iter()
                .filter_map(|part| finish(part, &self.model))
                .collect(),
            stop,
            usage: self.usage,
        }
    }
}

#[cfg(test)]
mod tests {
    use switchboard_core::{
        content::{ContentBlock, Message, Role},
        sse::Parser,
    };

    use super::*;
    use crate::{
        anthropic::request,
        testing::{self, Collected},
    };

    const MODEL: &str = "claude-opus-5-5";

    fn read(stream: &str) -> (Result<ModelResponse, ModelError>, String) {
        let sink = Collected::default();
        let mut answer = ClaudeAnswer::new(MODEL.into());
        for data in Parser::default().push(stream.as_bytes()) {
            let event = serde_json::from_str(&data).expect("json");
            match answer.take(&event, &sink) {
                Ok(true) => return (Ok(answer.finish()), sink.text()),
                Ok(false) => {}
                Err(error) => return (Err(error), sink.text()),
            }
        }
        panic!("the stream has no end");
    }

    fn events(events: &[Value]) -> String {
        events
            .iter()
            .map(|event| format!("data: {event}\n\n"))
            .collect()
    }

    #[test]
    fn a_plain_answer() {
        let (response, streamed) = read(include_str!("../../tests/fixtures/claude_text.sse"));
        let response = response.expect("an answer");
        assert_eq!(response.content, [Block::Text { text: streamed }]);
        assert_eq!(response.stop, ModelStop::EndTurn);
        assert_eq!(response.thinking_summary, None);
        assert!(response.usage.input_tokens > 0 && response.usage.output_tokens > 0);
    }

    #[test]
    fn reasoning_text_and_parallel_calls_go_back_as_they_came() {
        let (response, streamed) = read(include_str!("../../tests/fixtures/claude_tools.sse"));
        let response = response.expect("an answer");
        assert_eq!(response.stop, ModelStop::ToolUse);
        let [
            Block::Opaque { data, .. },
            Block::Text { text },
            Block::ToolUse { id, input, .. },
            Block::ToolUse { .. },
        ] = response.content.as_slice()
        else {
            panic!("other blocks: {:?}", response.content);
        };
        assert_eq!(*text, streamed);
        assert_eq!(
            (id.as_str(), input),
            ("toolu_01", &json!({"expr": "4766 % 7"}))
        );
        assert!(
            data["signature"]
                .as_str()
                .is_some_and(|text| !text.is_empty())
        );
        let summary = response.thinking_summary.as_deref().expect("a summary");
        assert_eq!(summary, data["thinking"].as_str().expect("text").trim());

        let conversation = vec![
            Message::user([ContentBlock::text("Which code?")]),
            Message {
                role: Role::Assistant,
                content: response.content.clone(),
            },
        ];
        let info = testing::model(Provider::Anthropic, MODEL);
        let body = request::body(&testing::request(conversation), &info).expect("a body");
        let replayed = &body["messages"][1]["content"];
        assert_eq!(&replayed[0], data);
        assert_eq!(replayed[1]["text"], json!(text));
        assert_eq!(
            replayed[2],
            json!({"type": "tool_use", "id": "toolu_01", "name": "calc", "input": {"expr": "4766 % 7"}})
        );
    }

    #[test]
    fn a_call_cut_by_the_limit_is_left_out() {
        let (response, _) = read(include_str!("../../tests/fixtures/claude_cut.sse"));
        let response = response.expect("an answer");
        assert_eq!(response.stop, ModelStop::MaxTokens);
        assert!(response.content.is_empty());
        assert_eq!(response.usage.output_tokens, 60);
    }

    #[test]
    fn a_refusal_with_cached_input() {
        let stream = events(&[
            json!({"type": "message_start", "message": {"usage": {
                "input_tokens": 5, "cache_read_input_tokens": 700, "cache_creation_input_tokens": 30,
                "output_tokens": 1}}}),
            json!({"type": "message_delta", "usage": {"output_tokens": 9}, "delta": {
                "stop_reason": "refusal",
                "stop_details": {"type": "refusal", "category": "cyber", "explanation": "Not this."}}}),
            json!({"type": "message_stop"}),
        ]);
        let response = read(&stream).0.expect("an answer");
        let explanation = Some("Not this.".to_owned());
        assert_eq!(response.stop, ModelStop::Refusal { explanation });
        let usage = response.usage;
        assert_eq!(
            (
                usage.input_tokens,
                usage.cache_read_input_tokens,
                usage.cache_creation_input_tokens,
                usage.output_tokens
            ),
            (5, 700, 30, 9)
        );
    }

    #[test]
    fn redacted_thinking_and_unreadable_input() {
        let start = |block: Value| json!({"type": "content_block_start", "index": 0, "content_block": block});
        let stop = json!({"type": "content_block_stop", "index": 0});
        let redacted = json!({"type": "redacted_thinking", "data": "invented"});
        let stream = events(&[
            start(redacted.clone()),
            stop.clone(),
            start(json!({"type": "tool_use", "id": "a", "name": "calc", "input": {}})),
            json!({"type": "content_block_delta", "delta": {"type": "input_json_delta", "partial_json": "{\"a"}}),
            stop,
            json!({"type": "message_delta", "delta": {"stop_reason": "tool_use"}, "usage": {}}),
            json!({"type": "message_stop"}),
        ]);
        let response = read(&stream).0.expect("an answer");
        assert_eq!(response.thinking_summary, None);
        let [Block::Opaque { data, .. }, Block::ToolUse { input, .. }] =
            response.content.as_slice()
        else {
            panic!("other blocks: {:?}", response.content);
        };
        assert_eq!(*data, redacted);
        assert_eq!(tool_input::unreadable_text(input), Some("{\"a"));
    }

    #[test]
    fn an_error_in_the_stream() {
        let stream = events(&[
            json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}}),
        ]);
        assert_eq!(read(&stream).0, Err(ModelError::Overloaded));
        let stream = events(&[
            json!({"type": "error", "error": {"type": "rate_limit_error", "message": "Slower."}}),
        ]);
        let limit = ModelError::RateLimited {
            retry_after: None,
            code: "rate_limit_error".into(),
            message: "Slower.".into(),
        };
        assert_eq!(read(&stream).0, Err(limit));
    }
}

//! Answers of the Responses API.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use switchboard_core::{
    content::Block,
    model::{ModelError, ModelResponse, ModelStop, Provider, TextSink},
    tool_input,
    usage::Usage,
};

use super::recognise;
use crate::{
    answer::{Answer, join_summary},
    failure::ProviderError,
};

/// The key of an opaque block that holds the `phase` of the text after it. The model marks its messages as
/// commentary or final answer this way and works worse when the mark is missing later.
pub const PHASE: &str = "phase_of_next_text";

pub struct OpenAiAnswer {
    model: String,
    /// The finished items by their place in the answer.
    items: BTreeMap<u64, Value>,
    /// The final state of the response, without its items.
    response: Value,
}

impl OpenAiAnswer {
    pub fn new(model: String) -> Self {
        Self {
            model,
            items: BTreeMap::new(),
            response: Value::Null,
        }
    }

    fn opaque(&self, data: Value) -> Block {
        Block::Opaque {
            provider: Provider::Openai,
            model: self.model.clone(),
            data,
        }
    }

    fn blocks(&self, item: &Value) -> Vec<Block> {
        let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
        match item["type"].as_str() {
            Some("reasoning") => vec![self.opaque(item.clone())],
            // A call cut off by the limit must not run.
            Some("function_call") if item["status"] == "incomplete" => Vec::new(),
            Some("function_call") => vec![Block::ToolUse {
                id: text("call_id"),
                name: text("name"),
                input: tool_input::parse(&text("arguments")),
            }],
            Some("message") => {
                let text = parts(item, "output_text", "text").concat();
                if text.is_empty() {
                    return Vec::new();
                }
                let phase = item["phase"].as_str();
                phase
                    .map(|phase| self.opaque(json!({ PHASE: phase })))
                    .into_iter()
                    .chain([Block::Text { text }])
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    fn stop(&self, content: &[Block]) -> ModelStop {
        let refusals: Vec<String> = self
            .items
            .values()
            .flat_map(|item| parts(item, "refusal", "refusal"))
            .collect();
        if !refusals.is_empty() {
            return ModelStop::Refusal {
                explanation: Some(refusals.join("\n\n")),
            };
        }
        match self.response["incomplete_details"]["reason"].as_str() {
            Some("content_filter") => ModelStop::Refusal {
                explanation: Some("The content filter stopped the answer.".into()),
            },
            Some(_) => ModelStop::MaxTokens,
            None if content
                .iter()
                .any(|block| matches!(block, Block::ToolUse { .. })) =>
            {
                ModelStop::ToolUse
            }
            None => ModelStop::EndTurn,
        }
    }
}

/// The texts of an item's content parts of one type.
fn parts(item: &Value, kind: &str, key: &str) -> Vec<String> {
    let content = item["content"].as_array().map(Vec::as_slice);
    content
        .unwrap_or_default()
        .iter()
        .filter(|part| part["type"] == kind)
        .filter_map(|part| part[key].as_str().map(str::to_owned))
        .collect()
}

/// The API counts cached tokens as a part of the input; [`Usage`] keeps the three apart.
fn usage(usage: &Value) -> Usage {
    let count = |value: &Value| value.as_i64().unwrap_or_default();
    let details = &usage["input_tokens_details"];
    let read = count(&details["cached_tokens"]);
    let written = count(&details["cache_write_tokens"]);
    Usage {
        input_tokens: (count(&usage["input_tokens"]) - read - written).max(0),
        cache_read_input_tokens: read,
        cache_creation_input_tokens: written,
        output_tokens: count(&usage["output_tokens"]),
        ..Usage::default()
    }
}

impl Answer for OpenAiAnswer {
    fn take(&mut self, event: &Value, sink: &dyn TextSink) -> Result<bool, ModelError> {
        match event["type"].as_str() {
            Some("response.output_text.delta" | "response.refusal.delta") => {
                sink.text(event["delta"].as_str().unwrap_or_default());
            }
            Some("response.output_item.done") => {
                let place = event["output_index"].as_u64().unwrap_or_default();
                self.items.insert(place, event["item"].clone());
            }
            Some("response.completed" | "response.incomplete") => {
                self.response = event["response"].clone();
                return Ok(true);
            }
            // Azure accepts a streaming request before it checks the rate limit, and reports that here as well.
            Some("response.failed") => return Err(failure(&event["response"])),
            Some("error") => return Err(failure(event)),
            _ => {}
        }
        Ok(false)
    }

    fn finish(self) -> ModelResponse {
        let content: Vec<Block> = self
            .items
            .values()
            .flat_map(|item| self.blocks(item))
            .collect();
        let summary: Vec<String> = self
            .items
            .values()
            .filter_map(|item| item["summary"].as_array())
            .flatten()
            .filter_map(|part| part["text"].as_str().map(str::to_owned))
            .collect();
        ModelResponse {
            stop: self.stop(&content),
            content,
            thinking_summary: join_summary(&summary),
            usage: usage(&self.response["usage"]),
        }
    }
}

fn failure(holder: &Value) -> ModelError {
    let error = ProviderError::from_json(holder);
    recognise(&error).unwrap_or_else(|| error.into_model_error())
}

#[cfg(test)]
mod tests {
    use switchboard_core::{
        content::{ContentBlock, Message, Role},
        sse::Parser,
    };

    use super::*;
    use crate::{
        openai::request,
        testing::{self, Collected},
    };

    const MODEL: &str = "gpt-6-sol";

    fn read(stream: &str) -> (Result<ModelResponse, ModelError>, String) {
        let sink = Collected::default();
        let mut answer = OpenAiAnswer::new(MODEL.into());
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

    fn done(place: u64, item: Value) -> Value {
        json!({"type": "response.output_item.done", "output_index": place, "item": item})
    }

    fn completed() -> Value {
        json!({"type": "response.completed", "response": {"status": "completed", "usage": {}}})
    }

    #[test]
    fn a_plain_answer_with_a_reasoning_summary() {
        let (response, streamed) = read(include_str!("../../tests/fixtures/openai_text.sse"));
        let response = response.expect("an answer");
        assert_eq!(
            response.content.last(),
            Some(&Block::Text { text: streamed })
        );
        assert_eq!(response.stop, ModelStop::EndTurn);
        let summary = response.thinking_summary.expect("a summary");
        assert!(summary.starts_with("**Choosing trees**"));
        assert_eq!(response.usage.input_tokens, 27);
        assert_eq!(response.usage.output_tokens, 22);
    }

    #[test]
    fn reasoning_text_and_parallel_calls_go_back_as_they_came() {
        let (response, streamed) = read(include_str!("../../tests/fixtures/openai_tools.sse"));
        let response = response.expect("an answer");
        assert_eq!(response.stop, ModelStop::ToolUse);
        let conversation = vec![
            Message::user([ContentBlock::text("Which code?")]),
            Message {
                role: Role::Assistant,
                content: response.content,
            },
        ];
        let info = testing::model(Provider::Openai, MODEL);
        let body = request::body(&testing::request(conversation), &info).expect("a body");
        let items = body["input"].as_array().expect("items");
        assert_eq!(
            items[1..],
            [
                json!({"id": "rs_01", "type": "reasoning", "content": [],
                       "encrypted_content": "invented-reasoning-2", "summary": []}),
                json!({"type": "message", "role": "assistant", "phase": "commentary",
                       "content": [{"type": "output_text", "text": streamed}]}),
                json!({"type": "function_call", "call_id": "call_01", "name": "calc",
                       "arguments": "{\"expr\":\"4766 % 7\"}"}),
                json!({"type": "function_call", "call_id": "call_02", "name": "calc",
                       "arguments": "{\"expr\":\"6764 % 7\"}"}),
            ]
        );
    }

    #[test]
    fn a_call_cut_by_the_limit_is_left_out() {
        let (response, _) = read(include_str!("../../tests/fixtures/openai_cut.sse"));
        let response = response.expect("an answer");
        assert_eq!(response.stop, ModelStop::MaxTokens);
        assert!(matches!(
            response.content.as_slice(),
            [Block::Opaque { .. }]
        ));
    }

    #[test]
    fn unreadable_arguments_reach_the_tools() {
        let call = json!({"type": "function_call", "status": "completed", "call_id": "call_1", "name": "calc",
                          "arguments": "{\"expr\": 1 +"});
        let response = read(&events(&[done(0, call), completed()])).0;
        let response = response.expect("an answer");
        assert_eq!(response.stop, ModelStop::ToolUse);
        let [Block::ToolUse { input, .. }] = response.content.as_slice() else {
            panic!("other blocks: {:?}", response.content);
        };
        assert_eq!(tool_input::unreadable_text(input), Some("{\"expr\": 1 +"));
    }

    #[test]
    fn refusals() {
        let item =
            json!({"type": "message", "content": [{"type": "refusal", "refusal": "Not this."}]});
        let refused = read(&events(&[done(0, item), completed()])).0;
        assert_eq!(
            refused.expect("an answer").stop,
            ModelStop::Refusal {
                explanation: Some("Not this.".into())
            }
        );
        let filtered = read(&events(&[
            json!({"type": "response.incomplete", "response": {
            "status": "incomplete", "incomplete_details": {"reason": "content_filter"}}}),
        ]));
        assert!(matches!(
            filtered.0.expect("an answer").stop,
            ModelStop::Refusal { .. }
        ));
    }

    #[test]
    fn cached_tokens_are_counted_once() {
        let usage = usage(&json!({"input_tokens": 1000, "output_tokens": 5,
            "input_tokens_details": {"cached_tokens": 700, "cache_write_tokens": 200}}));
        assert_eq!(
            (
                usage.input_tokens,
                usage.cache_read_input_tokens,
                usage.cache_creation_input_tokens
            ),
            (100, 700, 200)
        );
    }

    #[test]
    fn failures_in_the_stream() {
        let failed = |code: &str| {
            let error = json!({"type": null, "code": code, "message": "no"});
            let event = json!({"type": "response.failed", "response": {"status": "failed", "error": error}});
            read(&events(&[event])).0
        };
        assert_eq!(
            failed("rate_limit_exceeded"),
            Err(ModelError::RateLimited {
                retry_after: None,
                code: "rate_limit_exceeded".into(),
                message: "no".into(),
            })
        );
        assert_eq!(
            failed("context_length_exceeded"),
            Err(ModelError::ContextTooLong)
        );
        assert_eq!(failed("server_error"), Err(ModelError::Failed("no".into())));
        let error = json!({"type": "error", "code": "server_is_overloaded", "message": "busy"});
        assert_eq!(read(&events(&[error])).0, Err(ModelError::Overloaded));
    }
}

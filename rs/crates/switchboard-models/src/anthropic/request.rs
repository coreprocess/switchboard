//! Requests to the Messages API.
//!
//! The same conversation always gives the same bytes: the cache depends on it, and the API refuses a thinking block
//! when anything before it changed. What is left out (empty texts, reasoning of other models) therefore depends only
//! on the block itself, never on its position or on the rest of the conversation.

use serde_json::{Map, Value, json};
use switchboard_core::{
    content::{Block, ContentBlock, Message, Role, Source},
    model::{ModelError, ModelInfo, ModelRequest, Provider},
    setup::Effort,
};

/// Stands in for what a tool that failed did not say.
const SILENT_ERROR: &str = "(the tool reported an error and said nothing about it)";

pub fn body(request: &ModelRequest, info: &ModelInfo) -> Result<Value, ModelError> {
    let mut messages = messages(request, info)?;
    mark_conversation(&mut messages);

    let mut body = Map::new();
    body.insert("model".into(), json!(request.model));
    let max_tokens = request.max_output_tokens.clamp(1, info.max_output_tokens);
    body.insert("max_tokens".into(), json!(max_tokens));
    body.insert("stream".into(), json!(true));
    if thinks_adaptively(&info.model) {
        // Thinking is on for these models, or cannot be turned off; without `display` its summary stays empty.
        body.insert(
            "thinking".into(),
            json!({"type": "adaptive", "display": "summarized"}),
        );
        // Without it the model works at its own default.
        if let Some(effort) = request.effort {
            let effort = effort_name(&info.model, effort);
            body.insert("output_config".into(), json!({ "effort": effort }));
        }
    }
    let mut tools: Vec<Value> = request
        .tools
        .iter()
        .map(|tool| {
            json!({"name": tool.name, "description": tool.description, "input_schema": tool.input_schema})
        })
        .collect();
    let mut system = Vec::new();
    if !request.system.is_empty() {
        system.push(json!({"type": "text", "text": request.system}));
    }
    // Tools come before the system prompt, so one mark on its end covers both.
    if let Some(last) = system.last_mut().or(tools.last_mut()) {
        mark(last);
    }
    if !system.is_empty() {
        body.insert("system".into(), Value::Array(system));
    }
    if !tools.is_empty() {
        body.insert("tools".into(), Value::Array(tools));
    }
    body.insert("messages".into(), Value::Array(messages));
    Ok(Value::Object(body))
}

fn is_one_of(model: &str, names: &[&str]) -> bool {
    names.iter().any(|name| model.starts_with(name))
}

/// Older models know neither adaptive thinking nor an effort that goes with it.
fn thinks_adaptively(model: &str) -> bool {
    let older = ["claude-haiku-4", "claude-sonnet-4-5", "claude-opus-4-5"];
    !is_one_of(model, &older)
}

/// The API's name for the highest effort the model takes that is not above the wanted one.
fn effort_name(model: &str, effort: Effort) -> &'static str {
    match effort {
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::Xhigh if is_one_of(model, &["claude-opus-4-6", "claude-sonnet-4-6"]) => "high",
        Effort::Xhigh => "xhigh",
        Effort::Max => "max",
    }
}

/// The block's content if this model wrote it as reasoning.
fn own_reasoning<'a>(block: &'a Block, info: &ModelInfo) -> Option<&'a Value> {
    match block {
        Block::Opaque {
            provider: Provider::Anthropic,
            model,
            data,
        } if *model == info.model => Some(data),
        _ => None,
    }
}

pub fn replays_reasoning(request: &ModelRequest, info: &ModelInfo) -> bool {
    request
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| own_reasoning(block, info).is_some())
}

fn messages(request: &ModelRequest, info: &ModelInfo) -> Result<Vec<Value>, ModelError> {
    let mut messages = Vec::with_capacity(request.messages.len());
    for Message { role, content } in &request.messages {
        let mut blocks = Vec::with_capacity(content.len());
        for block in content {
            blocks.extend(convert(block, info)?);
        }
        let role = match role {
            // leaving it out would leave the agent's last message without an answer
            Role::User if blocks.is_empty() => {
                blocks.extend(text_block("(an empty message)"));
                "user"
            }
            Role::User => "user",
            Role::Assistant if blocks.is_empty() => continue,
            Role::Assistant => "assistant",
        };
        messages.push(json!({"role": role, "content": blocks}));
    }
    Ok(messages)
}

fn convert(block: &Block, info: &ModelInfo) -> Result<Option<Value>, ModelError> {
    Ok(match block {
        Block::Text { text } => text_block(text),
        Block::Image { source } => Some(image(source)?),
        Block::Document { source, title } => Some(document(source, title.as_deref())?),
        Block::ToolUse { id, name, input } => {
            Some(json!({"type": "tool_use", "id": id, "name": name, "input": input}))
        }
        Block::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => Some(tool_result(tool_use_id, content, *is_error)?),
        Block::Opaque { .. } => own_reasoning(block, info).cloned(),
    })
}

/// The API refuses texts of nothing but spaces.
fn text_block(text: &str) -> Option<Value> {
    (!text.trim().is_empty()).then(|| json!({"type": "text", "text": text}))
}

fn tool_result(id: &str, content: &[ContentBlock], is_error: bool) -> Result<Value, ModelError> {
    let mut blocks = Vec::with_capacity(content.len());
    for block in content {
        blocks.extend(match block {
            ContentBlock::Text { text } => text_block(text),
            ContentBlock::Image { source } => Some(image(source)?),
            ContentBlock::Document { source, title } => Some(document(source, title.as_deref())?),
        });
    }
    // The API refuses an error without a word.
    if is_error && blocks.is_empty() {
        blocks.extend(text_block(SILENT_ERROR));
    }
    let mut result = json!({"type": "tool_result", "tool_use_id": id, "content": blocks});
    if is_error {
        result["is_error"] = json!(true);
    }
    Ok(result)
}

fn image(source: &Source) -> Result<Value, ModelError> {
    match source {
        Source::Base64 { media_type, data } => Ok(json!({
            "type": "image",
            "source": {"type": "base64", "media_type": media_type, "data": data},
        })),
        Source::File { .. } | Source::Text { .. } => {
            Err(ModelError::Invalid("an image without its bytes".into()))
        }
    }
}

fn document(source: &Source, title: Option<&str>) -> Result<Value, ModelError> {
    let source = match source {
        Source::Base64 { media_type, data } => {
            json!({"type": "base64", "media_type": media_type, "data": data})
        }
        Source::Text { data } => json!({"type": "text", "media_type": "text/plain", "data": data}),
        Source::File { .. } => {
            return Err(ModelError::Invalid("a document without its bytes".into()));
        }
    };
    let mut document = json!({"type": "document", "source": source});
    if let Some(title) = title.filter(|title| !title.is_empty()) {
        document["title"] = json!(title);
    }
    Ok(document)
}

/// Marks two places of the conversation for the cache: its end, which the next request continues, and the last
/// message before the model's latest answer. That is where the previous request ended and wrote its cache. The API
/// itself looks back only 20 blocks from a mark, fewer than one answer with its tool results can have.
fn mark_conversation(messages: &mut [Value]) {
    let latest_answer = messages
        .iter()
        .rposition(|message| message["role"] == "assistant");
    let previous_end = latest_answer.and_then(|index| index.checked_sub(1));
    let end = messages.len().checked_sub(1);
    for index in [previous_end, end].into_iter().flatten() {
        let blocks = messages[index]["content"].as_array_mut();
        let markable = blocks.and_then(|blocks| {
            blocks.iter_mut().rfind(|block| {
                !matches!(
                    block["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                )
            })
        });
        if let Some(block) = markable {
            mark(block);
        }
    }
}

fn mark(block: &mut Value) {
    block["cache_control"] = json!({"type": "ephemeral"});
}

#[cfg(test)]
mod tests {
    use switchboard_core::model::ToolSpec;

    use super::*;
    use crate::testing::{model, request};

    fn opus() -> ModelInfo {
        model(Provider::Anthropic, "claude-opus-5-5")
    }

    fn thinking(model: &str, signature: &str) -> Block {
        Block::Opaque {
            provider: Provider::Anthropic,
            model: model.into(),
            data: json!({"type": "thinking", "thinking": "Hm.", "signature": signature}),
        }
    }

    fn answer(content: Vec<Block>) -> Message {
        Message {
            role: Role::Assistant,
            content,
        }
    }

    #[test]
    fn texts_of_nothing_but_spaces_are_left_out() {
        let spaces = || Block::Text { text: " \n".into() };
        let body = body(
            &request(vec![
                Message::user([ContentBlock::text("\n")]),
                answer(vec![spaces()]),
                answer(vec![spaces(), call("1")]),
            ]),
            &opus(),
        )
        .expect("valid");
        assert_eq!(
            body["messages"][0]["content"][0]["text"],
            "(an empty message)"
        );
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(2));
        assert_eq!(body["messages"][1]["content"][0]["type"], "tool_use");
    }

    fn call(id: &str) -> Block {
        Block::ToolUse {
            id: id.into(),
            name: "calc".into(),
            input: json!({"z": 1, "a": 2}),
        }
    }

    fn results(ids: &[&str]) -> Message {
        let content = ids
            .iter()
            .map(|id| Block::ToolResult {
                tool_use_id: (*id).into(),
                content: vec![ContentBlock::text("3")],
                is_error: false,
            })
            .collect();
        Message {
            role: Role::User,
            content,
        }
    }

    fn conversation() -> Vec<Message> {
        vec![
            Message::user([ContentBlock::text("1 + 2?")]),
            answer(vec![
                thinking("claude-opus-5-5", "one"),
                call("a"),
                call("b"),
            ]),
            results(&["a", "b"]),
            answer(vec![thinking("claude-opus-5-5", "two"), call("c")]),
            results(&["c"]),
        ]
    }

    fn marks(value: &Value) -> usize {
        match value {
            Value::Object(object) => {
                usize::from(object.contains_key("cache_control"))
                    + object.values().map(marks).sum::<usize>()
            }
            Value::Array(items) => items.iter().map(marks).sum(),
            _ => 0,
        }
    }

    fn without_marks(mut value: Value) -> Value {
        match &mut value {
            Value::Object(object) => {
                object.shift_remove("cache_control");
                for item in object.values_mut() {
                    *item = without_marks(item.take());
                }
            }
            Value::Array(items) => {
                for item in items {
                    *item = without_marks(item.take());
                }
            }
            _ => {}
        }
        value
    }

    #[test]
    fn a_complete_request() {
        let mut request = request(conversation());
        request.tools = vec![ToolSpec {
            name: "calc".into(),
            description: "Calculates".into(),
            input_schema: json!({"type": "object"}),
        }];
        let body = body(&request, &opus()).expect("a body");
        let mark = json!({"type": "ephemeral"});
        assert_eq!(
            body,
            json!({
                "model": "deployment",
                "max_tokens": 1000,
                "stream": true,
                "thinking": {"type": "adaptive", "display": "summarized"},
                "output_config": {"effort": "high"},
                "system": [{"type": "text", "text": "You help.", "cache_control": mark}],
                "tools": [{"name": "calc", "description": "Calculates", "input_schema": {"type": "object"}}],
                "messages": [
                    {"role": "user", "content": [{"type": "text", "text": "1 + 2?"}]},
                    {"role": "assistant", "content": [
                        {"type": "thinking", "thinking": "Hm.", "signature": "one"},
                        {"type": "tool_use", "id": "a", "name": "calc", "input": {"z": 1, "a": 2}},
                        {"type": "tool_use", "id": "b", "name": "calc", "input": {"z": 1, "a": 2}},
                    ]},
                    {"role": "user", "content": [
                        {"type": "tool_result", "tool_use_id": "a", "content": [{"type": "text", "text": "3"}]},
                        {"type": "tool_result", "tool_use_id": "b", "content": [{"type": "text", "text": "3"}],
                         "cache_control": mark},
                    ]},
                    {"role": "assistant", "content": [
                        {"type": "thinking", "thinking": "Hm.", "signature": "two"},
                        {"type": "tool_use", "id": "c", "name": "calc", "input": {"z": 1, "a": 2}},
                    ]},
                    {"role": "user", "content": [
                        {"type": "tool_result", "tool_use_id": "c", "content": [{"type": "text", "text": "3"}],
                         "cache_control": mark},
                    ]},
                ],
            })
        );
    }

    #[test]
    fn a_longer_conversation_starts_with_the_same_bytes() {
        let messages = conversation();
        let shorter = body(&request(messages[..3].to_vec()), &opus()).expect("a body");
        let longer = body(&request(messages), &opus()).expect("a body");
        let shorter = without_marks(shorter)["messages"].to_string();
        let longer = without_marks(longer)["messages"].to_string();
        assert!(longer.starts_with(shorter.trim_end_matches(']')));
    }

    #[test]
    fn reasoning_of_others_is_left_out() {
        let others = vec![
            thinking("claude-opus-5-5", "own"),
            thinking("claude-opus-4-6", "older"),
            Block::Opaque {
                provider: Provider::Openai,
                model: "claude-opus-5-5".into(),
                data: json!({"type": "reasoning"}),
            },
        ];
        let request = request(vec![
            answer(others),
            answer(vec![thinking("claude-opus-4-6", "older")]),
        ]);
        let body = body(&request, &opus()).expect("a body");
        let expected = json!([{"role": "assistant", "content": [{"type": "thinking", "thinking": "Hm.", "signature": "own"}]}]);
        assert_eq!(body["messages"], expected);
        assert!(replays_reasoning(&request, &opus()));
        assert!(!replays_reasoning(
            &request,
            &model(Provider::Anthropic, "claude-fable-5-2")
        ));
    }

    #[test]
    fn at_most_four_marks_and_none_on_thinking() {
        let mut messages = conversation();
        messages.push(answer(vec![thinking("claude-opus-5-5", "three")]));
        let body = body(&request(messages), &opus()).expect("a body");
        assert_eq!(marks(&body), 2);
        assert!(
            body["messages"][5]["content"][0]
                .get("cache_control")
                .is_none()
        );
    }

    #[test]
    fn files_and_empty_texts() {
        let png = Source::Base64 {
            media_type: "image/png".into(),
            data: "iVBO".into(),
        };
        let result = Block::ToolResult {
            tool_use_id: "a".into(),
            content: vec![
                ContentBlock::text(""),
                ContentBlock::Image { source: png },
                ContentBlock::Document {
                    source: Source::Text {
                        data: "notes".into(),
                    },
                    title: Some("Notes".into()),
                },
            ],
            is_error: true,
        };
        let request = request(vec![
            Message::user([ContentBlock::text("")]),
            Message {
                role: Role::User,
                content: vec![result],
            },
        ]);
        let body = body(&request, &opus()).expect("a body");
        assert_eq!(
            without_marks(body["messages"].clone()),
            json!([{"role": "user", "content": [{"type": "text", "text": "(an empty message)"}]},
                   {"role": "user", "content": [{
                "type": "tool_result",
                "tool_use_id": "a",
                "content": [
                    {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBO"}},
                    {"type": "document", "title": "Notes",
                     "source": {"type": "text", "media_type": "text/plain", "data": "notes"}},
                ],
                "is_error": true,
            }]}])
        );
    }

    #[test]
    fn effort_by_model() {
        assert_eq!(effort_name("claude-opus-5-5", Effort::Xhigh), "xhigh");
        assert_eq!(effort_name("claude-opus-4-6", Effort::Xhigh), "high");
        assert_eq!(effort_name("claude-opus-4-6", Effort::Max), "max");
        assert!(!thinks_adaptively("claude-haiku-4-5"));
        assert!(thinks_adaptively("claude-haiku-5-5"));
    }

    #[test]
    fn an_effort_left_open_is_the_models_own() {
        let mut request = request(conversation());
        request.effort = None;
        let body = body(&request, &opus()).expect("a body");
        assert_eq!(body["thinking"]["type"], "adaptive");
        assert!(body.get("output_config").is_none());
    }

    #[test]
    fn an_error_always_says_something() {
        let result = tool_result("a", &[ContentBlock::text(" ")], true).expect("a result");
        assert_eq!(result["content"][0]["text"], SILENT_ERROR);
        let result = tool_result("a", &[], false).expect("a result");
        assert_eq!(result["content"], json!([]));
    }
}

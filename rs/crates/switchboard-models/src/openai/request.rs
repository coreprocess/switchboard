//! Requests to the Responses API. As with Claude, the same conversation always gives the same bytes, so that the
//! provider finds its cache.

use serde_json::{Map, Value, json};
use switchboard_core::{
    content::{Block, ContentBlock, Message, Role, Source},
    model::{ModelError, ModelInfo, ModelRequest, Provider},
    setup::Effort,
    tool_input,
};

use super::answer::PHASE;

/// The API refuses smaller limits.
const MIN_OUTPUT_TOKENS: i64 = 16;
/// The API refuses longer cache keys.
const MAX_CACHE_KEY_CHARS: usize = 64;

pub fn body(request: &ModelRequest, info: &ModelInfo) -> Result<Value, ModelError> {
    let mut body = Map::new();
    body.insert("model".into(), json!(request.model));
    let limit = request
        .max_output_tokens
        .min(info.max_output_tokens)
        .max(MIN_OUTPUT_TOKENS);
    body.insert("max_output_tokens".into(), json!(limit));
    body.insert("stream".into(), json!(true));
    body.insert("store".into(), json!(false));
    body.insert("prompt_cache_key".into(), json!(cache_key(request)));
    if reasons(&info.model) {
        let mut reasoning = json!({"summary": "auto"});
        // Without it the model works at its own default.
        if let Some(effort) = request.effort {
            reasoning["effort"] = json!(effort_name(&info.model, effort));
        }
        body.insert("reasoning".into(), reasoning);
        body.insert("include".into(), json!(["reasoning.encrypted_content"]));
    }
    if !request.system.is_empty() {
        body.insert("instructions".into(), json!(request.system));
    }
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input_schema,
                    // Strict mode takes only a subset of JSON Schema.
                    "strict": false,
                })
            })
            .collect();
        body.insert("tools".into(), Value::Array(tools));
    }
    let mut input = Vec::new();
    for message in &request.messages {
        match message.role {
            Role::User => add_user_message(&mut input, message)?,
            Role::Assistant => add_answer(&mut input, message, info)?,
        }
    }
    body.insert("input".into(), Value::Array(input));
    Ok(Value::Object(body))
}

/// The key's end, where IDs differ.
fn cache_key(request: &ModelRequest) -> &str {
    let key = request.cache_key.as_str();
    key.char_indices()
        .rev()
        .nth(MAX_CACHE_KEY_CHARS - 1)
        .map_or(key, |(start, _)| &key[start..])
}

fn is_one_of(model: &str, names: &[&str]) -> bool {
    names.iter().any(|name| model.starts_with(name))
}

fn reasons(model: &str) -> bool {
    !is_one_of(model, &["gpt-3", "gpt-4"])
}

/// The highest effort the model takes that is not above the wanted one.
///
/// GPT-5.6 Luna and GPT-6 Sol take all five levels (tried on 2026-12-17); the older models are from Microsoft's
/// documentation of reasoning models of 2026-12-16.
fn effort_name(model: &str, effort: Effort) -> &'static str {
    let goes_to_xhigh = is_one_of(model, &["gpt-5.4", "gpt-5.5", "gpt-5.1-codex-max"]);
    let goes_to_high = model == "gpt-5"
        || is_one_of(
            model,
            &["gpt-5-", "gpt-5.1", "gpt-5.2", "gpt-5.3", "o1", "o3", "o4"],
        );
    match effort {
        Effort::Low => "low",
        Effort::Medium => "medium",
        Effort::High => "high",
        Effort::Xhigh | Effort::Max if goes_to_high && !goes_to_xhigh => "high",
        Effort::Max if goes_to_xhigh => "xhigh",
        Effort::Xhigh => "xhigh",
        Effort::Max => "max",
    }
}

fn add_user_message(input: &mut Vec<Value>, message: &Message) -> Result<(), ModelError> {
    let mut content = Vec::new();
    for block in &message.content {
        let part = match block {
            Block::Text { text } => text_part(text),
            Block::Image { source } => Some(image_part(source)?),
            Block::Document { source, title } => Some(document_part(source, title.as_deref())?),
            Block::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                input.push(json!({
                    "type": "function_call_output",
                    "call_id": tool_use_id,
                    "output": output(content, *is_error)?,
                }));
                None
            }
            Block::ToolUse { .. } | Block::Opaque { .. } => None,
        };
        content.extend(part);
    }
    if !content.is_empty() {
        input.push(json!({"type": "message", "role": "user", "content": content}));
    }
    Ok(())
}

fn add_answer(
    input: &mut Vec<Value>,
    message: &Message,
    info: &ModelInfo,
) -> Result<(), ModelError> {
    let mut phase = None;
    for block in &message.content {
        match block {
            Block::Opaque {
                provider: Provider::Openai,
                model,
                data,
            } if *model == info.model => match data.get(PHASE) {
                Some(value) => phase = Some(value),
                None => input.push(data.clone()),
            },
            Block::Opaque { .. } => {}
            Block::Text { text } => {
                if text.is_empty() {
                    continue;
                }
                let mut item = json!({
                    "type": "message",
                    "role": "assistant",
                    "content": [{"type": "output_text", "text": text}],
                });
                if let Some(phase) = phase.take() {
                    item["phase"] = phase.clone();
                }
                input.push(item);
            }
            Block::ToolUse {
                id,
                name,
                input: arguments,
            } => {
                let arguments = tool_input::unreadable_text(arguments)
                    .map_or_else(|| arguments.to_string(), str::to_owned);
                input.push(json!({
                    "type": "function_call",
                    "call_id": id,
                    "name": name,
                    "arguments": arguments,
                }));
            }
            Block::Image { .. } | Block::Document { .. } | Block::ToolResult { .. } => {
                return Err(ModelError::Invalid(
                    "an answer of a model holds a file or a tool result".into(),
                ));
            }
        }
    }
    Ok(())
}

fn output(content: &[ContentBlock], is_error: bool) -> Result<Value, ModelError> {
    let mut parts = Vec::with_capacity(content.len() + 1);
    if is_error {
        // The API has no field for this.
        parts.extend(text_part("The tool reported an error:"));
    }
    for block in content {
        parts.extend(match block {
            ContentBlock::Text { text } => text_part(text),
            ContentBlock::Image { source } => Some(image_part(source)?),
            ContentBlock::Document { source, title } => {
                Some(document_part(source, title.as_deref())?)
            }
        });
    }
    Ok(match parts.as_slice() {
        [] => json!(""),
        [only] if only["type"] == "input_text" => only["text"].clone(),
        _ => Value::Array(parts),
    })
}

fn text_part(text: &str) -> Option<Value> {
    (!text.is_empty()).then(|| json!({"type": "input_text", "text": text}))
}

fn image_part(source: &Source) -> Result<Value, ModelError> {
    match source {
        Source::Base64 { media_type, data } => Ok(json!({
            "type": "input_image",
            "image_url": format!("data:{media_type};base64,{data}"),
        })),
        Source::File { .. } | Source::Text { .. } => {
            Err(ModelError::Invalid("an image without its bytes".into()))
        }
    }
}

fn document_part(source: &Source, title: Option<&str>) -> Result<Value, ModelError> {
    let title = title.filter(|title| !title.is_empty());
    match source {
        // The API requires a name.
        Source::Base64 { media_type, data } => Ok(json!({
            "type": "input_file",
            "filename": title.unwrap_or("document"),
            "file_data": format!("data:{media_type};base64,{data}"),
        })),
        Source::Text { data } => Ok(json!({
            "type": "input_text",
            "text": title.map_or_else(|| data.clone(), |title| format!("{title}\n\n{data}")),
        })),
        Source::File { .. } => Err(ModelError::Invalid("a document without its bytes".into())),
    }
}

#[cfg(test)]
mod tests {
    use switchboard_core::model::ToolSpec;

    use super::*;
    use crate::testing::{model, request};

    fn sol() -> ModelInfo {
        model(Provider::Openai, "gpt-6-sol")
    }

    fn opaque(model: &str, data: Value) -> Block {
        Block::Opaque {
            provider: Provider::Openai,
            model: model.into(),
            data,
        }
    }

    fn input(messages: Vec<Message>) -> Value {
        body(&request(messages), &sol()).expect("a body")["input"].take()
    }

    #[test]
    fn a_complete_request() {
        let reasoning =
            json!({"id": "rs_1", "type": "reasoning", "encrypted_content": "e", "summary": []});
        let mut request = request(vec![
            Message::user([ContentBlock::text("1 + 2?")]),
            Message {
                role: Role::Assistant,
                content: vec![
                    opaque("gpt-6-sol", reasoning.clone()),
                    opaque("gpt-5.6-luna", json!({"type": "reasoning", "id": "other"})),
                    opaque("gpt-6-sol", json!({ PHASE: "commentary" })),
                    Block::Text {
                        text: "I calculate.".into(),
                    },
                    Block::ToolUse {
                        id: "call_1".into(),
                        name: "calc".into(),
                        input: json!({"z": 1, "a": 2}),
                    },
                ],
            },
            Message {
                role: Role::User,
                content: vec![
                    Block::ToolResult {
                        tool_use_id: "call_1".into(),
                        content: vec![ContentBlock::text("3")],
                        is_error: false,
                    },
                    Block::Text {
                        text: "Hurry.".into(),
                    },
                ],
            },
        ]);
        request.tools = vec![ToolSpec {
            name: "calc".into(),
            description: "Calculates".into(),
            input_schema: json!({"type": "object"}),
        }];
        let body = body(&request, &sol()).expect("a body");
        assert_eq!(
            body,
            json!({
                "model": "deployment",
                "max_output_tokens": 1000,
                "stream": true,
                "store": false,
                "prompt_cache_key": "conversation",
                "reasoning": {"effort": "high", "summary": "auto"},
                "include": ["reasoning.encrypted_content"],
                "instructions": "You help.",
                "tools": [{"type": "function", "name": "calc", "description": "Calculates",
                           "parameters": {"type": "object"}, "strict": false}],
                "input": [
                    {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "1 + 2?"}]},
                    reasoning,
                    {"type": "message", "role": "assistant", "phase": "commentary",
                     "content": [{"type": "output_text", "text": "I calculate."}]},
                    {"type": "function_call", "call_id": "call_1", "name": "calc", "arguments": "{\"z\":1,\"a\":2}"},
                    {"type": "function_call_output", "call_id": "call_1", "output": "3"},
                    {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "Hurry."}]},
                ],
            })
        );
    }

    #[test]
    fn files_and_errors_in_tool_results() {
        let file = |media_type: &str| Source::Base64 {
            media_type: media_type.into(),
            data: "AAAA".into(),
        };
        let content = vec![
            ContentBlock::Image {
                source: file("image/png"),
            },
            ContentBlock::Document {
                source: file("application/pdf"),
                title: Some("plan.pdf".into()),
            },
        ];
        let result = |content: Vec<ContentBlock>, is_error: bool| Message {
            role: Role::User,
            content: vec![Block::ToolResult {
                tool_use_id: "call_1".into(),
                content,
                is_error,
            }],
        };
        assert_eq!(
            input(vec![result(content, false)])[0]["output"],
            json!([
                {"type": "input_image", "image_url": "data:image/png;base64,AAAA"},
                {"type": "input_file", "filename": "plan.pdf", "file_data": "data:application/pdf;base64,AAAA"},
            ])
        );
        assert_eq!(input(vec![result(Vec::new(), false)])[0]["output"], "");
        assert_eq!(
            input(vec![result(vec![ContentBlock::text("gone")], true)])[0]["output"],
            json!([
                {"type": "input_text", "text": "The tool reported an error:"},
                {"type": "input_text", "text": "gone"},
            ])
        );
    }

    #[test]
    fn unreadable_arguments_go_back_as_the_model_wrote_them() {
        let call = Block::ToolUse {
            id: "call_1".into(),
            name: "calc".into(),
            input: tool_input::parse("{\"a"),
        };
        let messages = vec![Message {
            role: Role::Assistant,
            content: vec![call],
        }];
        assert_eq!(input(messages)[0]["arguments"], "{\"a");
    }

    #[test]
    fn effort_by_model() {
        assert_eq!(effort_name("gpt-6-sol", Effort::Max), "max");
        assert_eq!(effort_name("gpt-5.6-luna", Effort::Xhigh), "xhigh");
        assert_eq!(effort_name("gpt-5.5", Effort::Max), "xhigh");
        assert_eq!(effort_name("gpt-5.1-codex-max", Effort::Max), "xhigh");
        assert_eq!(effort_name("gpt-5.1", Effort::Max), "high");
        assert_eq!(effort_name("gpt-5", Effort::Xhigh), "high");
        assert_eq!(effort_name("o3", Effort::Low), "low");
        assert!(reasons("o3") && !reasons("gpt-4.1"));
    }

    #[test]
    fn an_effort_left_open_is_the_models_own() {
        let mut request = request(Vec::new());
        request.effort = None;
        let body = body(&request, &sol()).expect("a body");
        assert_eq!(body["reasoning"], json!({"summary": "auto"}));
        assert_eq!(body["include"], json!(["reasoning.encrypted_content"]));
    }

    #[test]
    fn limits_of_the_api() {
        let mut request = request(Vec::new());
        request.max_output_tokens = 1;
        request.cache_key = format!("{}é{}", "x".repeat(50), "y".repeat(63));
        let body = body(&request, &sol()).expect("a body");
        assert_eq!(body["max_output_tokens"], 16);
        assert_eq!(
            body["prompt_cache_key"],
            json!(format!("é{}", "y".repeat(63)))
        );
    }
}

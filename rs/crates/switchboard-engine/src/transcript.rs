//! Transcripts as text, for a model that only reads about a conversation.

use serde_json::Value;
use switchboard_core::{
    content::{Block, ContentBlock, Message, Role},
    text::cut_bytes,
};

const MAX_INPUT_BYTES: usize = 4_000;
const MAX_RESULT_BYTES: usize = 8_000;

/// The conversation as plain text of at most `max_bytes`; what does not fit is left out in the middle, since the
/// task is at the start and the current state at the end.
pub(crate) fn render(messages: &[Message], max_bytes: usize) -> String {
    let text: String = messages.iter().map(render_message).collect();
    cut_middle(&text, max_bytes)
}

fn render_message(message: &Message) -> String {
    let speaker = match message.role {
        Role::User => "USER",
        Role::Assistant => "AGENT",
    };
    message
        .content
        .iter()
        .filter_map(|block| {
            Some(match block {
                Block::Text { text } => format!("[{speaker}]\n{text}\n\n"),
                Block::Image { .. } => format!("[{speaker}]\n(an image)\n\n"),
                Block::Document { title, .. } => format!(
                    "[{speaker}]\n(a document: {})\n\n",
                    title.as_deref().unwrap_or("untitled")
                ),
                Block::ToolUse { name, input, .. } => format!(
                    "[TOOL CALL {name}]\n{}\n\n",
                    cut_middle(&input.to_string(), MAX_INPUT_BYTES)
                ),
                Block::ToolResult {
                    content, is_error, ..
                } => format!(
                    "[TOOL {}]\n{}\n\n",
                    if *is_error { "ERROR" } else { "RESULT" },
                    cut_middle(&render_content(content), MAX_RESULT_BYTES)
                ),
                Block::Opaque { .. } => return None,
            })
        })
        .collect()
}

fn render_content(content: &[ContentBlock]) -> String {
    let parts: Vec<&str> = content
        .iter()
        .map(|block| match block {
            ContentBlock::Text { text } => text.as_str(),
            ContentBlock::Image { .. } => "(an image)",
            ContentBlock::Document { .. } => "(a document)",
        })
        .collect();
    parts.join("\n")
}

/// Keeps the first and the last part of a text that is too long.
pub(crate) fn cut_middle(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    let head = cut_bytes(text, max_bytes / 2);
    let mut start = text.len() - max_bytes / 2;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    let tail = &text[start..];
    format!(
        "{head}\n\n[{} bytes left out here]\n\n{tail}",
        text.len() - head.len() - tail.len()
    )
}

/// Replaces the one character PostgreSQL's JSON cannot hold.
pub(crate) fn storable(text: String) -> String {
    if text.contains('\0') {
        text.replace('\0', "\u{fffd}")
    } else {
        text
    }
}

pub(crate) fn storable_value(value: Value) -> Value {
    match value {
        Value::String(text) => Value::String(storable(text)),
        Value::Array(items) => items.into_iter().map(storable_value).collect(),
        Value::Object(fields) => fields
            .into_iter()
            .map(|(name, value)| (storable(name), storable_value(value)))
            .collect(),
        other => other,
    }
}

pub(crate) fn storable_content(content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content
        .into_iter()
        .map(|block| match block {
            ContentBlock::Text { text } => ContentBlock::Text {
                text: storable(text),
            },
            other => other,
        })
        .collect()
}

/// Whether the message says something itself, instead of only carrying results of tools.
pub(crate) fn is_spoken(message: &Message) -> bool {
    message.role == Role::User
        && !message
            .content
            .iter()
            .any(|block| matches!(block, Block::ToolResult { .. }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn the_middle_goes_first() {
        let text = format!("start{}end", "ä".repeat(100));
        let short = cut_middle(&text, 20);
        assert!(short.starts_with("start"), "{short}");
        assert!(short.ends_with("end"), "{short}");
        assert!(short.contains("bytes left out here"));
        assert_eq!(cut_middle("short", 20), "short");
    }

    #[test]
    fn a_conversation_reads_in_order() {
        let messages = [
            Message::user([ContentBlock::text("look")]),
            Message {
                role: Role::Assistant,
                content: vec![Block::ToolUse {
                    id: "1".into(),
                    name: "bash".into(),
                    input: json!({"command": "ls"}),
                }],
            },
            Message {
                role: Role::User,
                content: vec![Block::ToolResult {
                    tool_use_id: "1".into(),
                    content: vec![ContentBlock::text("a.txt")],
                    is_error: false,
                }],
            },
        ];
        assert_eq!(
            render(&messages, 1_000),
            "[USER]\nlook\n\n[TOOL CALL bash]\n{\"command\":\"ls\"}\n\n[TOOL RESULT]\na.txt\n\n"
        );
        assert!(is_spoken(&messages[0]) && !is_spoken(&messages[2]));
    }

    #[test]
    fn zero_characters_are_replaced_everywhere() {
        let value = storable_value(json!({"a\0": ["b\0", 1]}));
        assert_eq!(value, json!({"a\u{fffd}": ["b\u{fffd}", 1]}));
    }
}

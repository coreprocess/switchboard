//! Content of messages and tool results, and the transcript a model sees.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::ToSchema;

/// Where the bytes of an image or a document come from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = ContentSource)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Source {
    Base64 {
        media_type: String,
        data: String,
    },
    /// A file stored in Switchboard.
    File {
        file_id: String,
    },
    /// Plain text (documents only).
    Text {
        data: String,
    },
}

/// What people, agents and tools say.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Image {
        source: Source,
    },
    Document {
        source: Source,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
}

impl ContentBlock {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text { text: text.into() }
    }

    /// The stored file the block shows, if it shows one.
    pub fn file_id(&self) -> Option<&str> {
        match self {
            Self::Image {
                source: Source::File { file_id },
            }
            | Self::Document {
                source: Source::File { file_id },
                ..
            } => Some(file_id),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text } => Some(text),
            _ => None,
        }
    }
}

/// The text of some content: its text blocks, separated by empty lines.
pub fn text_of(content: &[ContentBlock]) -> String {
    let texts: Vec<&str> = content
        .iter()
        .filter_map(ContentBlock::as_text)
        .filter(|text| !text.is_empty())
        .collect();
    texts.join("\n\n")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

/// One message of a transcript, independent of the model's provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<Block>,
}

/// A part of a transcript message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Block {
    Text {
        text: String,
    },
    Image {
        source: Source,
    },
    Document {
        source: Source,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
    },
    /// `id` is the provider's own ID of the call; it must go back unchanged.
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: Vec<ContentBlock>,
        #[serde(default)]
        is_error: bool,
    },
    /// Something only its provider understands and wants back unchanged (reasoning). It is left out of requests to
    /// any other provider or model.
    Opaque {
        provider: crate::model::Provider,
        model: String,
        data: Value,
    },
}

impl From<ContentBlock> for Block {
    fn from(block: ContentBlock) -> Self {
        match block {
            ContentBlock::Text { text } => Self::Text { text },
            ContentBlock::Image { source } => Self::Image { source },
            ContentBlock::Document { source, title } => Self::Document { source, title },
        }
    }
}

impl Message {
    pub fn user(content: impl IntoIterator<Item = ContentBlock>) -> Self {
        Self {
            role: Role::User,
            content: content.into_iter().map(Block::from).collect(),
        }
    }

    /// The text blocks of the message, separated by empty lines.
    pub fn text(&self) -> String {
        let texts: Vec<&str> = self
            .content
            .iter()
            .filter_map(|block| match block {
                Block::Text { text } if !text.is_empty() => Some(text.as_str()),
                _ => None,
            })
            .collect();
        texts.join("\n\n")
    }
}

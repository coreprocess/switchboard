//! Stored files in messages, as bytes a model can read.

use std::collections::HashMap;

use base64::{Engine as _, prelude::BASE64_STANDARD};
use switchboard_core::{
    Result,
    content::{Block, ContentBlock, Message, Source},
};
use switchboard_db::Db;
use tokio::sync::Mutex;

/// What model providers take as an image.
const IMAGE_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const PDF: &str = "application/pdf";
/// Larger files stay in the sandbox; model providers refuse requests beyond some 30 MB.
const MAX_FILE_BYTES: usize = 10 * 1024 * 1024;

/// Reads the files of a session's messages, each one once.
pub(crate) struct FileReader {
    db: Db,
    read: Mutex<HashMap<String, Loaded>>,
}

#[derive(Clone)]
enum Loaded {
    Source(Source),
    Unreadable(&'static str),
}

impl FileReader {
    pub fn new(db: Db) -> Self {
        Self {
            db,
            read: Mutex::default(),
        }
    }

    /// The same messages without references to files.
    pub async fn resolve(&self, messages: Vec<Message>) -> Result<Vec<Message>> {
        let mut resolved = Vec::with_capacity(messages.len());
        for mut message in messages {
            let mut content = Vec::with_capacity(message.content.len());
            for block in message.content {
                content.push(self.resolve_block(block).await?);
            }
            message.content = content;
            resolved.push(message);
        }
        Ok(resolved)
    }

    async fn resolve_block(&self, block: Block) -> Result<Block> {
        Ok(match block {
            Block::Image { source } => self
                .resolve_content(ContentBlock::Image { source })
                .await?
                .into(),
            Block::Document { source, title } => self
                .resolve_content(ContentBlock::Document { source, title })
                .await?
                .into(),
            Block::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let mut parts = Vec::with_capacity(content.len());
                for part in content {
                    parts.push(self.resolve_content(part).await?);
                }
                Block::ToolResult {
                    tool_use_id,
                    content: parts,
                    is_error,
                }
            }
            other => other,
        })
    }

    async fn resolve_content(&self, block: ContentBlock) -> Result<ContentBlock> {
        let (file_id, title) = match &block {
            ContentBlock::Image {
                source: Source::File { file_id },
            } => (file_id, None),
            ContentBlock::Document {
                source: Source::File { file_id },
                title,
            } => (file_id, title.clone()),
            _ => return Ok(block),
        };
        Ok(match self.load(file_id).await? {
            Loaded::Source(source) if is_image(&source) => ContentBlock::Image { source },
            Loaded::Source(source) => ContentBlock::Document { source, title },
            Loaded::Unreadable(why) => {
                let name = title.as_deref().unwrap_or(file_id);
                ContentBlock::text(format!("(the file {name} {why})"))
            }
        })
    }

    async fn load(&self, id: &str) -> Result<Loaded> {
        let mut read = self.read.lock().await;
        if let Some(loaded) = read.get(id) {
            return Ok(loaded.clone());
        }
        let loaded = match self.db.file_content(id).await? {
            Some((media_type, content)) => load(&media_type, content),
            None => Loaded::Unreadable("is not stored any more"),
        };
        read.insert(id.to_owned(), loaded.clone());
        Ok(loaded)
    }
}

fn load(media_type: &str, content: Vec<u8>) -> Loaded {
    let media_type = media_type.split(';').next().unwrap_or_default().trim();
    if content.len() > MAX_FILE_BYTES {
        return Loaded::Unreadable("is too large to be shown");
    }
    if IMAGE_TYPES.contains(&media_type) || media_type == PDF {
        return Loaded::Source(Source::Base64 {
            media_type: media_type.to_owned(),
            data: BASE64_STANDARD.encode(content),
        });
    }
    match String::from_utf8(content) {
        Ok(data) => Loaded::Source(Source::Text { data }),
        Err(_) => Loaded::Unreadable("is of a kind that cannot be shown"),
    }
}

fn is_image(source: &Source) -> bool {
    matches!(source, Source::Base64 { media_type, .. } if media_type != PDF)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_become_what_models_read() {
        assert!(matches!(
            load("image/png", vec![1]),
            Loaded::Source(source) if is_image(&source)
        ));
        assert!(matches!(
            load("application/pdf", vec![1]),
            Loaded::Source(source) if !is_image(&source)
        ));
        assert!(matches!(
            load("text/csv; charset=utf-8", b"a,b".to_vec()),
            Loaded::Source(Source::Text { data }) if data == "a,b"
        ));
        assert!(matches!(
            load("application/zip", vec![0xff, 0xfe]),
            Loaded::Unreadable(_)
        ));
    }
}

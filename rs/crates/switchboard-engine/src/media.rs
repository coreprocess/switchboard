//! Images and PDF files as model providers take them. What a file or a server says about its kind is often wrong, and
//! one block a provider refuses makes it refuse the whole conversation.

use switchboard_core::content::{Block, ContentBlock, Message};

pub(crate) const PDF: &str = "application/pdf";
pub(crate) const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
pub(crate) const MAX_PDF_BYTES: usize = 10 * 1024 * 1024;

const FORGOTTEN: &str =
    "(an image or a document was here, but the model provider refused the conversation with it)";

/// The media type of content a model can look at, told by its first bytes.
pub(crate) fn media_type(content: &[u8]) -> Option<&'static str> {
    Some(match content {
        [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        [b'%', b'P', b'D', b'F', b'-', ..] => PDF,
        _ => return None,
    })
}

/// The most a file of this kind may have.
pub(crate) fn size_limit(media_type: &str) -> usize {
    if media_type == PDF {
        MAX_PDF_BYTES
    } else {
        MAX_IMAGE_BYTES
    }
}

pub(crate) fn has_media(messages: &[Message]) -> bool {
    messages
        .iter()
        .flat_map(|message| &message.content)
        .any(|block| match block {
            Block::Image { .. } | Block::Document { .. } => true,
            Block::ToolResult { content, .. } => content.iter().any(is_media),
            _ => false,
        })
}

/// Puts a note in the place of every image and document.
pub(crate) fn forget_media(messages: &mut [Message]) {
    for block in messages.iter_mut().flat_map(|message| &mut message.content) {
        match block {
            Block::Image { .. } | Block::Document { .. } => {
                *block = ContentBlock::text(FORGOTTEN).into();
            }
            Block::ToolResult { content, .. } => {
                for part in content.iter_mut().filter(|part| is_media(part)) {
                    *part = ContentBlock::text(FORGOTTEN);
                }
            }
            _ => {}
        }
    }
}

const fn is_media(block: &ContentBlock) -> bool {
    matches!(
        block,
        ContentBlock::Image { .. } | ContentBlock::Document { .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_bytes_tell_the_kind() {
        for (content, kind) in [
            (&b"\x89PNG\r\n\x1a\n...."[..], Some("image/png")),
            (b"\xff\xd8\xff\xe0", Some("image/jpeg")),
            (b"GIF89a..", Some("image/gif")),
            (b"RIFF\x01\x02\x03\x04WEBPVP8 ", Some("image/webp")),
            (b"%PDF-1.7", Some(PDF)),
            (b"RIFF\x01\x02\x03\x04WAVE", None),
            (b"<html>404</html>", None),
            (b"", None),
        ] {
            assert_eq!(media_type(content), kind);
        }
    }
}

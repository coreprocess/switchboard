//! Attachments of incoming messages. Images are passed on as files; other types are named in a line for the agent
//! and once in the thread. Another type gets a variant here, without changing the message formats.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use switchboard_core::content::{ContentBlock, Source};

use crate::{
    store::files::{FileKind, StoredFile},
    switchboard::Switchboard,
};

/// A type of attachment that can be switched on (`ATTACHMENT_TYPES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentType {
    Image,
}

impl AttachmentType {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "image" => Some(Self::Image),
            _ => None,
        }
    }

    fn accepts(self, media_type: &str) -> bool {
        match self {
            Self::Image => IMAGE_TYPES
                .iter()
                .any(|known| known.eq_ignore_ascii_case(media_type)),
        }
    }
}

/// What models take as images, and how large.
const IMAGE_TYPES: [&str; 4] = ["image/jpeg", "image/png", "image/gif", "image/webp"];
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 8_000;
const SCALED_SIDE: u32 = 2_048;
const JPEG_QUALITY: u8 = 85;
/// A small file can unfold into a huge picture.
const MAX_DECODED_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncomingAttachment {
    pub name: String,
    pub media_type: String,
    /// The content, or why there is none.
    pub content: Result<Vec<u8>, &'static str>,
}

/// An attachment that is not passed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RejectedAttachment {
    pub name: String,
    pub media_type: String,
    pub reason: &'static str,
}

#[derive(Debug, Default)]
pub struct PreparedAttachments {
    /// Content after the message's text.
    pub blocks: Vec<ContentBlock>,
    pub rejected: Vec<RejectedAttachment>,
}

#[derive(Debug, thiserror::Error)]
enum ImageError {
    #[error("not an image of a supported type")]
    Unsupported,
    #[error("the image cannot be read: {0}")]
    Broken(#[from] image::ImageError),
    #[error("the image cannot be read: {0}")]
    Unreadable(#[from] std::io::Error),
}

impl Switchboard {
    /// Stores the attachments of an incoming message with its conversation.
    pub async fn prepare_attachments(
        &self,
        channel_id: &str,
        root_id: &str,
        attachments: Vec<IncomingAttachment>,
    ) -> PreparedAttachments {
        let mut prepared = PreparedAttachments::default();
        for attachment in attachments {
            let IncomingAttachment {
                name,
                media_type,
                content,
            } = attachment;
            let stored = self
                .store_attachment(channel_id, root_id, &name, &media_type, content)
                .await;
            match stored {
                Ok(block) => prepared.blocks.push(block),
                Err(reason) => prepared.rejected.push(RejectedAttachment {
                    name,
                    media_type,
                    reason,
                }),
            }
        }
        prepared
    }

    async fn store_attachment(
        &self,
        channel_id: &str,
        root_id: &str,
        name: &str,
        media_type: &str,
        content: Result<Vec<u8>, &'static str>,
    ) -> Result<ContentBlock, &'static str> {
        let kind = self
            .config
            .attachment_types
            .iter()
            .find(|kind| kind.accepts(media_type))
            .ok_or("type not supported")?;
        let data = content?;
        if data.len() > self.config.attachment_max_bytes {
            return Err("too large");
        }
        match kind {
            AttachmentType::Image => self
                .store_image(channel_id, root_id, name, data)
                .await
                .map(|file_id| ContentBlock::Image {
                    source: Source::File { file_id },
                })
                .ok_or("could not be processed"),
        }
    }

    /// Stores an image with its conversation; `None` when it is not one models take.
    pub async fn store_image(
        &self,
        channel_id: &str,
        root_id: &str,
        name: &str,
        data: Vec<u8>,
    ) -> Option<String> {
        let size = data.len();
        let stored = async {
            let (data, media_type) =
                tokio::task::spawn_blocking(move || fitting_image(data)).await??;
            let size_bytes = data.len();
            let file_id = self.sessions.put_file(name, media_type, data).await?;
            let file = StoredFile {
                file_id: file_id.clone(),
                channel_id: channel_id.to_owned(),
                root_id: root_id.to_owned(),
                kind: FileKind::Image,
                media_type: media_type.to_owned(),
                name: name.to_owned(),
                size_bytes,
            };
            self.store.record_file(&file, self.now()).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(file_id)
        };
        match stored.await {
            Ok(file_id) => {
                tracing::debug!(file_id, size, "image passed on");
                Some(file_id)
            }
            Err(error) => {
                tracing::warn!(%error, size, "image not passed on");
                None
            }
        }
    }
}

/// The image as it is when it is within the models' limits; larger ones are scaled down and encoded again. The
/// type is what the content says, not what the sender claims.
fn fitting_image(data: Vec<u8>) -> Result<(Vec<u8>, &'static str), ImageError> {
    let format = image::guess_format(&data).map_err(|_| ImageError::Unsupported)?;
    let media_type = format.to_mime_type();
    if !IMAGE_TYPES.contains(&media_type) {
        return Err(ImageError::Unsupported);
    }
    let reader = || ImageReader::with_format(Cursor::new(data.as_slice()), format);
    let (width, height) = reader().into_dimensions()?;
    if width <= MAX_IMAGE_SIDE && height <= MAX_IMAGE_SIDE && data.len() <= MAX_IMAGE_BYTES {
        return Ok((data, media_type));
    }
    let mut reader = reader();
    let mut limits = Limits::default();
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(limits);
    let decoded = reader.decode()?;
    let scaled = if width > SCALED_SIDE || height > SCALED_SIDE {
        decoded.thumbnail(SCALED_SIDE, SCALED_SIDE)
    } else {
        decoded
    };
    encode(&scaled)
}

fn encode(image: &DynamicImage) -> Result<(Vec<u8>, &'static str), ImageError> {
    let mut encoded = Cursor::new(Vec::new());
    if image.color().has_alpha() {
        image.write_to(&mut encoded, ImageFormat::Png)?;
        return Ok((encoded.into_inner(), "image/png"));
    }
    JpegEncoder::new_with_quality(&mut encoded, JPEG_QUALITY).encode_image(&image.to_rgb8())?;
    Ok((encoded.into_inner(), "image/jpeg"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut data = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut data, ImageFormat::Png)
            .expect("encodes");
        data.into_inner()
    }

    #[test]
    fn images_within_the_limits_stay_as_they_are() {
        let image = png(20, 10);
        assert_eq!(
            fitting_image(image.clone()).expect("an image"),
            (image, "image/png")
        );
    }

    #[test]
    fn large_images_are_scaled_down() {
        let (data, media_type) = fitting_image(png(9_000, 90)).expect("an image");
        assert_eq!(media_type, "image/jpeg");
        let scaled = image::load_from_memory(&data).expect("an image");
        assert_eq!(scaled.width(), SCALED_SIDE);

        let mut transparent = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(9_000, 9)
            .write_to(&mut transparent, ImageFormat::Png)
            .expect("encodes");
        let (_, media_type) = fitting_image(transparent.into_inner()).expect("an image");
        assert_eq!(media_type, "image/png");
    }

    #[test]
    fn only_images_are_taken() {
        assert!(fitting_image(b"<svg xmlns='x'/>".to_vec()).is_err());
        let mut broken = png(9_000, 90);
        broken.truncate(60);
        assert!(fitting_image(broken).is_err());
    }
}

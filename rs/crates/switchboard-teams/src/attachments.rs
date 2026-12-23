//! Attachments in both directions: files of messages for agents, and pictures agents post. Images are brought within
//! the limits of who gets them.

use std::io::Cursor;

use image::{DynamicImage, ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use switchboard_core::text::{neutralise, plain};

use crate::{
    platform::{ImageLimits, Picture},
    switchboard::Switchboard,
    text::one_line,
};

const MAX_NAME_CHARS: usize = 100;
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
pub struct LeftOut {
    pub name: String,
    pub reason: &'static str,
}

impl LeftOut {
    /// For people and header lines; `None` when nothing was left out.
    pub fn list(all: &[Self]) -> Option<String> {
        let names: Vec<String> = all
            .iter()
            .map(|left_out| format!("{} ({})", left_out.name, left_out.reason))
            .collect();
        (!names.is_empty()).then(|| names.join(", "))
    }
}

#[derive(Debug, Default)]
pub struct TakenAttachments {
    pub file_ids: Vec<String>,
    pub left_out: Vec<LeftOut>,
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

/// A file's name as agents and people may see it: neutral, on one line, and no path.
pub fn file_name(name: &str) -> String {
    let neutral = neutralise(&plain(name)).replace(['/', '\\'], "_");
    let line = one_line(&neutral, MAX_NAME_CHARS);
    let shown = line.trim_matches(['.', ' ']);
    if shown.is_empty() {
        "attachment".to_owned()
    } else {
        shown.to_owned()
    }
}

impl Switchboard {
    /// Stores the attachments of an incoming message as files for its agent.
    pub async fn take_attachments(&self, attachments: Vec<IncomingAttachment>) -> TakenAttachments {
        let mut taken = TakenAttachments::default();
        for attachment in attachments {
            let name = file_name(&attachment.name);
            let stored = match attachment.content {
                Ok(data) => self.store_file(&name, &attachment.media_type, data).await,
                Err(reason) => Err(reason),
            };
            match stored {
                Ok(file_id) => taken.file_ids.push(file_id),
                Err(reason) => taken.left_out.push(LeftOut { name, reason }),
            }
        }
        taken
    }

    /// Images are brought within the limits of models; everything else stays as it is.
    pub async fn store_file(
        &self,
        name: &str,
        media_type: &str,
        data: Vec<u8>,
    ) -> Result<String, &'static str> {
        let size = data.len();
        if size > self.config.attachment_max_bytes {
            return Err("too large");
        }
        let stored = async {
            let (data, media_type) = if media_type.starts_with("image/") {
                let (data, media_type) =
                    tokio::task::spawn_blocking(move || for_models(data)).await??;
                (data, media_type.to_owned())
            } else {
                (data, media_type.to_owned())
            };
            let file = self.agents.put_file(name, &media_type, &data).await?;
            Ok::<_, Box<dyn std::error::Error + Send + Sync>>(file.id)
        };
        stored.await.map_err(|error| {
            tracing::warn!(%error, size, "an attachment is not passed on");
            "could not be processed"
        })
    }
}

/// What models take.
const MODELS: ImageLimits = ImageLimits {
    types: &["image/jpeg", "image/png", "image/gif", "image/webp"],
    bytes: 5 * 1024 * 1024,
    side: 8_000,
    scaled_side: 2_048,
};

fn for_models(data: Vec<u8>) -> Result<(Vec<u8>, &'static str), ImageError> {
    fitting_image(data, MODELS)
}

/// The picture as a message shows it; `None` when the file is no image, or none that can be made small enough.
pub fn picture(name: &str, data: Vec<u8>, limits: ImageLimits) -> Option<Picture> {
    let (data, media_type) = fitting_image(data, limits).ok()?;
    (data.len() <= limits.bytes).then(|| Picture {
        name: name.to_owned(),
        media_type,
        data,
    })
}

/// The type is what the content says, not what the sender claims.
fn fitting_image(
    data: Vec<u8>,
    limits: ImageLimits,
) -> Result<(Vec<u8>, &'static str), ImageError> {
    let format = image::guess_format(&data).map_err(|_| ImageError::Unsupported)?;
    let media_type = format.to_mime_type();
    let is_taken = limits.types.contains(&media_type);
    if !MODELS.types.contains(&media_type) {
        return Err(ImageError::Unsupported);
    }
    let reader = || ImageReader::with_format(Cursor::new(data.as_slice()), format);
    let (width, height) = reader().into_dimensions()?;
    let fits = width.max(height) <= limits.side && data.len() <= limits.bytes;
    if is_taken && fits {
        return Ok((data, media_type));
    }
    let mut reader = reader();
    let mut memory = Limits::default();
    memory.max_alloc = Some(MAX_DECODED_BYTES);
    reader.limits(memory);
    let decoded = reader.decode()?;
    let scaled = if width.max(height) > limits.scaled_side {
        decoded.thumbnail(limits.scaled_side, limits.scaled_side)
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
    use crate::teams::limits::PICTURES;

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
            for_models(image.clone()).expect("an image"),
            (image, "image/png")
        );
    }

    #[test]
    fn large_images_are_scaled_down() {
        let (data, media_type) = for_models(png(9_000, 90)).expect("an image");
        assert_eq!(media_type, "image/jpeg");
        let scaled = image::load_from_memory(&data).expect("an image");
        assert_eq!(scaled.width(), MODELS.scaled_side);

        let mut transparent = Cursor::new(Vec::new());
        DynamicImage::new_rgba8(9_000, 9)
            .write_to(&mut transparent, ImageFormat::Png)
            .expect("encodes");
        let (_, media_type) = for_models(transparent.into_inner()).expect("an image");
        assert_eq!(media_type, "image/png");
    }

    #[test]
    fn only_images_are_taken() {
        assert!(for_models(b"<svg xmlns='x'/>".to_vec()).is_err());
        let mut broken = png(9_000, 90);
        broken.truncate(60);
        assert!(for_models(broken).is_err());
    }

    #[test]
    fn pictures_fit_into_messages() {
        let small = png(20, 10);
        let shown = picture("a.png", small.clone(), PICTURES).expect("a picture");
        assert_eq!((shown.data, shown.media_type), (small, "image/png"));
        let shown = picture("b.png", png(3_000, 300), PICTURES).expect("a picture");
        let scaled = image::load_from_memory(&shown.data).expect("an image");
        assert_eq!(scaled.width(), 1_024);
        assert!(picture("c.txt", b"text".to_vec(), PICTURES).is_none());
    }

    #[test]
    fn file_names_are_no_paths() {
        assert_eq!(file_name("../a/b.txt"), "_a_b.txt");
        assert_eq!(file_name("a\nb.png"), "a b.png");
        assert_eq!(file_name(".."), "attachment");
        assert_eq!(file_name("[teams] x.png"), "[user-typed teams] x.png");
    }
}

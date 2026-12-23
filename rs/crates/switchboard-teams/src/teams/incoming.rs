//! Attachments of messages people write. Teams hands bots the pictures in a message; files are only named, since they
//! lie in the team's SharePoint, which Switchboard cannot open.

use super::{
    activity::{ADAPTIVE_CARD, Attachment},
    connector::Connector,
};
use crate::{attachments::IncomingAttachment, platform::PlatformError};

pub async fn read(
    connector: &Connector,
    attachments: &[Attachment],
    max_bytes: usize,
) -> Vec<IncomingAttachment> {
    let mut incoming = Vec::new();
    for attachment in attachments {
        let declared = attachment.content_type.as_deref().unwrap_or_default();
        // the message itself as HTML, and cards of other apps
        if declared.starts_with("text/html") || declared == ADAPTIVE_CARD {
            continue;
        }
        let is_image = declared.starts_with("image/");
        let number = incoming.len() + 1;
        let name = attachment.name.clone().unwrap_or_else(|| {
            if is_image {
                format!("image-{number}.png")
            } else {
                "attachment".to_owned()
            }
        });
        let url = attachment.content_url.as_deref().filter(|_| is_image);
        incoming.push(match url {
            Some(url) => download(connector, name, declared, url, max_bytes).await,
            None => IncomingAttachment {
                name,
                media_type: declared.to_owned(),
                content: Err("Switchboard cannot open files in SharePoint"),
            },
        });
    }
    incoming
}

async fn download(
    connector: &Connector,
    name: String,
    declared: &str,
    url: &str,
    max_bytes: usize,
) -> IncomingAttachment {
    let content = match connector.download(url, max_bytes).await {
        Ok(fetched) => Ok(fetched.data),
        Err(PlatformError::TooLarge) => Err("too large"),
        Err(error) => {
            tracing::warn!(%error, "attachment not downloaded");
            Err("could not be fetched")
        }
    };
    IncomingAttachment {
        name,
        media_type: declared.to_owned(),
        content,
    }
}

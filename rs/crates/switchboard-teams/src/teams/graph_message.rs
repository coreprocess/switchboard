//! Graph's channel messages as thread messages: HTML becomes Markdown, cards come as attachments, images as hosted
//! contents.

use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::Deserialize;
use time::OffsetDateTime;

use super::{activity::ADAPTIVE_CARD, html::to_markdown};
use crate::{
    moment::parse_iso,
    platform::{Author, CardJson, ImageRef, PlatformError, PlatformResult, ThreadMessage},
};

#[derive(Debug, Clone, Deserialize)]
pub struct GraphPage {
    pub value: Vec<GraphMessage>,
    #[serde(rename = "@odata.nextLink")]
    pub next_link: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphMessage {
    pub id: String,
    message_type: Option<String>,
    created_date_time: String,
    deleted_date_time: Option<String>,
    subject: Option<String>,
    from: Option<From>,
    body: Option<Body>,
    attachments: Option<Vec<Attachment>>,
    /// Only when listing threads.
    pub replies: Option<Vec<Self>>,
}

#[derive(Debug, Clone, Deserialize)]
struct From {
    user: Option<User>,
    application: Option<Application>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct User {
    id: Option<String>,
    display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Application {
    display_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Body {
    content_type: Option<String>,
    content: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    content_type: Option<String>,
    content: Option<String>,
    name: Option<String>,
}

/// The type of an attachment that is a file in SharePoint.
const REFERENCE: &str = "reference";

static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)<img\b[^>]*\bsrc="([^"]+)"[^>]*>"#).expect("a valid pattern")
});
static ALT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)\balt="([^"]*)""#).expect("a valid pattern"));
static MENTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)<at\b[^>]*>([^<]*)</at>").expect("a valid pattern"));
/// Stands for an image while the HTML becomes Markdown, which would escape the brackets of the marker.
static IMAGE_TOKEN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r" ?\bxsbimagex(\d+)x\b ?").expect("a valid pattern"));

impl GraphMessage {
    /// Whether people or apps wrote it (not a system event, not deleted).
    pub fn is_message(&self) -> bool {
        let written = self
            .message_type
            .as_deref()
            .is_none_or(|kind| kind.is_empty() || kind == "message");
        written && self.deleted_date_time.is_none()
    }

    pub const fn is_deleted(&self) -> bool {
        self.deleted_date_time.is_some()
    }

    /// The names of the files attached to it. They lie in the team's SharePoint, and Graph names them as references.
    pub fn files(&self) -> Vec<String> {
        self.attachments
            .iter()
            .flatten()
            .filter(|attachment| attachment.content_type.as_deref() == Some(REFERENCE))
            .map(|attachment| {
                let name = attachment.name.as_deref();
                name.unwrap_or("file").to_owned()
            })
            .collect()
    }

    pub fn created(&self) -> PlatformResult<OffsetDateTime> {
        parse_iso(&self.created_date_time)
            .ok_or_else(|| PlatformError::failed("Graph: a message without a time"))
    }

    pub fn into_thread_message(self) -> PlatformResult<ThreadMessage> {
        let at = self.created()?;
        let files = self.files();
        let cards = self
            .attachments
            .iter()
            .flatten()
            .filter(|attachment| attachment.content_type.as_deref() == Some(ADAPTIVE_CARD))
            .filter_map(Attachment::card)
            .collect();
        let (text, images) = self.body.map(Body::into_text).unwrap_or_default();
        let (user, application) = self
            .from
            .map_or((None, None), |from| (from.user, from.application));
        let author = match user {
            Some(user) => Author::Person {
                name: user.display_name.unwrap_or_else(|| "unknown".to_owned()),
                aad_object_id: user.id.filter(|id| !id.is_empty()),
            },
            None => Author::App {
                name: application
                    .and_then(|application| application.display_name)
                    .unwrap_or_else(|| "app".to_owned()),
            },
        };
        Ok(ThreadMessage {
            message_id: self.id,
            at,
            author,
            subject: self.subject.filter(|subject| !subject.is_empty()),
            text,
            cards,
            images,
            files,
        })
    }
}

impl Attachment {
    fn card(&self) -> Option<CardJson> {
        serde_json::from_str(self.content.as_deref()?).ok()
    }
}

impl Body {
    fn into_text(self) -> (String, Vec<ImageRef>) {
        let html = self.content.unwrap_or_default();
        let mut images: Vec<ImageRef> = Vec::new();
        let without_images = IMAGE.replace_all(&html, |tag: &Captures<'_>| {
            let name = ALT
                .captures(&tag[0])
                .map(|alt| alt[1].to_owned())
                .filter(|alt| !alt.is_empty())
                .unwrap_or_else(|| format!("image {}", images.len() + 1));
            images.push(ImageRef {
                reference: tag[1].replace("&amp;", "&"),
                name,
            });
            format!(" xsbimagex{}x ", images.len() - 1)
        });
        let with_mentions = MENTION.replace_all(&without_images, "@$1");
        let text = if self.content_type.as_deref() == Some("html") {
            to_markdown(&with_mentions)
        } else {
            with_mentions.trim().to_owned()
        };
        (name_images(&text, &images), images)
    }
}

/// Puts the images' names where their tokens are.
fn name_images(text: &str, images: &[ImageRef]) -> String {
    IMAGE_TOKEN
        .replace_all(text, |token: &Captures<'_>| {
            let whole = &token[0];
            let Some(image) = token[1]
                .parse::<usize>()
                .ok()
                .and_then(|index| images.get(index))
            else {
                return whole.to_owned();
            };
            let place = token.get(0).map_or(0..0, |found| found.range());
            // the spaces around the token separate it from words; at the start or end of a line they go
            let line_before = text[..place.start]
                .chars()
                .next_back()
                .is_none_or(|c| c == '\n');
            let line_after = text[place.end..].chars().next().is_none_or(|c| c == '\n');
            let before = if whole.starts_with(' ') && !line_before {
                " "
            } else {
                ""
            };
            let after = if whole.ends_with(' ') && !line_after {
                " "
            } else {
                ""
            };
            format!("{before}[image: {}]{after}", image.name)
        })
        .into_owned()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn read(message: Value) -> ThreadMessage {
        let mut full = json!({ "id": "1", "createdDateTime": "2026-10-31T10:00:00.5Z" });
        full.as_object_mut()
            .expect("an object")
            .extend(message.as_object().cloned().expect("an object"));
        serde_json::from_value::<GraphMessage>(full)
            .expect("a message")
            .into_thread_message()
            .expect("a message")
    }

    #[test]
    fn html_becomes_markdown_with_named_images() {
        let message = read(json!({
            "subject": "Outage",
            "from": { "user": { "id": "u-1", "displayName": "Jane" } },
            "body": {
                "contentType": "html",
                "content": "<p>Hi <at id=\"0\">Otto</at>, see <b>this</b>:</p>\
                    <img alt=\"chart\" src=\"https://graph.microsoft.com/x/$value\"> \
                    <p>and <img src=\"https://graph.microsoft.com/y/$value\"> too</p>",
            },
        }));
        assert_eq!(
            message.text,
            "Hi @Otto, see **this**:\n\n[image: chart]\n\nand [image: image 2] too"
        );
        assert_eq!(message.images.len(), 2);
        assert_eq!(
            message.images[0].reference,
            "https://graph.microsoft.com/x/$value"
        );
        assert_eq!(message.subject.as_deref(), Some("Outage"));
        assert_eq!(
            message.author,
            Author::Person {
                name: "Jane".to_owned(),
                aad_object_id: Some("u-1".to_owned()),
            }
        );
    }

    #[test]
    fn cards_and_files_are_attachments() {
        let message = read(json!({
            "from": { "application": { "displayName": "Switchboard" } },
            "body": { "contentType": "text", "content": "" },
            "attachments": [
                { "contentType": ADAPTIVE_CARD, "content": "{\"type\":\"AdaptiveCard\"}" },
                { "contentType": ADAPTIVE_CARD, "content": "broken" },
                { "contentType": "reference", "name": "plan.docx" },
            ],
        }));
        assert_eq!(message.cards.len(), 1);
        assert_eq!(message.files, ["plan.docx"]);
        assert_eq!(
            message.author,
            Author::App {
                name: "Switchboard".to_owned()
            }
        );
    }
}

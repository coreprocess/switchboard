//! The Bot Framework's connector: posting and changing messages and reacting to them, with the bot's identity. Its address
//! comes with the activities, so only Microsoft's hosts are called.

use std::sync::Arc;

use base64::{Engine, prelude::BASE64_STANDARD};
use reqwest::{Client, Method, RequestBuilder, Response, StatusCode, header::CONTENT_LENGTH};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use switchboard_core::azure::TokenSource;
use url::Url;

use super::{
    activity::ADAPTIVE_CARD,
    hosts::Hosts,
    http::{Retries, call_failed, read_limited, refused},
};
use crate::{
    platform::{Fetched, Mention, Outbound, Picture, PlatformError, PlatformResult},
    store::teams::Team,
};

const SCOPE: &str = "https://api.botframework.com/.default";
const SERVICE: &str = "Teams";
const MAX_ERROR_BYTES: usize = 64 * 1024;

#[derive(Debug, Deserialize)]
struct Created {
    id: String,
}

#[derive(Debug, Deserialize)]
struct ErrorBody {
    error: ErrorDetail,
}

#[derive(Debug, Deserialize)]
struct ErrorDetail {
    code: String,
}

/// `<at>` tags take plain text; Teams shows it as the mention's label.
fn at_tag(mention: &Mention) -> String {
    format!("<at>{}</at>", mention.name.replace(['<', '>', '&'], ""))
}

fn picture_attachment(picture: &Picture) -> Value {
    let data = BASE64_STANDARD.encode(&picture.data);
    json!({
        "contentType": picture.media_type,
        "contentUrl": format!("data:{};base64,{data}", picture.media_type),
        "name": picture.name,
    })
}

/// A message as the connector takes it. Mentions go on a line of their own at the end; each needs an entity with
/// the person's ID.
pub fn message_activity(content: &Outbound) -> Value {
    let (text, mentions, pictures) = match content {
        Outbound::Card(card) => {
            return json!({
                "type": "message",
                "attachments": [{ "contentType": ADAPTIVE_CARD, "content": card }],
            });
        }
        Outbound::Text {
            text,
            mentions,
            pictures,
        } => (text, mentions, pictures),
    };
    let mut activity = json!({ "type": "message", "text": text, "textFormat": "markdown" });
    if !pictures.is_empty() {
        activity["attachments"] = pictures.iter().map(picture_attachment).collect();
    }
    if mentions.is_empty() {
        return activity;
    }
    let tags: Vec<String> = mentions.iter().map(at_tag).collect();
    let entities: Vec<Value> = mentions
        .iter()
        .map(|mention| {
            json!({
                "type": "mention",
                "text": at_tag(mention),
                "mentioned": { "id": mention.id, "name": mention.name },
            })
        })
        .collect();
    activity["text"] = format!("{text}\n\n{}", tags.join(" ")).into();
    activity["entities"] = entities.into();
    activity
}

pub struct Connector {
    http: Client,
    tokens: Arc<dyn TokenSource>,
    hosts: Hosts,
    retries: Retries,
}

impl Connector {
    pub fn new(http: Client, tokens: Arc<dyn TokenSource>, hosts: Hosts, retries: Retries) -> Self {
        Self {
            http,
            tokens,
            hosts,
            retries,
        }
    }

    pub fn allows(&self, service_url: &str) -> bool {
        Url::parse(service_url).is_ok_and(|url| self.hosts.services(&url))
    }

    fn url(&self, service_url: &str, path: &[&str]) -> PlatformResult<Url> {
        let allowed = Url::parse(service_url)
            .ok()
            .filter(|url| self.hosts.services(url));
        let mut url =
            allowed.ok_or_else(|| PlatformError::failed("the service URL is not allowed"))?;
        url.path_segments_mut()
            .map_err(|()| PlatformError::failed("the service URL is not allowed"))?
            .pop_if_empty()
            .extend(path);
        Ok(url)
    }

    async fn authorized(&self, method: Method, url: Url) -> PlatformResult<RequestBuilder> {
        let token = self.tokens.token(SCOPE).await.map_err(|error| {
            tracing::warn!(%error, "no token for the bot");
            PlatformError::failed("Switchboard could not sign in to Teams")
        })?;
        Ok(self.http.request(method, url).bearer_auth(token))
    }

    /// Carries out a call. Only throttled ones are repeated: the connector did nothing with them, while any other
    /// failure may have come after the message was posted.
    async fn call(
        &self,
        method: Method,
        url: Url,
        body: Option<&Value>,
    ) -> PlatformResult<Response> {
        let mut attempt = 0;
        loop {
            let mut request = self.authorized(method.clone(), url.clone()).await?;
            if let Some(body) = body {
                request = request.json(body);
            } else if method == Method::PUT {
                // servers refuse one that does not say it is empty
                request = request.header(CONTENT_LENGTH, 0);
            }
            let response = request
                .send()
                .await
                .map_err(|error| call_failed(SERVICE, error))?;
            let status = response.status();
            let throttled = matches!(
                status,
                StatusCode::TOO_MANY_REQUESTS | StatusCode::PRECONDITION_FAILED
            );
            if throttled && attempt < self.retries.count {
                self.retries.wait(attempt, Some(&response)).await;
                attempt += 1;
                continue;
            }
            if status.is_success() {
                return Ok(response);
            }
            let body = read_limited(SERVICE, response, MAX_ERROR_BYTES).await;
            let code = body
                .ok()
                .and_then(|body| serde_json::from_slice::<ErrorBody>(&body.data).ok())
                .map(|body| body.error.code);
            if status == StatusCode::NOT_FOUND
                || code.as_deref() == Some("ActivityDeletedInConversation")
            {
                return Err(PlatformError::MessageGone);
            }
            tracing::debug!(%status, code, "connector call refused");
            return Err(refused(SERVICE, status));
        }
    }

    async fn created(response: Response) -> PlatformResult<String> {
        let created: Created = response
            .json()
            .await
            .map_err(|error| call_failed(SERVICE, error))?;
        Ok(created.id)
    }

    /// Starts a thread in a channel; returns its conversation ID.
    pub async fn create_conversation(
        &self,
        team: &Team,
        channel_id: &str,
        activity: &Value,
    ) -> PlatformResult<String> {
        let url = self.url(&team.service_url, &["v3", "conversations"])?;
        let body = json!({
            "isGroup": true,
            "bot": { "id": team.bot_id },
            "tenantId": team.tenant_id,
            "channelData": { "channel": { "id": channel_id }, "tenant": { "id": team.tenant_id } },
            "activity": activity,
        });
        match self.call(Method::POST, url, Some(&body)).await {
            Ok(response) => Self::created(response).await,
            // the channel, not a message
            Err(PlatformError::MessageGone) => Err(refused(SERVICE, StatusCode::NOT_FOUND)),
            Err(error) => Err(error),
        }
    }

    /// Posts into a conversation, as an answer to `reply_to` if given; returns the new message's ID.
    pub async fn send(
        &self,
        service_url: &str,
        conversation_id: &str,
        reply_to: Option<&str>,
        activity: &Value,
    ) -> PlatformResult<String> {
        let path = ["v3", "conversations", conversation_id, "activities"];
        let path: Vec<&str> = path.into_iter().chain(reply_to).collect();
        let url = self.url(service_url, &path)?;
        Self::created(self.call(Method::POST, url, Some(activity)).await?).await
    }

    pub async fn update(
        &self,
        service_url: &str,
        conversation_id: &str,
        message_id: &str,
        activity: &Value,
    ) -> PlatformResult<()> {
        let path = [
            "v3",
            "conversations",
            conversation_id,
            "activities",
            message_id,
        ];
        let url = self.url(service_url, &path)?;
        self.call(Method::PUT, url, Some(activity)).await?;
        Ok(())
    }

    /// Adds a reaction to a message, or takes it away.
    pub async fn react(
        &self,
        service_url: &str,
        conversation_id: &str,
        message_id: &str,
        reaction: &str,
        remove: bool,
    ) -> PlatformResult<()> {
        let path = [
            "v3",
            "conversations",
            conversation_id,
            "activities",
            message_id,
            "reactions",
            reaction,
        ];
        let url = self.url(service_url, &path)?;
        let method = if remove { Method::DELETE } else { Method::PUT };
        self.call(method, url, None).await?;
        Ok(())
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        service_url: &str,
        path: &[&str],
    ) -> PlatformResult<T> {
        let url = self.url(service_url, path)?;
        let response = self.call(Method::GET, url, None).await?;
        response
            .json()
            .await
            .map_err(|error| call_failed(SERVICE, error))
    }

    /// Downloads an attachment Teams serves with the bot's token; other hosts are refused.
    pub async fn download(&self, content_url: &str, max_bytes: usize) -> PlatformResult<Fetched> {
        let url = Url::parse(content_url)
            .ok()
            .filter(|url| self.hosts.attachments(url))
            .ok_or_else(|| PlatformError::failed("the attachment's host is not allowed"))?;
        let response = self.call(Method::GET, url, None).await?;
        read_limited(SERVICE, response, max_bytes).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_are_tags_and_entities_and_pictures_come_along() {
        let activity = message_activity(&Outbound::Text {
            text: "Please look".to_owned(),
            mentions: vec![Mention {
                id: "id-1".to_owned(),
                name: "Ops <lead>".to_owned(),
            }],
            pictures: vec![Picture {
                name: "chart.png".to_owned(),
                media_type: "image/png",
                data: vec![1, 2, 3],
            }],
        });
        assert_eq!(activity["text"], "Please look\n\n<at>Ops lead</at>");
        assert_eq!(activity["entities"][0]["text"], "<at>Ops lead</at>");
        assert_eq!(activity["entities"][0]["mentioned"]["id"], "id-1");
        assert_eq!(
            activity["attachments"][0]["contentUrl"],
            "data:image/png;base64,AQID"
        );
    }
}

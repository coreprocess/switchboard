//! Teams behind the platform port: posting through the Bot Framework, reading threads through Graph. What is
//! particular to Teams (channel names, attachments of activities, answers to commands) is below.

use std::sync::LazyLock;

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use regex::Regex;
use serde::Deserialize;
use url::{Url, form_urlencoded};

use super::{
    activity::{Activity, split_conversation_id},
    connector::{Connector, message_activity},
    graph::{Graph, extended, within},
    graph_message::GraphMessage,
};
use crate::{
    moment::system_now,
    platform::{
        ChannelPlatform, ChannelRef, Fetched, ImageRef, Outbound, PlatformError, PlatformResult,
        PostedThread, ThreadMessages, ThreadPage, ThreadSummary,
    },
    store::{Store, bindings::Team},
};

const THREADS_PER_PAGE: &str = "20";
const REPLIES_PER_PAGE: &str = "50";

static MESSAGE_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{1,20}$").expect("a valid pattern"));

const READ_ACCESS_HELP: &str = "Teams no longer grants Switchboard the permission to read this team’s channel \
    messages (`ChannelMessage.Read.Group`); this happens, for example, when the app is updated in place. Until it \
    is restored, messages without @Switchboard do not reach the agents, agents cannot list or read threads, and \
    agents taking over a thread start without its earlier messages.\n\n\
    **To fix it**, a team owner installs the app again: **Manage team → Apps**, remove Switchboard, then \
    **Upload a custom app** there, choose the app package, select **Add** and accept the permissions.";

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TeamDetails {
    name: Option<String>,
    aad_group_id: Option<String>,
}

#[derive(Debug, Deserialize)]
struct TeamChannels {
    conversations: Vec<TeamChannel>,
}

#[derive(Debug, Deserialize)]
struct TeamChannel {
    id: String,
    name: Option<String>,
}

/// A channel as Teams lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelInfo {
    pub name: Option<String>,
    /// Private and shared channels are missing in the team's list.
    pub listed: bool,
}

pub struct TeamsPlatform {
    store: Store,
    connector: Connector,
    graph: Graph,
}

fn database(error: sqlx::Error) -> PlatformError {
    tracing::warn!(%error, "team not read");
    PlatformError::failed("an internal error")
}

fn thread_id(channel: &ChannelRef, root_id: &str) -> String {
    format!("{};messageid={root_id}", channel.channel_id)
}

impl TeamsPlatform {
    pub const fn new(store: Store, connector: Connector, graph: Graph) -> Self {
        Self {
            store,
            connector,
            graph,
        }
    }

    pub const fn connector(&self) -> &Connector {
        &self.connector
    }

    async fn team(&self, team_id: &str) -> PlatformResult<Team> {
        self.store
            .team(team_id)
            .await
            .map_err(database)?
            .ok_or_else(|| {
                PlatformError::failed(
                    "Switchboard has not seen this team yet: add the app to the team or mention it once",
                )
            })
    }

    /// The channel's Graph URL, which every URL the bot's token goes to must lie within, and the team. The team's
    /// group is looked up once through the Bot Framework and kept.
    async fn channel_scope(&self, channel: &ChannelRef) -> PlatformResult<(Url, Team)> {
        let mut team = self.team(&channel.team_id).await?;
        let group_id = match team.group_id.take() {
            Some(group_id) => group_id,
            None => self.look_up_group(&team).await?,
        };
        let scope = self.graph.channel_url(&group_id, &channel.channel_id);
        team.group_id = Some(group_id);
        Ok((scope, team))
    }

    async fn look_up_group(&self, team: &Team) -> PlatformResult<String> {
        let details: TeamDetails = self
            .connector
            .get(&team.service_url, &["v3", "teams", &team.team_id])
            .await?;
        let group_id = details
            .aad_group_id
            .ok_or_else(|| PlatformError::failed("the team’s group ID is not known"))?;
        let known = Team {
            group_id: Some(group_id.clone()),
            name: details.name,
            ..team.clone()
        };
        self.store
            .remember_team(&known, system_now())
            .await
            .map_err(database)?;
        Ok(group_id)
    }

    /// The channel's display name (the General channel has none in the API), and whether the team's list has it.
    pub async fn channel_info(&self, channel: &ChannelRef) -> PlatformResult<ChannelInfo> {
        let team = self.team(&channel.team_id).await?;
        let path = ["v3", "teams", &channel.team_id, "conversations"];
        let channels: TeamChannels = self.connector.get(&team.service_url, &path).await?;
        let found = channels
            .conversations
            .into_iter()
            .find(|known| known.id == channel.channel_id);
        Ok(match found {
            None => ChannelInfo {
                name: None,
                listed: false,
            },
            Some(found) => ChannelInfo {
                name: found.name.or_else(|| {
                    (channel.channel_id == channel.team_id).then(|| "General".to_owned())
                }),
                listed: true,
            },
        })
    }

    /// Answers an activity where it was sent, also outside of channels.
    pub async fn answer(&self, activity: &Activity, content: &Outbound) -> PlatformResult<()> {
        let (Some(service_url), Some(conversation_id)) =
            (&activity.service_url, &activity.conversation.id)
        else {
            return Err(PlatformError::failed("the activity names no conversation"));
        };
        self.connector
            .send(
                service_url,
                conversation_id,
                activity.id.as_deref(),
                &message_activity(content),
            )
            .await?;
        Ok(())
    }

    /// A thread's replies, page by page until at least `max` are read; `true` when Graph has further pages.
    async fn replies(
        &self,
        scope: &Url,
        thread: &Url,
        max: usize,
    ) -> PlatformResult<(Vec<GraphMessage>, bool)> {
        let mut first = extended(thread, &["replies"]);
        first.set_query(Some(&format!("$top={REPLIES_PER_PAGE}")));
        let mut next = Some(first);
        let mut replies = Vec::new();
        while let Some(url) = next.take_if(|_| replies.len() < max) {
            let page = self.graph.page(scope, &url).await?;
            replies.extend(page.value);
            next = page.next_link.as_deref().map(parse_link).transpose()?;
        }
        Ok((replies, next.is_some()))
    }
}

fn parse_link(link: &str) -> PlatformResult<Url> {
    Url::parse(link).map_err(|_| PlatformError::failed("Graph: the next page has no valid link"))
}

fn link(team: Option<&Team>, channel: &ChannelRef, root_id: &str, message_id: &str) -> String {
    let mut query = form_urlencoded::Serializer::new(String::new());
    query.append_pair("parentMessageId", root_id);
    if let Some(team) = team {
        query.append_pair("tenantId", &team.tenant_id);
        if let Some(group_id) = &team.group_id {
            query.append_pair("groupId", group_id);
        }
    }
    let channel_id: String =
        form_urlencoded::byte_serialize(channel.channel_id.as_bytes()).collect();
    format!(
        "https://teams.microsoft.com/l/message/{channel_id}/{message_id}?{}",
        query.finish()
    )
}

/// Graph lists threads with their replies; the latest of them all is the thread's activity.
fn summary(
    team: &Team,
    channel: &ChannelRef,
    mut root: GraphMessage,
) -> PlatformResult<ThreadSummary> {
    let replies = root.replies.take().unwrap_or_default();
    let mut last_activity = root.created()?;
    for reply in &replies {
        last_activity = last_activity.max(reply.created()?);
    }
    Ok(ThreadSummary {
        url: link(Some(team), channel, &root.id, &root.id),
        root_id: root.id.clone(),
        reply_count: replies.iter().filter(|reply| reply.is_message()).count(),
        last_activity,
        root: root.into_thread_message()?,
    })
}

/// Opaque cursors for agents; they carry a Graph link that is checked against the channel before use.
fn decode_cursor(scope: &Url, cursor: &str) -> Option<Url> {
    let link = String::from_utf8(BASE64_URL_SAFE_NO_PAD.decode(cursor).ok()?).ok()?;
    Url::parse(&link).ok().filter(|url| within(scope, url))
}

#[async_trait]
impl ChannelPlatform for TeamsPlatform {
    async fn post_thread(
        &self,
        channel: &ChannelRef,
        content: &Outbound,
    ) -> PlatformResult<PostedThread> {
        let team = self.team(&channel.team_id).await?;
        let conversation_id = self
            .connector
            .create_conversation(&team, &channel.channel_id, &message_activity(content))
            .await?;
        let (_, root_id) = split_conversation_id(&conversation_id);
        let root_id = root_id
            .ok_or_else(|| PlatformError::failed("Teams did not return the new thread’s ID"))?;
        Ok(PostedThread {
            root_id: root_id.to_owned(),
            url: link(Some(&team), channel, root_id, root_id),
        })
    }

    async fn reply(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        content: &Outbound,
    ) -> PlatformResult<String> {
        let team = self.team(&channel.team_id).await?;
        self.connector
            .send(
                &team.service_url,
                &thread_id(channel, root_id),
                None,
                &message_activity(content),
            )
            .await
    }

    async fn update(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        content: &Outbound,
    ) -> PlatformResult<()> {
        let team = self.team(&channel.team_id).await?;
        let mut activity = message_activity(content);
        activity["id"] = message_id.into();
        self.connector
            .update(
                &team.service_url,
                &thread_id(channel, root_id),
                message_id,
                &activity,
            )
            .await
    }

    async fn delete(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> PlatformResult<()> {
        let team = self.team(&channel.team_id).await?;
        self.connector
            .delete(&team.service_url, &thread_id(channel, root_id), message_id)
            .await
    }

    async fn message_url(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> PlatformResult<String> {
        let team = self.store.team(&channel.team_id).await.map_err(database)?;
        Ok(link(team.as_ref(), channel, root_id, message_id))
    }

    async fn list_threads(
        &self,
        channel: &ChannelRef,
        cursor: Option<&str>,
    ) -> PlatformResult<ThreadPage> {
        let (scope, team) = self.channel_scope(channel).await?;
        let url = match cursor {
            Some(cursor) => decode_cursor(&scope, cursor).ok_or(PlatformError::InvalidCursor)?,
            None => {
                let mut first = extended(&scope, &["messages"]);
                first.set_query(Some(&format!("$top={THREADS_PER_PAGE}&$expand=replies")));
                first
            }
        };
        let page = self.graph.page(&scope, &url).await?;
        let threads = page
            .value
            .into_iter()
            .filter(GraphMessage::is_message)
            .map(|root| summary(&team, channel, root))
            .collect::<PlatformResult<_>>()?;
        Ok(ThreadPage {
            threads,
            cursor: page
                .next_link
                .map(|link| BASE64_URL_SAFE_NO_PAD.encode(link)),
        })
    }

    async fn thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
    ) -> PlatformResult<Option<ThreadSummary>> {
        // Teams message IDs are numbers; anything else (other platforms' IDs, dot segments) is no thread here
        if !MESSAGE_ID.is_match(root_id) {
            return Ok(None);
        }
        let (scope, team) = self.channel_scope(channel).await?;
        let thread = extended(&scope, &["messages", root_id]);
        let root = self.graph.message(&scope, &thread).await?;
        let Some(mut root) = root.filter(|root| root.is_message() && root.id == root_id) else {
            return Ok(None);
        };
        // Graph expands replies only when listing threads; one message's replies come from their own endpoint
        let (replies, _) = self.replies(&scope, &thread, usize::MAX).await?;
        root.replies = Some(replies);
        summary(&team, channel, root).map(Some)
    }

    async fn read_thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        limit: usize,
    ) -> PlatformResult<ThreadMessages> {
        let (scope, _) = self.channel_scope(channel).await?;
        let thread = extended(&scope, &["messages", root_id]);
        let root = self
            .graph
            .message(&scope, &thread)
            .await?
            .ok_or_else(|| PlatformError::failed("the thread was not found"))?;
        // system events and deleted messages are read too
        let (replies, more) = self.replies(&scope, &thread, limit * 2).await?;
        let mut messages = std::iter::once(root)
            .chain(replies)
            .filter(GraphMessage::is_message)
            .map(GraphMessage::into_thread_message)
            .collect::<PlatformResult<Vec<_>>>()?;
        messages.sort_by_key(|message| message.at);
        let surplus = messages.len().saturating_sub(limit);
        Ok(ThreadMessages {
            messages: messages.split_off(surplus),
            truncated: surplus > 0 || more,
        })
    }

    async fn fetch_image(
        &self,
        channel: &ChannelRef,
        image: &ImageRef,
        max_bytes: usize,
    ) -> PlatformResult<Fetched> {
        let (scope, _) = self.channel_scope(channel).await?;
        let url = Url::parse(&image.reference)
            .map_err(|_| PlatformError::failed("the image has no valid address"))?;
        self.graph.bytes(&scope, &url, max_bytes).await
    }

    /// Reads the channel's latest thread, which needs the same permission as every other read.
    async fn can_read(&self, channel: &ChannelRef) -> PlatformResult<bool> {
        let (scope, _) = self.channel_scope(channel).await?;
        let mut url = extended(&scope, &["messages"]);
        url.set_query(Some("$top=1"));
        match self.graph.page(&scope, &url).await {
            Ok(_) => Ok(true),
            Err(PlatformError::ReadDenied) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn read_access_help(&self) -> &'static str {
        READ_ACCESS_HELP
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_the_message_in_its_thread() {
        let channel = ChannelRef {
            team_id: "19:team@thread.tacv2".to_owned(),
            channel_id: "19:ops@thread.tacv2".to_owned(),
        };
        let team = Team {
            team_id: channel.team_id.clone(),
            tenant_id: "00000000-0000-0000-0000-000000000001".to_owned(),
            service_url: "https://smba.trafficmanager.net/emea/".to_owned(),
            bot_id: "28:bot".to_owned(),
            group_id: Some("group".to_owned()),
            name: None,
        };
        assert_eq!(
            link(Some(&team), &channel, "1", "2"),
            "https://teams.microsoft.com/l/message/19%3Aops%40thread.tacv2/2?parentMessageId=1\
             &tenantId=00000000-0000-0000-0000-000000000001&groupId=group"
        );
    }
}

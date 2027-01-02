//! Teams behind the platform port: posting through the Bot Framework, reading threads through Graph.

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde::Deserialize;
use url::{Url, form_urlencoded};

use super::{
    activity::{Activity, split_conversation_id},
    connector::{Connector, message_activity},
    graph::{Graph, extended, within},
    graph_message::GraphMessage,
    limits::{self, message_number as number},
};
use crate::{
    platform::{
        CardJson, ChannelPlatform, ChannelRef, Fetched, ImageLimits, ImageRef, ListedChannel,
        Outbound, PlatformError, PlatformResult, ThreadMessages, ThreadPage, ThreadSummary,
    },
    store::{Store, teams::Team},
};

const THREADS_PER_PAGE: &str = "20";
const REPLIES_PER_PAGE: &str = "50";

const READ_ACCESS_HELP: &str = "Teams no longer grants Switchboard the permission to read this team’s channel \
    messages (`ChannelMessage.Read.Group`); this happens, for example, when the app is updated in place. Until it \
    is restored, messages without @Switchboard do not reach the agents, and agents cannot read threads.\n\n\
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

    /// The channel's Graph URL, which every URL the bot's token goes to must lie within. The team's group is looked up
    /// once through the Bot Framework and kept.
    async fn channel_scope(&self, channel: &ChannelRef) -> PlatformResult<Url> {
        let mut team = self.team(&channel.team_id).await?;
        let group_id = match team.group_id.take() {
            Some(group_id) => group_id,
            None => self.look_up_group(&team).await?,
        };
        Ok(self.graph.channel_url(&group_id, &channel.channel_id))
    }

    async fn look_up_group(&self, team: &Team) -> PlatformResult<String> {
        let details: TeamDetails = self
            .connector
            .get(&team.service_url, &["v3", "teams", &team.team_id])
            .await?;
        let group_id = details
            .aad_group_id
            .ok_or_else(|| PlatformError::failed("the team’s group ID is not known"))?;
        self.store
            .set_team_details(&team.team_id, &group_id, details.name.as_deref())
            .await
            .map_err(database)?;
        Ok(group_id)
    }

    /// Answers an activity where it was sent, also outside of channels. A click is no message one could answer, so the
    /// answer to it only comes into its thread.
    /// The names of the files of a message in a channel. Teams tells a bot nothing of them with the message; Graph
    /// names them. A message Graph does not show has none.
    pub async fn files_of(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
    ) -> PlatformResult<Vec<String>> {
        if number(root_id).is_none() || number(message_id).is_none() {
            return Ok(Vec::new());
        }
        let scope = self.channel_scope(channel).await?;
        let thread = extended(&scope, &["messages", root_id]);
        let url = if message_id == root_id {
            thread
        } else {
            extended(&thread, &["replies", message_id])
        };
        let message = self.graph.message(&scope, &url).await?;
        Ok(message
            .filter(GraphMessage::is_message)
            .map(|message| message.files())
            .unwrap_or_default())
    }

    pub async fn answer(&self, activity: &Activity, content: &Outbound) -> PlatformResult<()> {
        let (Some(service_url), Some(conversation_id)) =
            (&activity.service_url, &activity.conversation.id)
        else {
            return Err(PlatformError::failed("the activity names no conversation"));
        };
        let message_id = activity.id.as_deref().filter(|_| !activity.is_invoke());
        self.connector
            .send(
                service_url,
                conversation_id,
                message_id,
                &message_activity(content),
            )
            .await?;
        Ok(())
    }

    /// A thread's replies, newest first, page by page until `max` of them are messages before `before`; `true` when
    /// Graph has further pages.
    async fn replies(
        &self,
        scope: &Url,
        thread: &Url,
        before: u64,
        max: usize,
    ) -> PlatformResult<(Vec<GraphMessage>, bool)> {
        let mut first = extended(thread, &["replies"]);
        first.set_query(Some(&format!("$top={REPLIES_PER_PAGE}")));
        let mut next = Some(first);
        let mut replies = Vec::new();
        while let Some(url) = next.take_if(|_| replies.len() < max) {
            let page = self.graph.page(scope, &url).await?;
            replies.extend(page.value.into_iter().filter(|reply| {
                reply.is_message() && number(&reply.id).is_some_and(|id| id < before)
            }));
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
    format!(
        "https://teams.microsoft.com/l/message/{}/{message_id}?{}",
        encoded(&channel.channel_id),
        query.finish()
    )
}

fn encoded(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

/// Graph lists threads with their replies; the latest of them all is the thread's activity.
fn summary(mut root: GraphMessage) -> PlatformResult<ThreadSummary> {
    let replies = root.replies.take().unwrap_or_default();
    let mut last_activity = root.created()?;
    for reply in replies.iter().filter(|reply| reply.is_message()) {
        last_activity = last_activity.max(reply.created()?);
    }
    Ok(ThreadSummary {
        root_id: root.id.clone(),
        last_activity,
        root: root.into_thread_message()?,
    })
}

/// A cursor carries a Graph link, which is checked against the channel before use.
fn decode_cursor(scope: &Url, cursor: &str) -> Option<Url> {
    let link = String::from_utf8(BASE64_URL_SAFE_NO_PAD.decode(cursor).ok()?).ok()?;
    Url::parse(&link).ok().filter(|url| within(scope, url))
}

#[async_trait]
impl ChannelPlatform for TeamsPlatform {
    fn check_card(&self, card: &CardJson) -> Result<(), String> {
        limits::check_card(card)
    }

    fn split_text<'a>(&self, text: &'a str) -> Vec<&'a str> {
        limits::split_text(text)
    }

    fn picture_limits(&self) -> ImageLimits {
        limits::PICTURES
    }

    async fn post_thread(
        &self,
        channel: &ChannelRef,
        content: &Outbound,
    ) -> PlatformResult<String> {
        let team = self.team(&channel.team_id).await?;
        let conversation_id = self
            .connector
            .create_conversation(&team, &channel.channel_id, &message_activity(content))
            .await?;
        let (_, root_id) = split_conversation_id(&conversation_id);
        root_id
            .map(str::to_owned)
            .ok_or_else(|| PlatformError::failed("Teams did not return the new thread’s ID"))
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

    async fn react(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        message_id: &str,
        reaction: &str,
        remove: bool,
    ) -> PlatformResult<()> {
        let team = self.team(&channel.team_id).await?;
        let conversation_id = thread_id(channel, root_id);
        self.connector
            .react(
                &team.service_url,
                &conversation_id,
                message_id,
                reaction,
                remove,
            )
            .await
    }

    async fn list_channels(&self, team_id: &str) -> PlatformResult<Vec<ListedChannel>> {
        let team = self.team(team_id).await?;
        // activities do not always name their team
        if team.group_id.is_none() || team.name.is_none() {
            self.look_up_group(&team).await?;
        }
        let path = ["v3", "teams", team_id, "conversations"];
        let channels: TeamChannels = self.connector.get(&team.service_url, &path).await?;
        Ok(channels
            .conversations
            .into_iter()
            .map(|channel| ListedChannel {
                name: channel.name.unwrap_or_else(|| {
                    // the General channel has the team's ID, and no name in this list
                    let is_general = channel.id == team_id;
                    if is_general { "General" } else { "Channel" }.to_owned()
                }),
                channel_id: channel.id,
            })
            .collect())
    }

    async fn channel_url(&self, channel: &ChannelRef, name: &str) -> PlatformResult<String> {
        let team = self.team(&channel.team_id).await?;
        let mut query = form_urlencoded::Serializer::new(String::new());
        if let Some(group_id) = &team.group_id {
            query.append_pair("groupId", group_id);
        }
        query.append_pair("tenantId", &team.tenant_id);
        let name = encoded(name).replace('+', "%20");
        Ok(format!(
            "https://teams.microsoft.com/l/channel/{}/{name}?{}",
            encoded(&channel.channel_id),
            query.finish()
        ))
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
        let scope = self.channel_scope(channel).await?;
        let url = match cursor {
            Some(cursor) => decode_cursor(&scope, cursor)
                .ok_or_else(|| PlatformError::failed("the cursor is not valid"))?,
            None => {
                let mut first = extended(&scope, &["messages"]);
                first.set_query(Some(&format!("$top={THREADS_PER_PAGE}&$expand=replies")));
                first
            }
        };
        let page = self.graph.page(&scope, &url).await?;
        let (roots, others): (Vec<_>, Vec<_>) =
            page.value.into_iter().partition(GraphMessage::is_message);
        Ok(ThreadPage {
            threads: roots
                .into_iter()
                .map(summary)
                .collect::<PlatformResult<_>>()?,
            gone: others
                .into_iter()
                .filter(GraphMessage::is_deleted)
                .map(|root| root.id)
                .collect(),
            cursor: page
                .next_link
                .map(|link| BASE64_URL_SAFE_NO_PAD.encode(link)),
        })
    }

    async fn read_thread(
        &self,
        channel: &ChannelRef,
        root_id: &str,
        before: Option<&str>,
        limit: usize,
    ) -> PlatformResult<Option<ThreadMessages>> {
        let before = before.map_or(Some(u64::MAX), number);
        let (Some(root_number), Some(before)) = (number(root_id), before) else {
            return Ok(None);
        };
        let scope = self.channel_scope(channel).await?;
        let thread = extended(&scope, &["messages", root_id]);
        let root = self.graph.message(&scope, &thread).await?;
        let Some(root) = root.filter(|root| root.is_message() && root.id == root_id) else {
            return Ok(None);
        };
        let (mut found, has_more) = self.replies(&scope, &thread, before, limit).await?;
        if !has_more && root_number < before {
            found.push(root);
        }
        found.sort_by_key(|message| std::cmp::Reverse(number(&message.id)));
        let has_earlier = has_more || found.len() > limit;
        found.truncate(limit);
        Ok(Some(ThreadMessages {
            messages: found
                .into_iter()
                .rev()
                .map(GraphMessage::into_thread_message)
                .collect::<PlatformResult<_>>()?,
            has_earlier,
        }))
    }

    async fn fetch_image(
        &self,
        channel: &ChannelRef,
        image: &ImageRef,
        max_bytes: usize,
    ) -> PlatformResult<Fetched> {
        let scope = self.channel_scope(channel).await?;
        let url = Url::parse(&image.reference)
            .map_err(|_| PlatformError::failed("the image has no valid address"))?;
        self.graph.bytes(&scope, &url, max_bytes).await
    }

    /// Reads the channel's latest thread, which needs the same permission as every other read.
    async fn can_read(&self, channel: &ChannelRef) -> PlatformResult<bool> {
        let scope = self.channel_scope(channel).await?;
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

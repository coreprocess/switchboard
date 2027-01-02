//! What Teams sends, as far as Switchboard reads it. Untrusted input: parts of another shape count as absent.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;

use super::html::to_markdown;
use crate::{moment::parse_iso, platform::ChannelRef, store::text_enum};

pub const ADAPTIVE_CARD: &str = "application/vnd.microsoft.card.adaptive";

/// A part that has another shape than expected is as good as none.
fn lenient<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Activity {
    #[serde(rename = "type", deserialize_with = "lenient")]
    pub kind: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub name: Option<String>,
    #[serde(deserialize_with = "lenient")]
    timestamp: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub channel_id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub service_url: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub from: Account,
    #[serde(deserialize_with = "lenient")]
    pub recipient: Account,
    #[serde(deserialize_with = "lenient")]
    pub conversation: ConversationAccount,
    #[serde(deserialize_with = "lenient")]
    channel_data: ChannelData,
    #[serde(deserialize_with = "lenient")]
    text: Option<String>,
    #[serde(deserialize_with = "lenient")]
    entities: Vec<Entity>,
    #[serde(deserialize_with = "lenient")]
    pub attachments: Vec<Attachment>,
    /// For `installationUpdate` activities: `add`, `remove`, …
    #[serde(deserialize_with = "lenient")]
    pub action: Option<String>,
    #[serde(deserialize_with = "lenient")]
    members_removed: Vec<Account>,
    pub value: Value,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Account {
    #[serde(deserialize_with = "lenient")]
    pub id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub name: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub aad_object_id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub role: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ConversationAccount {
    #[serde(deserialize_with = "lenient")]
    pub id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    conversation_type: Option<String>,
    #[serde(deserialize_with = "lenient")]
    tenant_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct ChannelData {
    #[serde(deserialize_with = "lenient")]
    tenant: Named,
    #[serde(deserialize_with = "lenient")]
    team: Named,
    #[serde(deserialize_with = "lenient")]
    channel: Named,
    /// For `messageUpdate` activities: `editMessage`, `undeleteMessage`, …; for `conversationUpdate` activities:
    /// `channelCreated`, `teamRenamed`, …
    #[serde(deserialize_with = "lenient")]
    event_type: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Named {
    #[serde(deserialize_with = "lenient")]
    id: Option<String>,
    #[serde(deserialize_with = "lenient")]
    name: Option<String>,
    #[serde(deserialize_with = "lenient")]
    aad_group_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct Entity {
    #[serde(rename = "type", deserialize_with = "lenient")]
    kind: Option<String>,
    #[serde(deserialize_with = "lenient")]
    mentioned: Account,
    #[serde(deserialize_with = "lenient")]
    text: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Attachment {
    #[serde(deserialize_with = "lenient")]
    pub content_type: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub content_url: Option<String>,
    #[serde(deserialize_with = "lenient")]
    pub name: Option<String>,
}

/// Where an activity came from, as far as Teams tells.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origin {
    /// In lower case.
    pub tenant_id: Option<String>,
    pub is_channel: bool,
    pub conversation_id: String,
    /// The team's `19:…@thread.tacv2` ID, which Teams sends with messages and card clicks alike.
    pub team_id: Option<String>,
    /// The team's Microsoft 365 group ID; not sent with card clicks.
    pub group_id: Option<String>,
    pub team_name: Option<String>,
    pub channel_id: Option<String>,
    pub channel_name: Option<String>,
    /// Root message of the thread the activity belongs to.
    pub root_id: Option<String>,
    /// What an update is about (`editMessage` for an edited message, `channelDeleted`, …).
    pub event_type: Option<String>,
}

impl Origin {
    pub fn channel(&self) -> Option<ChannelRef> {
        if !self.is_channel {
            return None;
        }
        Some(ChannelRef {
            team_id: self.team_id.clone()?,
            channel_id: self.channel_id.clone()?,
        })
    }
}

text_enum! {
    Command {
        Status = "status",
        Help = "help",
    }
}

/// `19:…@thread.tacv2;messageid=123` → the channel's conversation and the root message's ID.
pub fn split_conversation_id(id: &str) -> (&str, Option<&str>) {
    match id.rsplit_once(";messageid=") {
        Some((channel, root)) if !channel.is_empty() && !root.is_empty() && !root.contains(';') => {
            (channel, Some(root))
        }
        _ => (id, None),
    }
}

static MENTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"<at>([^<]*)</at>").expect("a valid pattern"));

impl Activity {
    pub fn origin(&self) -> Origin {
        let data = &self.channel_data;
        let conversation_id = self.conversation.id.clone().unwrap_or_default();
        let (channel, root_id) = split_conversation_id(&conversation_id);
        let channel_id = data.channel.id.clone().or_else(|| {
            conversation_id
                .contains("@thread")
                .then(|| channel.to_owned())
        });
        Origin {
            tenant_id: data
                .tenant
                .id
                .as_ref()
                .or(self.conversation.tenant_id.as_ref())
                .map(|tenant| tenant.to_ascii_lowercase()),
            is_channel: self.conversation.conversation_type.as_deref() == Some("channel"),
            team_id: data.team.id.clone(),
            group_id: data.team.aad_group_id.clone(),
            team_name: data.team.name.clone(),
            channel_id,
            channel_name: data.channel.name.clone(),
            root_id: root_id.map(str::to_owned),
            event_type: data.event_type.clone(),
            conversation_id,
        }
    }

    pub fn is_invoke(&self) -> bool {
        self.kind.as_deref() == Some("invoke")
    }

    pub fn sent_at(&self) -> Option<OffsetDateTime> {
        parse_iso(self.timestamp.as_deref()?)
    }

    fn bot_mentions(&self) -> impl Iterator<Item = &Entity> {
        self.entities.iter().filter(|entity| {
            entity.kind.as_deref() == Some("mention")
                && entity.mentioned.id.is_some()
                && entity.mentioned.id == self.recipient.id
        })
    }

    /// Whether the bot itself was taken out of the team.
    pub fn removes_bot(&self) -> bool {
        self.recipient.id.is_some()
            && self
                .members_removed
                .iter()
                .any(|member| member.id == self.recipient.id)
    }

    pub fn mentions_bot(&self) -> bool {
        self.bot_mentions().next().is_some()
    }

    /// The message's text without the bot's mention, as Markdown; mentions of people become `@Name`.
    pub fn message_text(&self) -> String {
        let mut text = self.text.clone().unwrap_or_default();
        for mention in self
            .bot_mentions()
            .filter_map(|entity| entity.text.as_ref())
        {
            if !mention.is_empty() {
                text = text.replace(mention, "");
            }
        }
        to_markdown(&MENTION.replace_all(&text, "@$1"))
    }

    /// A command: a message that mentions the bot and consists only of the command word.
    pub fn command(&self) -> Option<Command> {
        if !self.mentions_bot() {
            return None;
        }
        let text = self.message_text().to_lowercase();
        let word = text.trim_end_matches(['.', '!', '?']).trim();
        Command::try_from(word.to_owned()).ok()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const CHANNEL: &str = "19:ops@thread.tacv2";

    fn activity(value: Value) -> Activity {
        serde_json::from_value(value).expect("activities of any shape are read")
    }

    fn mentioning(text: &str) -> Activity {
        activity(json!({
            "type": "message",
            "text": text,
            "recipient": { "id": "28:bot" },
            "entities": [{ "type": "mention", "text": "<at>Switchboard</at>", "mentioned": { "id": "28:bot" } }],
        }))
    }

    #[test]
    fn the_origin_names_team_channel_and_thread() {
        let origin = activity(json!({
            "conversation": { "id": format!("{CHANNEL};messageid=5"), "conversationType": "channel" },
            "channelData": {
                "tenant": { "id": "ABC" },
                "team": { "id": "19:team@thread.tacv2", "aadGroupId": "group", "name": "Team" },
                "channel": { "id": CHANNEL },
            },
        }))
        .origin();
        assert_eq!(origin.tenant_id.as_deref(), Some("abc"));
        assert_eq!(origin.root_id.as_deref(), Some("5"));
        assert_eq!(
            origin.channel(),
            Some(ChannelRef {
                team_id: "19:team@thread.tacv2".to_owned(),
                channel_id: CHANNEL.to_owned(),
            })
        );
    }

    #[test]
    fn the_channel_is_also_read_from_the_conversation() {
        let origin = activity(json!({
            "conversation": { "id": format!("{CHANNEL};messageid=5"), "conversationType": "channel" },
            "channelData": { "team": { "id": "19:team@thread.tacv2" } },
        }))
        .origin();
        assert_eq!(origin.channel_id.as_deref(), Some(CHANNEL));
    }

    #[test]
    fn parts_of_another_shape_are_absent() {
        let odd = activity(json!({
            "type": 5, "from": "me", "channelData": [1], "entities": { "x": 1 }, "attachments": "none",
            "conversation": { "id": 7, "conversationType": "channel" },
        }));
        assert!(odd.kind.is_none() && odd.from.id.is_none());
        assert!(odd.origin().channel().is_none());
        assert!(odd.attachments.is_empty() && !odd.mentions_bot());
    }

    #[test]
    fn a_command_is_the_only_word_after_the_mention() {
        assert_eq!(
            mentioning("<at>Switchboard</at> status").command(),
            Some(Command::Status)
        );
        assert_eq!(
            mentioning("<at>Switchboard</at>&nbsp;Help!").command(),
            None
        );
        assert_eq!(
            mentioning("<p><at>Switchboard</at>&nbsp;Help!</p>").command(),
            Some(Command::Help)
        );
        assert_eq!(
            mentioning("<at>Switchboard</at> status please").command(),
            None
        );
        assert_eq!(mentioning("<at>Switchboard</at> upgrade").command(), None);
        let mut without_mention = mentioning("status");
        without_mention.entities.clear();
        assert_eq!(without_mention.command(), None);
    }

    #[test]
    fn mentions_of_people_become_names() {
        assert_eq!(
            mentioning("<at>Switchboard</at> ask <at>Jane Doe</at>, <b>now</b>").message_text(),
            "ask @Jane Doe, **now**"
        );
    }

    #[test]
    fn conversation_ids_are_split() {
        assert_eq!(split_conversation_id("a;messageid=1"), ("a", Some("1")));
        assert_eq!(split_conversation_id("a"), ("a", None));
        assert_eq!(
            split_conversation_id("a;messageid="),
            ("a;messageid=", None)
        );
    }
}

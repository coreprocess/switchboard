//! What Teams sends, as far as Switchboard reads it. Untrusted input: parts of another shape count as absent.

use std::sync::LazyLock;

use regex::Regex;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::Value;
use time::OffsetDateTime;

use super::html::to_markdown;
use crate::{moment::parse_iso, platform::ChannelRef, store::text_enum};

pub const ADAPTIVE_CARD: &str = "application/vnd.microsoft.card.adaptive";
/// How many attachments of a message the log describes one by one.
const DESCRIBED_ATTACHMENTS: usize = 10;
const MAX_MEDIA_TYPE_CHARS: usize = 80;
/// How the HTML of a message marks the place of a file.
const FILE_MARK: &str = "<attachment";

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
    content: Value,
}

impl Attachment {
    fn html(&self) -> Option<&str> {
        let is_html = self
            .content_type
            .as_deref()
            .is_some_and(|declared| declared.starts_with("text/html"));
        self.content.as_str().filter(|_| is_html)
    }

    fn content_bytes(&self) -> usize {
        match &self.content {
            Value::Null => 0,
            Value::String(text) => text.len(),
            other => other.to_string().len(),
        }
    }

    /// Its type, the size of its content in bytes, and whether it has an address and a name.
    fn described(&self) -> String {
        let mut described = format!(
            "{}({}",
            media_type_for_log(self.content_type.as_deref()),
            self.content_bytes()
        );
        if self.content_url.is_some() {
            described.push_str(",url");
        }
        if self.name.is_some() {
            described.push_str(",name");
        }
        described.push(')');
        described
    }
}

/// A media type as the log may show it. Teams passes on what people's clients send, so only the characters of media
/// types stay, and not many of them: nothing in it ends a line or looks like another field.
fn media_type_for_log(declared: Option<&str>) -> String {
    let shown: String = declared
        .unwrap_or_default()
        .chars()
        .take(MAX_MEDIA_TYPE_CHARS)
        .map(|character| {
            if character.is_ascii_alphanumeric() || "/.+-_;=".contains(character) {
                character
            } else {
                '?'
            }
        })
        .collect();
    if shown.is_empty() {
        "none".to_owned()
    } else {
        shown
    }
}

fn file_marks(html: &str) -> usize {
    html.to_ascii_lowercase().matches(FILE_MARK).count()
}

/// What a message's attachments look like, for the log: types, sizes and counts, nothing of their content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentShape {
    pub count: usize,
    /// The first attachments, each as [`Attachment::described`].
    pub kinds: String,
    /// How often the message's text and HTML mark the place of a file.
    pub file_marks: usize,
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

    pub fn attachment_shape(&self) -> AttachmentShape {
        let html = self.attachments.iter().filter_map(Attachment::html);
        let mut kinds: Vec<String> = self
            .attachments
            .iter()
            .take(DESCRIBED_ATTACHMENTS)
            .map(Attachment::described)
            .collect();
        if self.attachments.len() > DESCRIBED_ATTACHMENTS {
            kinds.push("…".to_owned());
        }
        AttachmentShape {
            count: self.attachments.len(),
            kinds: kinds.join(", "),
            file_marks: self
                .text
                .as_deref()
                .into_iter()
                .chain(html)
                .map(file_marks)
                .sum(),
        }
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
    fn the_shape_of_attachments_names_types_sizes_and_marks_of_files() {
        let shape = activity(json!({
            "type": "message",
            "text": "see <attachment id=\"1\"></attachment>",
            "attachments": [
                { "contentType": "text/html", "content": "<p>see <ATTACHMENT id=\"1\"></attachment></p>" },
                { "contentType": "image/png", "contentUrl": "https://example.com/p.png", "name": "p.png" },
                { "contentType": ADAPTIVE_CARD, "content": { "type": "AdaptiveCard" } },
                { "content": "<attachment id=\"2\">" },
            ],
        }))
        .attachment_shape();
        assert_eq!(shape.count, 4);
        assert_eq!(
            shape.kinds,
            "text/html(43), image/png(0,url,name), application/vnd.microsoft.card.adaptive(23), none(19)"
        );
        // the text and the HTML count, the content of other attachments does not
        assert_eq!(shape.file_marks, 2);

        let none = activity(json!({ "type": "message", "text": "hello" })).attachment_shape();
        assert_eq!(
            (none.count, none.kinds.as_str(), none.file_marks),
            (0, "", 0)
        );
    }

    #[test]
    fn only_the_first_attachments_are_described() {
        let many: Vec<Value> = (0..12)
            .map(|_| json!({ "contentType": "image/png" }))
            .collect();
        let shape = activity(json!({ "attachments": many })).attachment_shape();
        assert_eq!(shape.count, 12);
        assert_eq!(
            shape.kinds.matches("image/png(0)").count(),
            DESCRIBED_ATTACHMENTS
        );
        assert!(shape.kinds.ends_with(", …"));
    }

    #[test]
    fn a_media_type_cannot_forge_the_log() {
        assert_eq!(
            media_type_for_log(Some("text/html; charset=utf-8")),
            "text/html;?charset=utf-8"
        );
        assert_eq!(
            media_type_for_log(Some("x\n2026 WARN kinds=image/png(1), y\u{1b}[0m\"")),
            "x?2026?WARN?kinds=image/png?1???y??0m?"
        );
        assert_eq!(
            media_type_for_log(Some(&"a".repeat(200))).len(),
            MAX_MEDIA_TYPE_CHARS
        );
        assert_eq!(media_type_for_log(Some("")), "none");
        assert_eq!(media_type_for_log(None), "none");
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

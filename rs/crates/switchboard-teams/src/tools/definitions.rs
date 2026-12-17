//! The tools as agents see them. Switchboard adds them to every session it creates.

use serde_json::{Value, json};
use switchboard_core::agent::Tool;

use super::{inputs::ADMIN_MESSAGE_CHARS, waits::MAX_WAIT_MINUTES};
use crate::store::{sessions::SessionKind, text_enum};

text_enum! {
    ToolName {
        SendUpdate = "send_update",
        ShowCard = "show_card",
        UpdateCard = "update_card",
        DescribeConversation = "describe_conversation",
        ListConversations = "list_conversations",
        ReadConversation = "read_conversation",
        SendToConversation = "send_to_conversation",
        StartNewConversation = "start_new_conversation",
        ConvertToConversation = "convert_to_conversation",
        Wait = "wait",
        NotifyAdmins = "notify_admins",
    }
}

const ALL: [ToolName; 11] = [
    ToolName::SendUpdate,
    ToolName::ShowCard,
    ToolName::UpdateCard,
    ToolName::DescribeConversation,
    ToolName::ListConversations,
    ToolName::ReadConversation,
    ToolName::SendToConversation,
    ToolName::StartNewConversation,
    ToolName::ConvertToConversation,
    ToolName::Wait,
    ToolName::NotifyAdmins,
];

impl ToolName {
    pub fn parse(name: &str) -> Option<Self> {
        Self::try_from(name.to_owned()).ok()
    }
}

/// The tools added to a session of this kind. Job sessions get all of them, as they can become conversations.
pub fn tools_for(kind: SessionKind) -> Vec<Tool> {
    ALL.into_iter()
        .filter(|name| kind == SessionKind::Job || *name != ToolName::ConvertToConversation)
        .map(|name| Tool::Custom {
            name: name.as_str().to_owned(),
            description: description(name),
            input_schema: input_schema(name),
        })
        .collect()
}

fn description(name: ToolName) -> String {
    let text = match name {
        ToolName::SendUpdate => {
            "Posts `text` in your own thread immediately, for progress during long work. Your final answer is \
             posted automatically at the end of the turn, so do not repeat it here. Fails while your session has \
             no conversation (a job session before `convert_to_conversation`)."
        }
        ToolName::ShowCard => {
            "Shows an Adaptive Card in your thread and returns its `card_id`. Buttons must be `Action.Execute` \
             (`Action.Submit` is rejected); put what you need to recognise the choice into the action's `verb` \
             and `data`. A click locks the card at once and you receive a `[switchboard:card]` message with the \
             verb, the data, the input values and the verified clicker; call `update_card` promptly after it, \
             which unlocks the card. Cards close for good when your session ends."
        }
        ToolName::UpdateCard => {
            "Replaces one of your cards in place with `card` and unlocks it; the new card may have new buttons or \
             none (for example to show a decision). Always call it after a `[switchboard:card]` message, also to \
             just confirm the outcome. Only cards your session showed can be updated, and closed cards cannot."
        }
        ToolName::DescribeConversation => {
            "Sets the title, summary and tags of your own conversation; other sessions find conversations by them \
             (`list_conversations`). Describe your conversation early and update the description whenever \
             something important changes: status, cause found, decision taken. Fields you leave out stay as they \
             are; `tags` replaces the list. Fails while your session has no conversation."
        }
        ToolName::ListConversations => {
            "Lists the threads of your channel, latest activity first, read from Teams: each with its ID, link, \
             title, summary, tags, the start of its opening post, when it was opened and last active, and whether \
             a session is active in it. Look here for an existing conversation on a topic (by tags, then titles) \
             before opening a new one. Pass `cursor` from a result to get the next page."
        }
        ToolName::ReadConversation => {
            "Reads a thread of your channel as people see it in Teams, newest messages first, annotated with \
             which session posted what, card states and clicks, and session starts and ends. Pass `cursor` from a \
             result to read older messages."
        }
        ToolName::SendToConversation => {
            "Sends `message` into another conversation of your channel: it appears there as a visible note from \
             you, and the session of that thread receives it (one is started if the thread has none). Use it to \
             bring news to where a topic already lives. Fire and forget: nothing comes back to you, not even the \
             other session's answer; read the thread later with `read_conversation` or `wait` for a message in \
             it. Not for your own conversation. `delivered: false` means the note is in the thread but its \
             session could not be reached; do not send it again blindly."
        }
        ToolName::StartNewConversation => {
            "Opens a new thread in your channel with `message` as its opening post, for a topic that should be \
             followed on its own; check `list_conversations` first whether one exists already. No session starts \
             yet: when someone replies or a session sends to it, a new session takes over the thread and receives \
             the opening post, your `briefing` (never shown in Teams) and the new message. Your own session is not \
             linked to the new thread. Returns its `conversation_id` and link."
        }
        ToolName::ConvertToConversation => {
            "Only for job (background) sessions: opens a new thread in your channel with `message` as its opening \
             post and makes your session its owner. From then on your final answers are posted there and replies \
             reach you, as in any conversation; use it when a finding needs discussion with the people in the \
             channel. Fails if your session already owns a conversation. Returns its `conversation_id` and link."
        }
        ToolName::Wait => {
            return format!(
                "Pauses your session for `minutes` (at most {MAX_WAIT_MINUTES}; call it again to wait longer). With \
                 `conversation_id` (another conversation of your channel) it ends as soon as a new message appears \
                 there. A message for you (a reply in your thread, a card click, a session message) only reaches you \
                 after your turn has ended: the wait then ends at once with `own_message`; end your turn to receive \
                 it. Returns `reason`: `timeout`, `conversation_message` (with the message in brief) or `own_message`."
            );
        }
        ToolName::NotifyAdmins => {
            "Tells the Switchboard admins about something only they can fix (an expired credential, a missing \
             permission or tool): posts `message` as a new thread in your channel and @mentions them. At most once \
             per channel and day: a later call that day posts nothing and returns the link to the earlier message. \
             Returns `posted`, and the `conversation_id` and link of the message."
        }
    };
    text.to_owned()
}

fn markdown(description: &str) -> Value {
    json!({ "type": "string", "description": format!("{description} (Markdown).") })
}

fn text(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn card() -> Value {
    json!({
        "type": "object",
        "description": "An Adaptive Card: a JSON object with \"type\": \"AdaptiveCard\" and a \"version\" Teams supports.",
    })
}

/// The fields that describe a conversation, after the given ones.
fn with_description(mut properties: Value) -> Value {
    properties["title"] = text("A short title (at most 200 characters).");
    properties["summary"] =
        text("What the conversation is about and where it stands (at most 2000 characters).");
    properties["tags"] = json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "Tags other sessions can find the conversation by, such as incident or ticket IDs.",
    });
    properties
}

fn input_schema(name: ToolName) -> Value {
    let (properties, required) = match name {
        ToolName::SendUpdate => (json!({ "text": markdown("The update") }), json!(["text"])),
        ToolName::ShowCard => (json!({ "card": card() }), json!(["card"])),
        ToolName::UpdateCard => (
            json!({ "card_id": text("The ID `show_card` returned."), "card": card() }),
            json!(["card_id", "card"]),
        ),
        ToolName::DescribeConversation => (with_description(json!({})), Value::Null),
        ToolName::ListConversations => (
            json!({
                "active_only": {
                    "type": "boolean",
                    "description": "Only conversations with an active session.",
                },
                "activity_since": text("Only conversations active at or after this time (ISO 8601)."),
                "tags": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Only conversations that have all of these tags.",
                },
                "cursor": text("The `cursor` of the previous result."),
            }),
            Value::Null,
        ),
        ToolName::ReadConversation => (
            json!({
                "conversation_id": text("The conversation to read."),
                "cursor": text("The `cursor` of the previous result."),
            }),
            json!(["conversation_id"]),
        ),
        ToolName::SendToConversation => (
            json!({
                "conversation_id": text("The conversation to send to."),
                "message": markdown("The message"),
            }),
            json!(["conversation_id", "message"]),
        ),
        ToolName::StartNewConversation => (
            with_description(json!({
                "message": markdown("The opening post of the new thread"),
                "briefing": text(
                    "Optional context for the session that will take over the thread: what you know, what to check, \
                     what is open. Not shown in Teams."
                ),
            })),
            json!(["message"]),
        ),
        ToolName::ConvertToConversation => (
            with_description(json!({ "message": markdown("The opening post of the thread") })),
            json!(["message"]),
        ),
        ToolName::Wait => (
            json!({
                "minutes": {
                    "type": "number",
                    "description": format!("How long to wait, at most {MAX_WAIT_MINUTES}."),
                },
                "conversation_id": text("Optional: end the wait when a message appears in this conversation."),
            }),
            json!(["minutes"]),
        ),
        ToolName::NotifyAdmins => (
            json!({
                "message": markdown(&format!(
                    "What is wrong and what you need (at most {ADMIN_MESSAGE_CHARS} characters)"
                )),
            }),
            json!(["message"]),
        ),
    };
    let mut schema = json!({ "type": "object", "properties": properties });
    if !required.is_null() {
        schema["required"] = required;
    }
    schema
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_job_sessions_can_become_conversations() {
        let names = |kind| -> Vec<String> {
            tools_for(kind)
                .into_iter()
                .filter_map(|tool| match tool {
                    Tool::Custom { name, .. } => Some(name),
                    _ => None,
                })
                .collect()
        };
        let job = names(SessionKind::Job);
        assert_eq!(job.len(), 11);
        assert!(job.contains(&"convert_to_conversation".to_owned()));
        let conversation = names(SessionKind::Conversation);
        assert_eq!(conversation.len(), 10);
        assert!(!conversation.contains(&"convert_to_conversation".to_owned()));
    }

    #[test]
    fn required_fields_are_described() {
        for tool in tools_for(SessionKind::Job) {
            let Tool::Custom {
                name, input_schema, ..
            } = tool
            else {
                panic!("only tools Switchboard carries out");
            };
            let required = input_schema["required"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            for field in required.iter().filter_map(Value::as_str) {
                assert!(
                    input_schema["properties"][field].is_object(),
                    "{name}: {field}"
                );
            }
        }
    }
}

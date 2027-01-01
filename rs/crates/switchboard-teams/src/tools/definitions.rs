//! The tools as models see them, and what agents are told about their place in Teams.

use serde_json::{Value, json};
use switchboard_core::{agent::Agent, model::ToolSpec, text::quoted};

use crate::store::{channels::ChannelEntry, text_enum};

text_enum! {
    ToolName {
        Reply = "teams_reply",
        OpenThread = "teams_open_thread",
        Register = "teams_register",
        Release = "teams_release",
        ListThreads = "teams_list_threads",
        ReadThread = "teams_read_thread",
        DescribeThread = "teams_describe_thread",
        React = "teams_react",
        PostCard = "teams_post_card",
        UpdateCard = "teams_update_card",
        NotifyAdmins = "teams_notify_admins",
    }
}

fn object(properties: &Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn thread_id() -> Value {
    json!({
        "type": "string",
        "description": "The thread's ID, as `thread_id` in the header of a message or from teams_list_threads.",
    })
}

fn channel_id() -> Value {
    json!({
        "type": "string",
        "description": "The channel's ID. Not needed when your crew has only one channel.",
    })
}

fn text() -> Value {
    json!({ "type": "string", "description": "The message, in Markdown." })
}

fn mentions() -> Value {
    json!({
        "type": "array",
        "description": "People to notify; Teams shows their names at the end of the message.",
        "items": object(&json!({
            "person": { "type": "string", "description": "The person's ID, as `person` in headers and messages." },
            "name": { "type": "string" },
        }), &["person", "name"]),
    })
}

fn pictures() -> Value {
    json!({
        "type": "array",
        "description": "Paths of pictures in your sandbox, which show in the message. Other files cannot be attached.",
        "items": { "type": "string" },
    })
}

fn title() -> Value {
    json!({ "type": "string", "description": "A short title for the list of threads; only agents see it." })
}

fn summary() -> Value {
    json!({
        "type": "string",
        "description": "What the thread is about and where it stands, so that nobody has to read all of it.",
    })
}

fn tags() -> Value {
    json!({ "type": "array", "description": "Words to find the thread by.", "items": { "type": "string" } })
}

fn card() -> Value {
    json!({
        "type": "object",
        "description": "An Adaptive Card (version 1.0 to 1.5, at most 25 kB). Buttons are Action.Execute with a \
                        `verb` and, if you like, `data`; Action.Submit does not work.",
    })
}

fn tool(name: ToolName, description: &str, properties: &Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.as_str().to_owned(),
        description: description.to_owned(),
        input_schema: object(properties, required),
    }
}

pub fn tools() -> Vec<ToolSpec> {
    vec![
        tool(
            ToolName::Reply,
            "Posts a message in a thread. This is how people in Teams get your answer: nothing else you write reaches \
             them. If nobody is registered for the thread, this registers you.",
            &json!({
                "thread_id": thread_id(),
                "text": text(),
                "mentions": mentions(),
                "pictures": pictures(),
                "more_follows": {
                    "type": "boolean",
                    "description": "True for an interim message: the thread still counts as waiting for your answer.",
                },
            }),
            &["thread_id"],
        ),
        tool(
            ToolName::OpenThread,
            "Starts a new thread in a channel and registers you for it.",
            &json!({
                "channel_id": channel_id(),
                "text": text(),
                "mentions": mentions(),
                "pictures": pictures(),
                "title": title(),
                "summary": summary(),
                "tags": tags(),
            }),
            &[],
        ),
        tool(
            ToolName::Register,
            "Registers you for a thread, so that you are told what people write there and may write yourself. Answers \
             with its latest messages. Only one agent can be registered; the first one gets it.",
            &json!({ "thread_id": thread_id() }),
            &["thread_id"],
        ),
        tool(
            ToolName::Release,
            "Ends your registration for a thread. Do this when someone else takes over; a thread that only rests can \
             stay registered.",
            &json!({ "thread_id": thread_id() }),
            &["thread_id"],
        ),
        tool(
            ToolName::ListThreads,
            "Lists the threads of your crew's channels, latest activity first, 20 per page: title, who is registered, \
             last activity, and since when a person waits for an answer.",
            &json!({
                "channel_id": { "type": "string", "description": "Only this channel; all of them without it." },
                "waiting": { "type": "boolean", "description": "Only threads in which a person waits for an answer." },
                "registered": {
                    "type": "string",
                    "description": "Only threads registered to: `me`, `anyone`, `nobody`, or an agent by its ID.",
                },
                "tags": { "type": "array", "description": "Only threads with all of these tags.",
                          "items": { "type": "string" } },
                "text": { "type": "string",
                          "description": "Only threads whose title, summary, tags or first words contain this." },
                "page": { "type": "integer", "minimum": 1, "description": "Default 1." },
            }),
            &[],
        ),
        tool(
            ToolName::ReadThread,
            "Reads a thread: its latest 30 messages, oldest first. You can read threads you are not registered for.",
            &json!({
                "thread_id": thread_id(),
                "before": {
                    "type": "string",
                    "description": "The ID of a message: reads the 30 messages before it.",
                },
                "with_images": {
                    "type": "boolean",
                    "description": "Puts the pictures of these messages into your sandbox.",
                },
            }),
            &["thread_id"],
        ),
        tool(
            ToolName::DescribeThread,
            "Notes title, summary and tags of a thread for your crew; people do not see them. What you leave out stays \
             as it is.",
            &json!({
                "thread_id": thread_id(),
                "title": title(),
                "summary": summary(),
                "tags": tags(),
                "no_answer_needed": {
                    "type": "boolean",
                    "description": "True when the latest messages of people need no answer: the thread no longer \
                                    counts as waiting.",
                },
            }),
            &["thread_id"],
        ),
        tool(
            ToolName::React,
            "Adds a reaction to a message, or takes yours away. People see it at the message, without a new one in the \
             thread; it can show, for example, that you have read something or are working on it. It is no answer and \
             does not register you.",
            &json!({
                "thread_id": thread_id(),
                "message_id": {
                    "type": "string",
                    "description": "The message, as `message_id` in its header or from teams_read_thread.",
                },
                "reaction": {
                    "type": "string",
                    "description": "The name Teams has for the emoji: `like` 👍, `heart` ❤️, `1f440_eyes` 👀, `holdon` ⌛, \
                                    `2705_whiteheavycheckmark` ✅, `274c_crossmark` ❌, `1f389_partypopper` 🎉, or \
                                    another one from Microsoft's Teams reactions reference.",
                },
                "remove": { "type": "boolean", "description": "True to take your reaction away." },
            }),
            &["thread_id", "message_id", "reaction"],
        ),
        tool(
            ToolName::PostCard,
            "Posts a card with fields and buttons in a thread and returns its ID. The first click counts: you get it as \
             a message with the data of the button and the values of the fields, and the card takes no other click \
             until you update it. If nobody is registered for the thread, this registers you.",
            &json!({ "thread_id": thread_id(), "card": card() }),
            &["thread_id", "card"],
        ),
        tool(
            ToolName::UpdateCard,
            "Replaces a card in place. Its buttons work again afterwards; leave them out when the matter is settled.",
            &json!({
                "card_id": { "type": "string", "description": "As teams_post_card returned it." },
                "card": card(),
            }),
            &["card_id", "card"],
        ),
        tool(
            ToolName::NotifyAdmins,
            "Posts a message that mentions Switchboard's admins, for something only they can solve, such as a missing \
             permission. Without `thread_id` it opens a new thread and registers you for it; with `thread_id` it \
             posts in that thread under the rules of teams_reply: it registers you if nobody is registered, and is \
             refused when another agent is.",
            &json!({
                "channel_id": {
                    "type": "string",
                    "description": "The channel's ID. Not needed with `thread_id`, or when your crew has only one \
                                    channel.",
                },
                "thread_id": {
                    "type": "string",
                    "description": "An existing thread to post in, instead of a new one: its ID, as `thread_id` in \
                                    the header of a message or from teams_list_threads.",
                },
                "text": text(),
            }),
            &["text"],
        ),
    ]
}

/// What the agent is told about its place.
pub fn instructions(agent: &Agent, channels: &[ChannelEntry]) -> String {
    let list: Vec<String> = channels
        .iter()
        .map(|channel| {
            let whose = match channel.agent_id.as_deref() {
                Some(id) if id == agent.id => "assigned to you".to_owned(),
                Some(id) => format!("assigned to {id}"),
                None => "assigned to nobody".to_owned(),
            };
            format!("- {} ({}), {whose}", quoted(&channel.place()), channel.id)
        })
        .collect();
    format!(
        "# Microsoft Teams\n\n\
         Your crew has these channels:\n{}\n\n\
         Messages from there begin with a `[teams]` line that names the channel, the thread and the person. People see \
         only what you do with the teams_ tools, never your plain text, and they do not see that you are working on \
         something.\n\n\
         Whoever is registered for a thread is told what people write there, and only that agent can write there. A \
         registration lasts until it is released. Messages in threads nobody is registered for go to the agent the \
         channel is assigned to; answering one registers you. A thread belongs to a matter, not to a person: open a new \
         one for something new.",
        list.join("\n")
    )
}

#[cfg(test)]
mod tests {
    use switchboard_core::tool::is_tool_name;

    use super::*;

    #[test]
    fn every_tool_is_defined_once() {
        let tools = tools();
        for tool in &tools {
            assert!(ToolName::try_from(tool.name.clone()).is_ok());
            assert!(is_tool_name(&tool.name) && !tool.name.contains("__"));
        }
        assert_eq!(tools.len(), 11);
    }
}

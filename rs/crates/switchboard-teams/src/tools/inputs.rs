//! What agents pass to the tools: checked here before anything is done with it.

use serde::{Deserialize, de::DeserializeOwned};
use serde_json::Value;
use switchboard_core::tool_input::unreadable_text;

use crate::{
    error::{Error, Result},
    platform::{CardJson, Mention},
    store::threads::index::Description,
    text::one_line,
};

const MAX_TEXT_CHARS: usize = 100_000;
const MAX_PICTURES: usize = 5;
const MAX_MENTIONS: usize = 20;
const MAX_NAME_CHARS: usize = 100;
const MAX_TITLE_CHARS: usize = 150;
const MAX_SUMMARY_CHARS: usize = 2_000;
const MAX_TAGS: usize = 10;
const MAX_TAG_CHARS: usize = 40;
const MAX_REACTION_CHARS: usize = 64;

/// Reads a tool's input; an error says what is wrong with it.
pub fn read<T: DeserializeOwned>(input: &Value) -> Result<T> {
    if unreadable_text(input).is_some() {
        return Err(Error::refused("the arguments are not valid JSON"));
    }
    serde_json::from_value(input.clone())
        .map_err(|error| Error::refused(format!("the arguments are wrong: {error}")))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MentionInput {
    person: String,
    name: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub thread_id: String,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub mentions: Vec<MentionInput>,
    #[serde(default)]
    pub pictures: Vec<String>,
    #[serde(default)]
    pub more_follows: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenThread {
    pub channel_id: Option<String>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub mentions: Vec<MentionInput>,
    #[serde(default)]
    pub pictures: Vec<String>,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OneThread {
    pub thread_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListThreads {
    pub channel_id: Option<String>,
    #[serde(default)]
    pub waiting: bool,
    pub registered: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub text: Option<String>,
    #[serde(default)]
    pub page: u32,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadThread {
    pub thread_id: String,
    pub before: Option<String>,
    #[serde(default)]
    pub with_images: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DescribeThread {
    pub thread_id: String,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub no_answer_needed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct React {
    pub thread_id: String,
    pub message_id: String,
    pub reaction: String,
    #[serde(default)]
    pub remove: bool,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostCard {
    pub thread_id: String,
    pub card: CardJson,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateCard {
    pub card_id: String,
    pub card: CardJson,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotifyAdmins {
    pub channel_id: Option<String>,
    pub thread_id: Option<String>,
    pub text: String,
}

/// Message IDs are numbers in Teams.
pub fn message_id(given: &str) -> Result<&str> {
    let id = given.trim();
    let is_id = !id.is_empty() && id.len() <= 20 && id.bytes().all(|byte| byte.is_ascii_digit());
    if is_id {
        return Ok(id);
    }
    Err(Error::refused(
        "message_id: use the ID from the header of a message or from teams_read_thread",
    ))
}

/// The name Teams has for an emoji.
pub fn reaction(given: &str) -> Result<&str> {
    let name = given.trim();
    let is_name = (1..=MAX_REACTION_CHARS).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'));
    if is_name {
        return Ok(name);
    }
    Err(Error::refused(
        "reaction: use the name Teams has for the emoji, such as like or 1f440_eyes, not the emoji itself",
    ))
}

/// A message an agent posts.
#[derive(Debug)]
pub struct Draft {
    /// Markdown.
    pub text: String,
    pub mentions: Vec<Mention>,
    /// Paths in the sandbox.
    pub pictures: Vec<String>,
}

impl Draft {
    pub fn new(text: String, mentions: &[MentionInput], pictures: Vec<String>) -> Result<Self> {
        if text.trim().is_empty() && pictures.is_empty() {
            return Err(Error::refused("text: a message needs a text or pictures"));
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            return Err(Error::refused(format!(
                "text: at most {MAX_TEXT_CHARS} characters"
            )));
        }
        if pictures.len() > MAX_PICTURES {
            return Err(Error::refused(format!(
                "pictures: at most {MAX_PICTURES} per message"
            )));
        }
        if mentions.len() > MAX_MENTIONS {
            return Err(Error::refused(format!("mentions: at most {MAX_MENTIONS}")));
        }
        Ok(Self {
            text,
            mentions: mentions.iter().map(mention).collect::<Result<_>>()?,
            pictures,
        })
    }
}

fn mention(input: &MentionInput) -> Result<Mention> {
    let id = input.person.trim().to_ascii_lowercase();
    let is_person = id.split('-').map(str::len).eq([8, 4, 4, 4, 12])
        && id
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-');
    let name = one_line(&input.name, MAX_NAME_CHARS);
    if !is_person || name.is_empty() {
        return Err(Error::refused(
            "mentions: each needs `person`, the ID as messages show it, and `name`",
        ));
    }
    Ok(Mention { id, name })
}

/// What an agent wrote about a thread, in the form it is kept.
pub fn description(
    title: Option<&str>,
    summary: Option<String>,
    tags: Option<&[String]>,
) -> Result<Description> {
    let summary = summary.map(|summary| summary.replace('\0', ""));
    let is_long = |summary: &String| summary.chars().count() > MAX_SUMMARY_CHARS;
    if summary.as_ref().is_some_and(is_long) {
        return Err(Error::refused(format!(
            "summary: at most {MAX_SUMMARY_CHARS} characters"
        )));
    }
    Ok(Description {
        title: title.map(|title| one_line(title, MAX_TITLE_CHARS)),
        summary,
        tags: tags.map(clean_tags).transpose()?,
    })
}

/// Tags are compared, so they have one form.
pub fn clean_tags(tags: &[String]) -> Result<Vec<String>> {
    let mut clean: Vec<String> = tags
        .iter()
        .map(|tag| one_line(tag, MAX_TAG_CHARS).to_lowercase())
        .filter(|tag| !tag.is_empty())
        .collect();
    clean.sort();
    clean.dedup();
    if clean.len() > MAX_TAGS {
        return Err(Error::refused(format!("tags: at most {MAX_TAGS}")));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn wrong_arguments_are_explained() {
        let refused = |input: Value| read::<Reply>(&input).expect_err("refused").reason();
        assert!(refused(json!({"text": "x"})).contains("thread_id"));
        assert!(refused(json!({"thread_id": "x", "txt": "y"})).contains("txt"));
        let unreadable = switchboard_core::tool_input::parse("{\"thread_id\":");
        assert!(refused(unreadable).contains("not valid JSON"));
    }

    #[test]
    fn a_draft_has_something_to_say_and_real_people() {
        let mentions = |person: &str| {
            [MentionInput {
                person: person.to_owned(),
                name: "Jane".to_owned(),
            }]
        };
        assert!(Draft::new(" ".to_owned(), &[], Vec::new()).is_err());
        assert!(Draft::new(String::new(), &[], vec!["a.png".to_owned()]).is_ok());
        assert!(Draft::new("x".to_owned(), &[], vec![String::new(); 6]).is_err());
        assert!(Draft::new("x".to_owned(), &mentions("jane"), Vec::new()).is_err());
        let person = "AAAAAAAA-0000-0000-0000-000000000001";
        let draft = Draft::new("x".to_owned(), &mentions(person), Vec::new()).expect("a draft");
        assert_eq!(draft.mentions[0].id, person.to_lowercase());
    }

    #[test]
    fn tags_have_one_form() {
        let tags = ["Bug ", "bug", "", "Web  App"].map(str::to_owned);
        assert_eq!(clean_tags(&tags).expect("tags"), ["bug", "web app"]);
    }
}

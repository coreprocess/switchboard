//! Messages an agent has come back to itself.

use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::json;
use switchboard_core::{
    model::ToolSpec,
    repeat::{Loop, Rhythm},
};

use super::Said;
use crate::{
    crew::Member,
    tools::{ToolError, input, refused},
};

pub(super) fn specs() -> Vec<ToolSpec> {
    vec![
        super::spec(
            "set_loop",
            "Has a message come back to you at a rhythm, until you end the loop. It wakes you; when you are at work at \
             that moment, it is left out this time. With `loop` you change one you have.",
            json!({
                "message": {"type": "string", "description": "What you will read each time; it should say everything you need then."},
                "every_minutes": {"type": "integer", "description": "The pause between two times."},
                "cron": {
                    "type": "string",
                    "description": "Instead of a pause: minute, hour, day of the month, month and day of the week, \
                                    such as `0 9 * * 1-5`.",
                },
                "timezone": {"type": "string", "description": "For `cron`, such as `Europe/Berlin`; your local time by default."},
                "loop": {"type": "string", "description": "The ID of a loop to change."},
            }),
            &["message"],
        ),
        super::spec("list_loops", "Shows your loops.", json!({}), &[]),
        super::spec(
            "end_loop",
            "Ends one of your loops.",
            json!({"loop": {"type": "string", "description": "The loop's ID."}}),
            &["loop"],
        ),
    ]
}

#[derive(Deserialize)]
pub(super) struct LoopInput {
    message: String,
    #[serde(default, deserialize_with = "input::number")]
    every_minutes: Option<u64>,
    cron: Option<String>,
    timezone: Option<String>,
    r#loop: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct EndInput {
    r#loop: String,
}

fn given(text: Option<String>) -> Option<String> {
    text.map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty())
}

impl Member {
    pub(super) async fn set_loop(&self, input: LoopInput) -> Said {
        let config = &self.engine().config;
        let rhythm = match (input.every_minutes, given(input.cron)) {
            (Some(minutes), None) => Rhythm::Every {
                minutes: u32::try_from(minutes).unwrap_or(u32::MAX),
            },
            (None, Some(expression)) => Rhythm::Cron {
                expression,
                timezone: given(input.timezone).unwrap_or_else(|| config.timezone.clone()),
            },
            _ => return Err(refused("Give either `every_minutes` or `cron`.")),
        };
        rhythm.validate(config.min_loop_minutes)?;
        let db = &self.engine().db;
        let set = match given(input.r#loop) {
            Some(id) => {
                db.update_loop(&self.id, &id, &input.message, &rhythm, self.by())
                    .await?
            }
            None => {
                db.create_loop(&self.id, &input.message, &rhythm, self.by())
                    .await?
            }
        };
        Ok(format!("Set: {}", self.describe_loop(&set)?))
    }

    pub(super) async fn list_loops(&self) -> Said {
        let loops = self
            .engine()
            .db
            .loops(std::slice::from_ref(&self.id))
            .await?;
        if loops.is_empty() {
            return Ok("You have no loops.".to_owned());
        }
        let mut text = String::new();
        for one in &loops {
            let _ = writeln!(text, "- {}\n  {}", self.describe_loop(one)?, one.message);
        }
        Ok(text.trim_end().to_owned())
    }

    fn describe_loop(&self, set: &Loop) -> Result<String, ToolError> {
        let rhythm = match &set.rhythm {
            Rhythm::Every { minutes } => format!("every {minutes} minutes"),
            Rhythm::Cron {
                expression,
                timezone,
            } => format!("at `{expression}` ({timezone})"),
        };
        Ok(format!(
            "{} {rhythm}, next at {}",
            set.id,
            self.time(set.next_at)?
        ))
    }

    pub(super) async fn end_loop(&self, input: EndInput) -> Said {
        let id = input.r#loop.trim();
        if self.engine().db.end_loop(&self.id, id, self.by()).await? {
            Ok("The loop ended.".to_owned())
        } else {
            Err(refused("You have no loop with this ID."))
        }
    }
}

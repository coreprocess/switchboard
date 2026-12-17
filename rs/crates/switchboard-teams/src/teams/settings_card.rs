//! Switchboard's own card for bindings and jobs.

use serde::Deserialize;
use serde_json::{Map, Value, json};
use switchboard_core::text::clip;

use crate::{
    deployments::DeploymentInfo,
    platform::CardJson,
    store::{bindings::Binding, jobs::Job},
};

pub const SETTINGS_DATA_KEY: &str = "switchboard_settings";
pub const VERB_SAVE: &str = "switchboard.settings.save";
pub const VERB_DISCONNECT: &str = "switchboard.settings.disconnect";

pub struct SettingsView<'a> {
    pub channel_id: &'a str,
    pub channel_name: &'a str,
    pub binding: Option<&'a Binding>,
    pub job: Option<&'a Job>,
    pub options: &'a [DeploymentInfo],
    pub default_timezone: &'a str,
    /// What the last action did.
    pub status: Option<&'a str>,
    /// What was wrong with the last input.
    pub problems: &'a [String],
}

/// The card's inputs as Teams sends them with a click (untrusted).
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct SettingsInput {
    pub conversation_deployment: Option<String>,
    pub job_deployment: Option<String>,
    pub job_enabled: Option<String>,
    pub job_cron: Option<String>,
    pub job_timezone: Option<String>,
}

impl SettingsInput {
    /// `None` when an input is no text.
    pub fn read(data: Map<String, Value>) -> Option<Self> {
        serde_json::from_value(Value::Object(data)).ok()
    }
}

fn heading(text: &str) -> Value {
    json!({ "type": "TextBlock", "text": text, "weight": "Bolder", "wrap": true, "separator": true })
}

fn action(title: &str, verb: &str, style: &str, channel_id: &str) -> Value {
    json!({
        "type": "Action.Execute",
        "title": title,
        "verb": verb,
        "style": style,
        "data": { SETTINGS_DATA_KEY: channel_id },
    })
}

pub fn render(view: &SettingsView<'_>) -> CardJson {
    let choices: Vec<Value> = view
        .options
        .iter()
        .map(|option| json!({ "title": clip(&option.description(), 250), "value": option.id }))
        .collect();
    let mut job_choices = vec![json!({ "title": "No job", "value": "" })];
    job_choices.extend(choices.iter().cloned());
    let job = view.job;

    let mut body = vec![json!({
        "type": "TextBlock",
        "text": format!("Switchboard settings · {}", view.channel_name),
        "weight": "Bolder",
        "size": "Medium",
        "wrap": true,
    })];
    if let Some(note) = view
        .binding
        .and_then(|binding| binding.channel_note.as_ref())
    {
        body.push(json!({
            "type": "TextBlock", "text": format!("⚠️ {note}"), "wrap": true, "color": "Warning",
        }));
    }
    body.push(heading("Conversations"));
    let mut conversation = json!({
        "type": "Input.ChoiceSet",
        "id": "conversation_deployment",
        "label": "Conversation deployment",
        "isRequired": true,
        "errorMessage": "Choose a deployment",
        "choices": choices,
    });
    if let Some(binding) = view.binding {
        conversation["value"] = binding.deployment_id.as_str().into();
    }
    body.push(conversation);
    body.push(heading("Job"));
    body.push(json!({
        "type": "Input.ChoiceSet",
        "id": "job_deployment",
        "label": "Job deployment",
        "choices": job_choices,
        "value": job.map_or("", |job| &job.deployment_id),
    }));
    body.push(json!({
        "type": "Input.Toggle",
        "id": "job_enabled",
        "title": "Job is on",
        "value": if job.is_some_and(|job| !job.enabled) { "false" } else { "true" },
        "valueOn": "true",
        "valueOff": "false",
    }));
    body.push(json!({
        "type": "Input.Text",
        "id": "job_cron",
        "label": "Schedule (cron: minute hour day month weekday)",
        "placeholder": "7 * * * *",
        "value": job.map_or("", |job| &job.cron),
    }));
    body.push(json!({
        "type": "Input.Text",
        "id": "job_timezone",
        "label": "Time zone",
        "value": job.map_or(view.default_timezone, |job| &job.timezone),
    }));
    if !view.problems.is_empty() {
        let problems: Vec<String> = view
            .problems
            .iter()
            .map(|problem| format!("- {problem}"))
            .collect();
        body.push(json!({
            "type": "TextBlock",
            "text": problems.join("\n"),
            "wrap": true,
            "color": "Attention",
            "separator": true,
        }));
    }
    if let Some(status) = view.status {
        body.push(json!({
            "type": "TextBlock", "text": status, "wrap": true, "isSubtle": true, "separator": true,
        }));
    }
    let mut actions = vec![action("Save", VERB_SAVE, "positive", view.channel_id)];
    if view.binding.is_some() {
        actions.push(action(
            "Disconnect",
            VERB_DISCONNECT,
            "destructive",
            view.channel_id,
        ));
    }
    CardJson::from_iter([
        ("type".to_owned(), json!("AdaptiveCard")),
        (
            "$schema".to_owned(),
            json!("http://adaptivecards.io/schemas/adaptive-card.json"),
        ),
        ("version".to_owned(), json!("1.5")),
        ("body".to_owned(), Value::Array(body)),
        ("actions".to_owned(), Value::Array(actions)),
    ])
}

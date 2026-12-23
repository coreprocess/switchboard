//! Starting, changing, stopping and deleting agents below one's own.

use serde::Deserialize;
use serde_json::{Value, json};
use switchboard_core::{
    agent::{SandboxChoice, Source},
    message::{NewMessage, Sender},
    model::ToolSpec,
    setup::Deviations,
    text::quoted,
};
use switchboard_db::agents::NewSubagent;

use super::{
    Said,
    changes::{Changes, properties},
};
use crate::{
    crew::Member,
    flow::Halt,
    tools::{ToolError, refused},
    workspace::home_of,
};

fn with_changes(own: Value) -> Value {
    let mut all = own;
    if let (Some(all), Value::Object(changes)) = (all.as_object_mut(), properties()) {
        all.extend(changes);
    }
    all
}

pub(super) fn specs() -> Vec<ToolSpec> {
    let who = json!({"type": "string", "description": "ID or name of an agent below you."});
    vec![
        super::spec(
            "start_agent",
            "Starts an agent below you, which begins to work at once while you go on. It knows nothing of your \
             conversation: put everything it needs into the task. Its answer comes to you as a message. Without a \
             profession it is like you and works in your sandbox; what you say about its setup changes that. It can \
             never have more than you or its profession.",
            with_changes(json!({
                "task": {"type": "string", "description": "Its first message."},
                "name": {"type": "string", "description": "Needed unless it starts from a profession, whose name it gets then."},
                "profession": {"type": "string", "description": "ID or name of one of the professions you may start."},
                "files": {
                    "type": "array",
                    "items": {"type": "string"},
                    "description": "Files of your sandbox that come with the task, by path. Not needed for what is in \
                                    a sandbox you share.",
                },
                "sandbox": {
                    "type": "string",
                    "enum": ["shared", "own"],
                    "description": "Whether it works in your sandbox, in a directory of its own (the default), or in \
                                    a new, empty one, where it finds only the files you send along. With a \
                                    profession it is always its own.",
                },
            })),
            &["task"],
        ),
        super::spec(
            "change_agent",
            "Changes the setup or the name of an agent below you. It applies from the next step of its work on, and the \
             agent is told. What you leave out stays as it is.",
            with_changes(json!({
                "agent": who,
                "name": {"type": "string"},
            })),
            &["agent"],
        ),
        super::spec(
            "stop_agent",
            "Stops an agent below you and everyone below it: their calls end and they rest until they get a message \
             again.",
            json!({"agent": who}),
            &["agent"],
        ),
        super::spec(
            "delete_agent",
            "Deletes an agent below you and everyone below it, with their conversations and their own sandboxes.",
            json!({"agent": who}),
            &["agent"],
        ),
    ]
}

#[derive(Deserialize)]
pub(super) struct StartInput {
    task: String,
    name: Option<String>,
    profession: Option<String>,
    #[serde(default)]
    files: Vec<String>,
    #[serde(default)]
    sandbox: Option<SandboxChoice>,
    #[serde(flatten)]
    changes: Changes,
}

#[derive(Deserialize)]
pub(super) struct ChangeInput {
    agent: String,
    name: Option<String>,
    #[serde(flatten)]
    changes: Changes,
}

#[derive(Deserialize)]
pub(super) struct AgentInput {
    agent: String,
}

impl Member {
    /// This agent as the sender of a message.
    pub(super) async fn as_sender(&self) -> Result<Sender, ToolError> {
        let worker = self.engine().db.worker(&self.id).await?;
        let worker = worker.ok_or(Halt::Gone)?;
        Ok(Sender::Agent {
            agent_id: worker.id,
            name: worker.name,
        })
    }

    pub(super) async fn start_agent(&self, input: StartInput) -> Said {
        if input.task.trim().is_empty() {
            return Err(refused("The task is empty."));
        }
        let source = match input.profession.as_deref().map(str::trim) {
            None | Some("") => Source::Caller,
            Some(who) => Source::Profession {
                profession_id: self.own_profession(who).await?,
            },
        };
        if source != Source::Caller && input.sandbox == Some(SandboxChoice::Shared) {
            return Err(refused(
                "An agent with a profession works in a sandbox of its own, since the profession has its own environment.",
            ));
        }
        let worker = self.engine().db.worker(&self.id).await?.ok_or(Halt::Gone)?;
        let deviations = self
            .apply(&worker.space_id, Deviations::default(), input.changes)
            .await?;
        let files = self.store_files(&input.files).await?;
        let new = NewSubagent {
            name: input.name.filter(|name| !name.trim().is_empty()),
            source,
            deviations,
            sandbox: input.sandbox.unwrap_or_default(),
            message: NewMessage {
                file_ids: files.into_iter().map(|file| file.id).collect(),
                ..NewMessage::text(self.as_sender().await?, input.task)
            },
        };
        let engine = self.engine();
        let (id, name) = engine
            .db
            .start_subagent(&self.id, &engine.owner, &new)
            .await?;
        tracing::info!(agent = %self.id, subagent = id, "a subagent was started");
        let started = self.engine().db.worker(&id).await?.ok_or(Halt::Gone)?;
        let place = if started.sandbox_of == id {
            "a sandbox of its own".to_owned()
        } else {
            format!(
                "your sandbox; its directory is {}",
                home_of(&started.sandbox_of, &id)
            )
        };
        Ok(format!(
            "{} ({id}) was started and works in {place}. Its answer comes as a message.",
            quoted(&name)
        ))
    }

    pub(super) async fn change_agent(&self, input: ChangeInput) -> Said {
        let agent = self.agent_below(&input.agent).await?;
        let name = input.name.filter(|name| !name.trim().is_empty());
        let deviations = self
            .apply(&agent.space_id, agent.deviations, input.changes)
            .await?;
        let changed = self
            .engine()
            .db
            .update_agent(
                &agent.id,
                name.as_deref().unwrap_or(&agent.name),
                &deviations,
                Some(agent.revision),
                self.by(),
            )
            .await?;
        Ok(format!(
            "{} ({}) was changed.",
            quoted(&changed.agent.name),
            changed.agent.id
        ))
    }

    pub(super) async fn stop_agent(&self, input: AgentInput) -> Said {
        let agent = self.agent_below(&input.agent).await?;
        self.engine().db.stop_agent(&agent.id, self.by()).await?;
        Ok(format!(
            "{} ({}) and everyone below it stop.",
            quoted(&agent.name),
            agent.id
        ))
    }

    pub(super) async fn delete_agent(&self, input: AgentInput) -> Said {
        let agent = self.agent_below(&input.agent).await?;
        self.engine().delete_agent(&agent.id, self.by()).await?;
        Ok(format!(
            "{} ({}) was deleted.",
            quoted(&agent.name),
            agent.id
        ))
    }
}

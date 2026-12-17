//! Subagents: conversations of their own inside a session, started by the session's agent.

use serde::Deserialize;
use serde_json::{Map, json};
use switchboard_core::{
    content::{ContentBlock, Message, Role},
    event::StopReason,
    model::ToolSpec,
    session::SessionAgent,
    text::clip,
};
use switchboard_db::run::{CallStatus, Thread, ThreadStatus, ToolCall};
use tokio_util::sync::CancellationToken;

use crate::{
    advisor,
    calls::CallEnd,
    run::{Flow, Run, ThreadEnd},
};

/// Subagents one session may start; a loop must not start them without end.
const MAX_SUBAGENTS: usize = 100;
/// Subagents that work at the same time.
const MAX_RUNNING: usize = 10;

const DEFAULT_INSTRUCTIONS: &str =
    "You are a subagent: carry out the task you are given and report the result.";

#[derive(Deserialize)]
struct StartInput {
    agent: Option<String>,
    name: Option<String>,
    instructions: Option<String>,
    prompt: String,
}

#[derive(Deserialize)]
struct MessageInput {
    subagent_id: String,
    prompt: String,
}

/// The platform's own tools for an agent.
pub(crate) fn specs(agent: &SessionAgent) -> Vec<ToolSpec> {
    let mut specs = Vec::new();
    if agent.inline_subagents || !agent.subagents.is_empty() {
        specs.push(start_spec(agent));
        specs.push(message_spec());
    }
    if agent.advisor.is_some() {
        specs.push(advisor::spec());
    }
    specs
}

fn start_spec(agent: &SessionAgent) -> ToolSpec {
    let mut description = "Starts a subagent: another agent with a conversation of its own that works in the same \
                           sandbox. It knows nothing about this conversation, so its prompt has to contain everything \
                           it needs. You get its final answer as the result; call the tool several times in one step \
                           to let subagents work at the same time."
        .to_owned();
    let mut properties = Map::new();
    let mut required = vec!["prompt"];
    if !agent.subagents.is_empty() {
        description.push_str("\n\nAgents you can start by name:");
        for subagent in &agent.subagents {
            let about = subagent.description.as_deref().unwrap_or("no description");
            description.push_str(&format!("\n- {}: {about}", subagent.name));
        }
        let names: Vec<&str> = agent
            .subagents
            .iter()
            .map(|subagent| subagent.name.as_str())
            .collect();
        let about = if agent.inline_subagents {
            "One of these agents; leave it out to write the instructions yourself."
        } else {
            required.push("agent");
            "Which agent to start."
        };
        properties.insert(
            "agent".to_owned(),
            json!({"type": "string", "enum": names, "description": about}),
        );
    }
    if agent.inline_subagents {
        description.push_str(
            "\n\nWithout an agent's name, the subagent gets your model and your tools, and the instructions you write \
             for it.",
        );
        properties.insert(
            "name".to_owned(),
            json!({"type": "string", "description": "A short name for a subagent with your own instructions."}),
        );
        properties.insert(
            "instructions".to_owned(),
            json!({"type": "string", "description": "Its role and rules, when you don't start an agent by name."}),
        );
    }
    properties.insert(
        "prompt".to_owned(),
        json!({"type": "string", "description": "The task, with everything the subagent has to know."}),
    );
    ToolSpec {
        name: "start_subagent".to_owned(),
        description,
        input_schema: json!({
            "type": "object",
            "properties": properties,
            "required": required,
            "additionalProperties": false,
        }),
    }
}

fn message_spec() -> ToolSpec {
    ToolSpec {
        name: "message_subagent".to_owned(),
        description: "Sends another message to a subagent you started before and returns its answer. The subagent \
                      remembers its conversation."
            .to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": {
                "subagent_id": {"type": "string", "description": "The ID from the subagent's earlier result."},
                "prompt": {"type": "string"},
            },
            "required": ["subagent_id", "prompt"],
            "additionalProperties": false,
        }),
    }
}

impl Run {
    /// Carries out a call of a platform tool; returns the calls of a subagent that wait for someone.
    pub async fn run_platform_call(
        &self,
        thread: &Thread,
        call: &ToolCall,
        interrupt: &CancellationToken,
    ) -> Flow<Vec<String>> {
        let end = match call.name.as_str() {
            "consult_advisor" => self.consult_advisor(thread, call, interrupt).await?,
            _ => match self.subagent_of(thread, call).await? {
                // boxed, since a thread's steps may contain another thread's
                Ok(subagent) => Box::pin(self.run_subagent(subagent, interrupt)).await?,
                Err(refusal) => CallEnd::error(refusal),
            },
        };
        if let CallEnd::Waiting(ids) = end {
            return Ok(ids);
        }
        self.finish(thread, call, end).await?;
        Ok(Vec::new())
    }

    /// The thread the call is about, with the call's prompt in it; or why there is none.
    async fn subagent_of(&self, thread: &Thread, call: &ToolCall) -> Flow<Result<Thread, String>> {
        let starting = self.workspace.starting.lock().await;
        let threads = self.engine.db.threads(&self.session.id).await?;
        let found = match call.name.as_str() {
            "start_subagent" => {
                if let Some(started) = threads
                    .iter()
                    .find(|thread| thread.tool_call_id.as_ref() == Some(&call.id))
                {
                    return Ok(Ok(started.clone()));
                }
                let input = match serde_json::from_value::<StartInput>(call.input.clone()) {
                    Ok(input) => input,
                    Err(error) => return Ok(Err(format!("The input is not valid: {error}"))),
                };
                if let Some(refusal) = too_many(&threads) {
                    return Ok(Err(refusal));
                }
                let agent = match choose(&thread.agent, &input) {
                    Ok(agent) => agent,
                    Err(refusal) => return Ok(Err(refusal)),
                };
                let mut step = self.step().await?;
                let prompt = Message::user([ContentBlock::text(input.prompt)]);
                let subagent = step.new_thread(&call.id, &agent, &prompt).await?;
                step.start_call(&call.id).await?;
                step.commit().await?;
                Ok(subagent)
            }
            "message_subagent" => {
                let input = match serde_json::from_value::<MessageInput>(call.input.clone()) {
                    Ok(input) => input,
                    Err(error) => return Ok(Err(format!("The input is not valid: {error}"))),
                };
                let subagent = threads
                    .iter()
                    .find(|thread| thread.id == input.subagent_id && thread.tool_call_id.is_some());
                let Some(mut subagent) = subagent.cloned() else {
                    return Ok(Err(format!(
                        "There is no subagent with the ID '{}'.",
                        clip(&input.subagent_id, 60)
                    )));
                };
                // a call that was started before has its prompt in the thread already
                if call.status == CallStatus::Running {
                    return Ok(Ok(subagent));
                }
                if subagent.status == ThreadStatus::Running {
                    return Ok(Err("The subagent is still working.".to_owned()));
                }
                if let Some(refusal) = too_many(&threads) {
                    return Ok(Err(refusal));
                }
                let mut step = self.step().await?;
                let prompt = Message::user([ContentBlock::text(input.prompt)]);
                step.append_message(&subagent, &prompt).await?;
                step.set_thread_status(&mut subagent, ThreadStatus::Running)
                    .await?;
                step.start_call(&call.id).await?;
                step.commit().await?;
                Ok(subagent)
            }
            other => Err(format!("There is no tool '{other}'.")),
        };
        drop(starting);
        Ok(found)
    }

    async fn run_subagent(
        &self,
        mut subagent: Thread,
        interrupt: &CancellationToken,
    ) -> Flow<CallEnd> {
        let stop = match self.run_thread(&mut subagent, interrupt).await? {
            ThreadEnd::Waiting(ids) => return Ok(CallEnd::Waiting(ids)),
            ThreadEnd::Ended(stop) => stop,
        };
        let mut step = self.step().await?;
        step.set_thread_status(&mut subagent, ThreadStatus::Idle)
            .await?;
        step.commit().await?;

        let id = &subagent.id;
        if interrupt.is_cancelled() {
            return Ok(CallEnd::error(format!(
                "[subagent {id}]\nThe user interrupted the subagent before it was done."
            )));
        }
        let reason = match stop {
            StopReason::EndTurn => {
                let answer = last_answer(&self.engine.db.transcript(id).await?);
                return Ok(CallEnd::text(format!("[subagent {id}]\n{answer}")));
            }
            StopReason::BudgetReached => "The session's budget is used up.",
            StopReason::Refusal { .. } => "The subagent's model declined to go on.",
            StopReason::RetriesExhausted | StopReason::RequiresAction { .. } => {
                "The subagent's model could not be reached."
            }
        };
        Ok(CallEnd::error(format!("[subagent {id}]\n{reason}")))
    }
}

fn too_many(threads: &[Thread]) -> Option<String> {
    let subagents = threads
        .iter()
        .filter(|thread| thread.tool_call_id.is_some());
    let running = subagents
        .clone()
        .filter(|thread| thread.status == ThreadStatus::Running)
        .count();
    if running >= MAX_RUNNING {
        return Some(format!(
            "{MAX_RUNNING} subagents work already; wait for their results."
        ));
    }
    (subagents.count() >= MAX_SUBAGENTS).then(|| {
        format!(
            "This session has started {MAX_SUBAGENTS} subagents, which is the limit; go on with one of them, or do \
             the work yourself."
        )
    })
}

/// The agent a subagent runs as: one of the agent's own, or a copy of the agent with other instructions.
fn choose(agent: &SessionAgent, input: &StartInput) -> Result<SessionAgent, String> {
    if let Some(name) = input.agent.as_deref().filter(|name| !name.is_empty()) {
        return agent
            .subagents
            .iter()
            .find(|subagent| subagent.name == name)
            .cloned()
            .ok_or_else(|| format!("There is no agent '{}' to start.", clip(name, 60)));
    }
    if !agent.inline_subagents {
        return Err("Name the agent to start.".to_owned());
    }
    let instructions = input
        .instructions
        .as_deref()
        .unwrap_or(DEFAULT_INSTRUCTIONS);
    Ok(SessionAgent {
        id: None,
        version: None,
        name: clip(input.name.as_deref().unwrap_or("subagent"), 60),
        description: None,
        system: Some(instructions.to_owned()),
        // integrations answer their tools for the session's agent only
        tools: agent
            .tools
            .iter()
            .filter(|tool| !matches!(tool, switchboard_core::agent::Tool::Custom { .. }))
            .cloned()
            .collect(),
        advisor: None,
        inline_subagents: false,
        subagents: Vec::new(),
        ..agent.clone()
    })
}

fn last_answer(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .filter(|message| message.role == Role::Assistant)
        .map(Message::text)
        .find(|text| !text.trim().is_empty())
        .unwrap_or_else(|| "(The subagent ended without an answer.)".to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn agent(value: Value) -> SessionAgent {
        serde_json::from_value(value).expect("an agent")
    }

    fn input(value: Value) -> StartInput {
        serde_json::from_value(value).expect("an input")
    }

    fn parent(inline: bool) -> SessionAgent {
        agent(json!({
            "name": "lead", "model": {"id": "m"}, "system": "Lead.", "inline_subagents": inline,
            "tools": [
                {"type": "agent_toolset_20260401"},
                {"type": "custom", "name": "reply", "description": "", "input_schema": {"type": "object"}},
            ],
            "subagents": [{"name": "reviewer", "model": {"id": "r"}, "system": "Review."}],
        }))
    }

    #[test]
    fn a_named_agent_or_own_instructions() {
        let named = choose(
            &parent(false),
            &input(json!({"agent": "reviewer", "prompt": "x"})),
        )
        .expect("the reviewer");
        assert_eq!(named.model.id, "r");
        let own = input(json!({"name": "scout", "instructions": "Look around.", "prompt": "x"}));
        assert!(choose(&parent(false), &own).is_err());
        let scout = choose(&parent(true), &own).expect("a subagent");
        assert_eq!(scout.model.id, "m");
        assert_eq!(scout.system.as_deref(), Some("Look around."));
        assert_eq!(scout.tools.len(), 1, "without the integration's tool");
        assert!(specs(&scout).is_empty());
    }

    #[test]
    fn the_tools_fit_the_agent() {
        let names = |agent: &SessionAgent| -> Vec<String> {
            specs(agent).into_iter().map(|spec| spec.name).collect()
        };
        assert_eq!(
            names(&parent(false)),
            ["start_subagent", "message_subagent"]
        );
        let schema = &specs(&parent(false))[0].input_schema;
        assert_eq!(schema["required"], json!(["prompt", "agent"]));
        assert_eq!(schema["properties"]["agent"]["enum"], json!(["reviewer"]));
        let advised = agent(json!({"name": "a", "model": {"id": "m"}, "advisor": {"id": "big"}}));
        assert_eq!(names(&advised), ["consult_advisor"]);
    }
}

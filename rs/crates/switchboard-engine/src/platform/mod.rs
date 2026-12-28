//! Switchboard's own tools: working with the other agents of the crew, with calls, loops, cards and models, and asking
//! what its GitHub Apps are for. An agent has those it can use, and none of their calls needs an approval.

mod agents;
mod calls;
mod cards;
mod changes;
mod crew;
mod github;
mod history;
mod loops;
mod messages;
mod models;

use serde_json::{Value, json};
use switchboard_core::model::ToolSpec;
use switchboard_db::calls::ToolCall;

use crate::{
    calls::CallEnd,
    crew::Member,
    flow::Flow,
    tools::{ToolError, ended, parse, refused},
};
pub(crate) use github::LIST_ACCOUNTS;

/// What a platform tool says; the error is text for the model.
type Said = Result<String, ToolError>;

fn spec(name: &str, description: &str, properties: Value, required: &[&str]) -> ToolSpec {
    ToolSpec {
        name: name.to_owned(),
        description: description.to_owned(),
        input_schema: json!({"type": "object", "properties": properties, "required": required}),
    }
}

/// The tools an agent has. Only some may read what others did, and only some have a GitHub App.
pub(crate) fn specs(reads_histories: bool, has_github_app: bool) -> Vec<ToolSpec> {
    let mut specs = vec![crew::spec()];
    specs.extend(agents::specs());
    specs.push(messages::spec());
    if reads_histories {
        specs.push(history::spec());
    }
    specs.extend(calls::specs());
    specs.extend(loops::specs());
    specs.extend(cards::specs());
    specs.push(models::spec());
    if has_github_app {
        specs.push(github::spec());
    }
    specs
}

impl Member {
    pub async fn call_platform(&self, call: &ToolCall) -> Flow<CallEnd> {
        let input = &call.input;
        let said = async {
            match call.name.as_str() {
                "list_crew" => self.list_crew(parse(input)?).await,
                "start_agent" => self.start_agent(parse(input)?).await,
                "change_agent" => self.change_agent(parse(input)?).await,
                "stop_agent" => self.stop_agent(parse(input)?).await,
                "delete_agent" => self.delete_agent(parse(input)?).await,
                "send_message" => self.send_message(parse(input)?).await,
                "read_history" => self.read_history(parse(input)?).await,
                "list_calls" => self.list_calls(&call.id).await,
                "cancel_call" => self.cancel_call(&call.id, parse(input)?).await,
                "set_loop" => self.set_loop(parse(input)?).await,
                "list_loops" => self.list_loops().await,
                "end_loop" => self.end_loop(parse(input)?).await,
                "show_card" => self.show_card(parse(input)?).await,
                "update_card" => self.update_card(parse(input)?).await,
                "list_models" => self.list_models().await,
                LIST_ACCOUNTS => self.list_github_accounts().await,
                other => Err(refused(format!("There is no tool '{other}'."))),
            }
        };
        ended(said.await.map(CallEnd::text))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use switchboard_core::tool::is_tool_name;

    use super::*;

    #[test]
    fn every_tool_has_a_name_of_its_own() {
        let specs = specs(true, true);
        let names: HashSet<&str> = specs.iter().map(|spec| spec.name.as_str()).collect();
        assert_eq!(names.len(), specs.len());
        assert!(names.iter().all(|name| is_tool_name(name)));
        assert_eq!(super::specs(false, true).len(), specs.len() - 1);
        assert_eq!(super::specs(true, false).len(), specs.len() - 1);
    }
}

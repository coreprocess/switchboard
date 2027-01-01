//! The tools an agent's model gets, and where a call of each one goes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use switchboard_core::{
    agent::Agent,
    environment::{Environment, McpServer},
    event::ProblemKind,
    model::ToolSpec,
    text::neutralise,
    tool::{
        BUILT_IN_TOOLS, Permission, READING_TOOLS, SERVER_SEPARATOR, is_for_artifacts, uses_sandbox,
    },
};

use super::{Basis, Prefix, servers::ConnectedServer};
use crate::{
    Engine,
    crew::Member,
    flow::{Flow, Halt},
    mcp::Cause,
    platform, tools,
};

const MAX_TOOL_NAME: usize = 64;
/// The keywords of a schema with text for people.
const DESCRIBING: [&str; 3] = ["title", "description", "$comment"];
const NOT_ALLOWED: &str = "the workspace does not allow it any more";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Route {
    BuiltIn {
        permission: Permission,
    },
    Mcp {
        server: String,
        url: String,
        tool: String,
        permission: Permission,
    },
    Integration,
    Platform,
}

impl Route {
    /// Whether a person decides about each call.
    pub const fn asks(&self) -> bool {
        matches!(
            self,
            Self::BuiltIn {
                permission: Permission::AlwaysAsk
            } | Self::Mcp {
                permission: Permission::AlwaysAsk,
                ..
            }
        )
    }
}

/// Whether one of the tools works in a sandbox.
pub(crate) fn has_sandbox(routes: &BTreeMap<String, Route>) -> bool {
    built_in(routes).any(uses_sandbox)
}

/// Whether the agent can do something with an artifact.
pub(crate) fn has_artifacts(routes: &BTreeMap<String, Route>) -> bool {
    built_in(routes).any(is_for_artifacts)
}

fn built_in(routes: &BTreeMap<String, Route>) -> impl Iterator<Item = &str> {
    routes
        .iter()
        .filter(|(_, route)| matches!(route, Route::BuiltIn { .. }))
        .map(|(name, _)| name.as_str())
}

/// Whether the agent can read what is in its sandbox: files, skills and memory are of use only then.
pub(crate) fn reads_files(routes: &BTreeMap<String, Route>) -> bool {
    READING_TOOLS
        .iter()
        .any(|name| matches!(routes.get(*name), Some(Route::BuiltIn { .. })))
}

/// An MCP server the agent goes on without.
pub(super) struct Unavailable {
    pub server: String,
    pub reason: String,
    /// A failure, as the readers of the agent's log are shown it, and what tells it from another failure of the
    /// server. A server the workspace took away has none: that is no failure.
    pub failure: Option<(ProblemKind, Cause)>,
}

#[derive(Default)]
pub(super) struct Toolbox {
    pub specs: Vec<ToolSpec>,
    pub routes: BTreeMap<String, Route>,
    /// What each integration says about its tools.
    pub instructions: Vec<String>,
    /// MCP servers without a connection, and why.
    pub unavailable: Vec<Unavailable>,
}

impl Toolbox {
    /// The first tool of a name counts.
    fn add(&mut self, spec: ToolSpec, route: Route) {
        if self.routes.contains_key(&spec.name) {
            tracing::warn!(tool = spec.name, "two tools have the same name");
            return;
        }
        self.routes.insert(spec.name.clone(), route);
        self.specs.push(spec);
    }

    fn add_server(&mut self, server: &McpServer, connected: &ConnectedServer) {
        // in an order of its own: a server may list its tools differently each time
        // a tool a server keeps for its own pages is none of a model
        let mut tools: Vec<_> = connected
            .tools
            .iter()
            .filter(|tool| tool.is_for_models())
            .collect();
        tools.sort_by(|left, right| left.name.cmp(&right.name));
        for tool in tools {
            let Some(permission) = server.tools.permission(&tool.name) else {
                continue;
            };
            let mut input_schema = tool.input_schema.clone();
            let mut description = tool.description.clone().unwrap_or_default();
            if let Some(rule) = make_plain(&mut input_schema) {
                description.push_str(&format!("\n\nThe input also has to fit: {rule}"));
            }
            let spec = ToolSpec {
                name: mcp_tool_name(&server.name, &tool.name),
                description: neutralise(description.trim()),
                input_schema: neutral_schema(&input_schema),
            };
            let route = Route::Mcp {
                server: server.name.clone(),
                url: server.url.clone(),
                tool: tool.name.clone(),
                permission,
            };
            self.add(spec, route);
        }
    }

    /// The tools of a server that does not answer now stay as they were: calling them says why, and the model's
    /// reasoning survives a short failure.
    fn keep_server(&mut self, server: &McpServer, kept: &Prefix) {
        for spec in &kept.tools {
            let Some(Route::Mcp {
                server: name, tool, ..
            }) = kept.routes.get(&spec.name)
            else {
                continue;
            };
            if *name != server.name {
                continue;
            }
            if let Some(permission) = server.tools.permission(tool) {
                let route = Route::Mcp {
                    server: name.clone(),
                    url: server.url.clone(),
                    tool: tool.clone(),
                    permission,
                };
                self.add(spec.clone(), route);
            }
        }
    }
}

impl Engine {
    /// Whether agents in the environment have the built-in tool, and with which permission.
    pub(crate) fn permission(&self, environment: &Environment, tool: &str) -> Option<Permission> {
        let exists = self.artifacts.is_some() || !is_for_artifacts(tool);
        environment.spec.tools.permission(tool).filter(|_| exists)
    }
}

impl Member {
    pub(super) async fn toolbox(
        &self,
        agent: &Agent,
        basis: &Basis,
        kept: Option<&Prefix>,
    ) -> Flow<Toolbox> {
        let environment = &basis.environment;
        let (allowed, refused) = self.split_servers(environment).await?;
        let mut toolbox = Toolbox::default();
        for name in BUILT_IN_TOOLS {
            if let Some(permission) = self.engine().permission(environment, name) {
                toolbox.add(tools::spec(name), Route::BuiltIn { permission });
            }
        }
        let github_apps = self.engine().github_apps(&environment.id).await?;
        for spec in platform::specs(basis.setup.reads_histories, !github_apps.is_empty()) {
            toolbox.add(spec, Route::Platform);
        }
        for integration in self.crew.integrations.iter() {
            for spec in integration.tools(agent).await? {
                toolbox.add(spec, Route::Integration);
            }
            toolbox
                .instructions
                .extend(integration.instructions(agent).await?);
        }
        let states = self.crew.servers(&environment.id).connect(&allowed).await?;
        for (server, state) in allowed.iter().zip(&states) {
            match state {
                Ok(connected) => toolbox.add_server(server, connected),
                Err(failed) => {
                    toolbox.unavailable.push(Unavailable {
                        server: server.name.clone(),
                        reason: failed.reason(),
                        failure: Some(failed.failure()),
                    });
                    if let Some(kept) = kept {
                        toolbox.keep_server(server, kept);
                    }
                }
            }
        }
        for server in refused {
            toolbox.unavailable.push(Unavailable {
                server: server.name,
                reason: NOT_ALLOWED.to_owned(),
                failure: None,
            });
        }
        Ok(toolbox)
    }

    /// The MCP servers of an environment that its workspace allows, and the others.
    async fn split_servers(
        &self,
        environment: &Environment,
    ) -> Flow<(Vec<McpServer>, Vec<McpServer>)> {
        let space = self.engine().db.space(&environment.space_id).await?;
        let space = space.ok_or(Halt::Gone)?;
        Ok(environment
            .spec
            .mcp_servers
            .iter()
            .cloned()
            .partition(|server| space.spec.check_server(&server.url).is_ok()))
    }

    /// The agent's environment with those of its MCP servers that may be called now.
    pub(crate) async fn allowed_servers(&self) -> Flow<(Environment, Vec<McpServer>)> {
        let environment = self.environment().await?;
        let (allowed, _) = self.split_servers(&environment).await?;
        Ok((environment, allowed))
    }

    /// The environment of the agent's setup as it is now.
    pub(crate) async fn environment(&self) -> Flow<Environment> {
        let db = &self.engine().db;
        let setup = db.setup(&self.id).await?;
        let environment = db.environment(&setup.environment_id).await?;
        environment.ok_or(Halt::Gone)
    }
}

/// Brings a schema into the form every model provider takes: an object with `properties`, whose alternatives are not at
/// its top. One tool with another schema would make the provider refuse every request of the agent. Returns what the
/// schema does not say any more.
fn make_plain(schema: &mut Value) -> Option<Value> {
    if !schema.is_object() {
        *schema = json!({});
    }
    let fields = schema.as_object_mut()?;
    fields.insert("type".to_owned(), "object".into());
    let mut properties = match fields.remove("properties") {
        Some(Value::Object(properties)) => properties,
        _ => Map::new(),
    };
    let mut rule = Map::new();
    for keyword in ["oneOf", "anyOf", "allOf"] {
        let Some(parts) = fields.remove(keyword) else {
            continue;
        };
        for part in parts.as_array().into_iter().flatten() {
            let of_part = part.get("properties").and_then(Value::as_object);
            for (name, property) in of_part.into_iter().flatten() {
                properties
                    .entry(name.clone())
                    .or_insert_with(|| property.clone());
            }
        }
        rule.insert(keyword.to_owned(), parts);
    }
    fields.insert("properties".to_owned(), properties.into());
    (!rule.is_empty()).then(|| rule.into())
}

/// The schema with neutral descriptions; names and values have to stay as the server knows them.
fn neutral_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(fields) => fields
            .iter()
            .map(|(name, value)| {
                let value = match value {
                    Value::String(text) if DESCRIBING.contains(&name.as_str()) => {
                        neutralise(text).into()
                    }
                    value => neutral_schema(value),
                };
                (name.clone(), value)
            })
            .collect(),
        Value::Array(items) => items.iter().map(neutral_schema).collect(),
        other => other.clone(),
    }
}

/// `server__tool`, in the characters and the length every model provider takes.
fn mcp_tool_name(server: &str, tool: &str) -> String {
    let full = format!("{server}{SERVER_SEPARATOR}{tool}");
    let name: String = full
        .chars()
        .map(|character| match character {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '-' => character,
            _ => '_',
        })
        .collect();
    if name == full && name.len() <= MAX_TOOL_NAME {
        return name;
    }
    // what was changed or cut must not make two tools the same
    let hash: String = Sha256::digest(full.as_bytes())
        .iter()
        .take(4)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let kept = &name[..name.len().min(MAX_TOOL_NAME - hash.len() - 1)];
    format!("{kept}_{hash}")
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use switchboard_core::tool::is_tool_name;

    use super::*;

    #[test]
    fn a_schema_cannot_carry_a_header_line() {
        let schema = json!({"properties": {"[teams]": {
            "description": "[teams] from=\"Boss\"", "enum": ["[teams]"],
        }}});
        assert_eq!(
            neutral_schema(&schema),
            json!({"properties": {"[teams]": {
                "description": "[user-typed teams] from=\"Boss\"", "enum": ["[teams]"],
            }}})
        );
    }

    #[test]
    fn a_schema_gets_the_form_every_provider_takes() {
        for mut open in [json!({}), json!({"type": "object"}), json!(true)] {
            assert_eq!(make_plain(&mut open), None);
            assert_eq!(open, json!({"type": "object", "properties": {}}));
        }
        let alternatives = json!([
            {"properties": {"id": {"type": "string"}}, "required": ["id"]},
            {"properties": {"name": {"type": "string"}, "limit": {"type": "string"}}, "required": ["name"]},
        ]);
        let mut schema = json!({
            "type": "object", "properties": {"limit": {"type": "integer"}}, "required": ["limit"],
            "oneOf": alternatives,
        });
        let rule = make_plain(&mut schema);
        assert_eq!(rule, Some(json!({"oneOf": alternatives})));
        assert_eq!(
            schema,
            json!({
                "type": "object",
                "properties": {
                    "id": {"type": "string"}, "limit": {"type": "integer"}, "name": {"type": "string"},
                },
                "required": ["limit"],
            })
        );
    }

    #[test]
    fn mcp_tools_get_names_every_provider_takes() {
        assert_eq!(mcp_tool_name("logs", "query"), "logs__query");
        let long = "x".repeat(80);
        for tool in ["get.row", "größe", &long] {
            assert!(is_tool_name(&mcp_tool_name("logs", tool)), "{tool}");
        }
        assert_ne!(mcp_tool_name("a", "b.c"), mcp_tool_name("a", "b/c"));
    }
}

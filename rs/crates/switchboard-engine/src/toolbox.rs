//! The tools a thread's model gets, and where a call of each one goes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use switchboard_core::{
    agent::{MCP_FILE_TOOLS, McpServer, PermissionPolicy, TOOLSET_TOOLS, Tool, tool_policy},
    event::SessionErrorKind,
    model::ToolSpec,
    session::SessionAgent,
};
use switchboard_db::run::Thread;

use crate::{
    mcp::McpError,
    run::{Flow, Run, ServerState},
    subagents, tools,
};

const MAX_TOOL_NAME: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum Route {
    Toolset {
        policy: PermissionPolicy,
    },
    Mcp {
        server: String,
        tool: String,
        policy: PermissionPolicy,
    },
    Custom,
    Platform,
}

#[derive(Default)]
pub(crate) struct Toolbox {
    pub specs: Vec<ToolSpec>,
    pub routes: BTreeMap<String, Route>,
    /// MCP servers without a connection, and why.
    pub unavailable: Vec<(String, String)>,
}

impl Toolbox {
    fn add(&mut self, spec: ToolSpec, route: Route) {
        if !self.routes.contains_key(&spec.name) {
            self.routes.insert(spec.name.clone(), route);
            self.specs.push(spec);
        }
    }

    pub fn has_toolset(&self) -> bool {
        self.routes
            .values()
            .any(|route| matches!(route, Route::Toolset { .. }))
    }
}

/// What precedes a thread's messages in every request. It is kept, since models reject their earlier reasoning when
/// anything before it has changed, and providers find only unchanged beginnings in their caches.
#[derive(Serialize, Deserialize)]
pub(crate) struct Prefix {
    pub system: String,
    pub tools: Vec<ToolSpec>,
    pub routes: BTreeMap<String, Route>,
}

impl Run {
    /// The thread's kept prefix, or a new one when there are tools it lacks. Tools of a server that is not available
    /// any more stay: calling them says why.
    pub async fn prefix(&self, thread: &Thread) -> Flow<Prefix> {
        let kept: Option<Prefix> = self.engine.db.prefix(&thread.id).await?;
        let toolbox = self.toolbox(thread).await?;
        if let Some(kept) = kept
            && toolbox
                .specs
                .iter()
                .all(|tool| kept.routes.contains_key(&tool.name))
        {
            return Ok(kept);
        }
        let prefix = Prefix {
            system: self.system_prompt(thread, &toolbox).await?,
            tools: toolbox.specs,
            routes: toolbox.routes,
        };
        let mut step = self.step().await?;
        step.set_prefix(thread, &prefix).await?;
        step.commit().await?;
        Ok(prefix)
    }

    async fn toolbox(&self, thread: &Thread) -> Flow<Toolbox> {
        let agent = &thread.agent;
        let used = used_servers(agent);
        let states = self.servers.connect(&used).await;
        self.report_failures(thread, &used, &states).await?;

        let mut toolbox = Toolbox::default();
        for tool in &agent.tools {
            match tool {
                Tool::AgentToolset {
                    default_config,
                    configs,
                } => {
                    for name in TOOLSET_TOOLS {
                        if used.is_empty() && MCP_FILE_TOOLS.contains(&name) {
                            continue;
                        }
                        if let Some(policy) = tool_policy(name, default_config, configs) {
                            toolbox.add(tools::spec(name), Route::Toolset { policy });
                        }
                    }
                }
                Tool::McpToolset {
                    mcp_server_name,
                    default_config,
                    configs,
                } => {
                    let state = used
                        .iter()
                        .position(|server| server.name == *mcp_server_name)
                        .and_then(|index| states.get(index));
                    let server = match state {
                        Some(Ok(server)) => server,
                        Some(Err(failed)) => {
                            toolbox
                                .unavailable
                                .push((mcp_server_name.clone(), failed.error.to_string()));
                            continue;
                        }
                        None => continue,
                    };
                    for tool in server.tools.iter() {
                        let Some(policy) = tool_policy(&tool.name, default_config, configs) else {
                            continue;
                        };
                        let spec = ToolSpec {
                            name: mcp_tool_name(mcp_server_name, &tool.name),
                            description: tool.description.clone().unwrap_or_default(),
                            input_schema: tool.input_schema.clone(),
                        };
                        let route = Route::Mcp {
                            server: mcp_server_name.clone(),
                            tool: tool.name.clone(),
                            policy,
                        };
                        toolbox.add(spec, route);
                    }
                }
                Tool::Custom {
                    name,
                    description,
                    input_schema,
                } => toolbox.add(
                    ToolSpec {
                        name: name.clone(),
                        description: description.clone(),
                        input_schema: input_schema.clone(),
                    },
                    Route::Custom,
                ),
            }
        }
        // subagents bring in nobody else
        if thread.tool_call_id.is_none() {
            for spec in subagents::specs(agent) {
                toolbox.add(spec, Route::Platform);
            }
        }
        Ok(toolbox)
    }

    async fn report_failures(
        &self,
        thread: &Thread,
        servers: &[McpServer],
        states: &[ServerState],
    ) -> Flow<()> {
        for (server, state) in servers.iter().zip(states) {
            let Err(failed) = state else { continue };
            if !failed.is_news {
                continue;
            }
            let kind = match failed.error {
                McpError::Unauthorized(_) => SessionErrorKind::McpAuthenticationFailed,
                _ => SessionErrorKind::McpConnectionFailed,
            };
            let message = format!("MCP server '{}': {}", server.name, failed.error);
            self.report_error(thread, kind, message, true).await?;
        }
        Ok(())
    }
}

/// The MCP servers whose tools the agent has.
pub(crate) fn used_servers(agent: &SessionAgent) -> Vec<McpServer> {
    agent
        .mcp_servers
        .iter()
        .filter(|server| {
            agent.tools.iter().any(|tool| {
                matches!(tool, Tool::McpToolset { mcp_server_name, .. } if *mcp_server_name == server.name)
            })
        })
        .cloned()
        .collect()
}

/// `server__tool`, in the characters and the length every model provider takes.
fn mcp_tool_name(server: &str, tool: &str) -> String {
    let full = format!("{server}__{tool}");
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
    use switchboard_core::agent::is_tool_name;

    use super::*;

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

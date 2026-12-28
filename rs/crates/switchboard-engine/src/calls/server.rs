//! Calls of MCP servers.

use switchboard_core::environment::McpServer;
use switchboard_db::calls::ToolCall;
use tokio_util::sync::CancellationToken;

use super::{CallEnd, INTERRUPTED};
use crate::{
    crew::Member,
    flow::Flow,
    mcp::{McpError, tool_result},
};

impl Member {
    pub(super) async fn call_server(
        &self,
        call: &ToolCall,
        server: &McpServer,
        environment_id: &str,
        cancel: &CancellationToken,
    ) -> Flow<CallEnd> {
        let connections = self.crew.servers(environment_id);
        let states = tokio::select! {
            states = connections.connect(std::slice::from_ref(server)) => states?,
            () = cancel.cancelled() => return Ok(CallEnd::error(INTERRUPTED)),
        };
        let connected = match states.into_iter().next() {
            Some(Ok(connected)) => connected,
            Some(Err(failed)) => {
                return Ok(CallEnd::error(format!(
                    "The MCP server '{}' is not available: {}",
                    server.name,
                    failed.reason()
                )));
            }
            None => return Ok(CallEnd::error("The MCP server is not available.")),
        };
        // a tool a server keeps for its own pages is no tool of agents, also when it was one a moment ago
        let tools = connected.tools.iter();
        let is_hidden = tools
            .into_iter()
            .any(|tool| tool.name == call.name && !tool.is_for_models());
        if is_hidden {
            return Ok(CallEnd::error(format!(
                "The MCP server '{}' does not offer the tool '{}' to agents.",
                server.name, call.name
            )));
        }
        let result = connected
            .connection
            .call(&call.name, &call.input, cancel)
            .await;
        Ok(match result {
            Ok(result) => {
                let (content, is_error) = tool_result(result);
                CallEnd {
                    content,
                    is_error,
                    ..CallEnd::default()
                }
            }
            Err(McpError::Cancelled) => CallEnd::error(INTERRUPTED),
            Err(McpError::Refused(reason)) => CallEnd::error(reason),
            Err(error @ McpError::Unconfigured { .. }) => {
                let failed = format!(
                    "The call of the MCP server '{}' failed: {error}",
                    server.name
                );
                // the server is no longer what it was when its tools were listed
                let connection = &connected.connection;
                connections
                    .refused_for_configuration(&server.url, connection, error)
                    .await;
                CallEnd::error(failed)
            }
            Err(error) => CallEnd::error(format!(
                "The call of the MCP server '{}' failed: {error}",
                server.name
            )),
        })
    }
}

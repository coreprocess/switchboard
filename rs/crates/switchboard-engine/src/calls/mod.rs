//! Tool calls: carrying them out in tasks of their own, so that the agent need not wait for them.

mod result;
mod running;
mod server;

use std::time::Duration;

use futures::{StreamExt, stream};
use switchboard_core::{
    content::ContentBlock, credential::is_same_server, environment::McpServer,
    service::IntegrationCall, tool::Permission,
};
use switchboard_db::calls::{CallKind, CallStatus, Start, ToolCall};

use crate::{
    crew::Member,
    flow::{Flow, Halt},
};
pub(crate) use result::MAX_RESULT_BYTES;
pub(crate) use running::{Held, RunningCalls};

pub(crate) const INTERRUPTED: &str =
    "The call was stopped before it ended. What it did until then stays.";
const NO_TOOL: &str = "You do not have this tool any more.";
const UNKNOWN_OUTCOME: &str = "This call was interrupted by a restart. Whether it had effects is unknown: check the \
                               state before you repeat it.";
const FAILED_INSIDE: &str = "Switchboard failed while it carried out this call. Whether it had effects is unknown: \
                             check the state before you repeat it.";

/// How many calls of MCP servers one answer has running at the same time.
const PARALLEL_CALLS: usize = 12;

/// The result of a call may be all that is left of an hour of work: storing it is tried for a while.
const STORE_ATTEMPTS: u32 = 8;
const STORE_PAUSE: Duration = Duration::from_secs(3);

/// How a call ended.
#[derive(Debug, Default)]
pub(crate) struct CallEnd {
    pub content: Vec<ContentBlock>,
    /// What Switchboard itself has to say about it.
    pub notes: Vec<String>,
    pub is_error: bool,
    /// Stored files that come with the result.
    pub file_ids: Vec<String>,
}

impl CallEnd {
    pub fn text(text: impl Into<String>) -> Self {
        Self {
            content: vec![ContentBlock::text(text)],
            ..Self::default()
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            is_error: true,
            ..Self::text(text)
        }
    }
}

type Chain = Vec<(ToolCall, Held)>;

/// What the agent's environment says about a call right before it begins.
struct Rule {
    permission: Permission,
    /// For calls of an MCP server: the server, and the environment whose credential it gets.
    server: Option<(McpServer, String)>,
}

impl Member {
    /// Begins the calls that can be carried out and are not carried out here yet. They go on in tasks of their own.
    pub async fn begin_calls(&self, open: &[ToolCall]) -> Flow<()> {
        let calls = &self.crew.calls;
        let (mut in_sandbox, mut in_order, mut at_once) =
            (Chain::new(), Chain::new(), Chain::new());
        for call in open.iter().filter(|call| !calls.contains(&call.id)) {
            match call.status {
                CallStatus::Done | CallStatus::NeedsApproval => {}
                // another pod started it and is gone
                CallStatus::Running => {
                    self.store_result(call, CallEnd::error(UNKNOWN_OUTCOME))
                        .await?;
                }
                CallStatus::Pending => {
                    let held = calls.hold(&self.id, &call.id);
                    let chain = match call.kind {
                        CallKind::BuiltIn => &mut in_sandbox,
                        CallKind::Integration | CallKind::Platform => &mut in_order,
                        CallKind::Mcp => &mut at_once,
                    };
                    chain.push((call.clone(), held));
                }
            }
        }
        // commands build on each other, and messages arrive in the order they were written; calls of servers stand
        // for themselves
        for (chain, width) in [(in_sandbox, 1), (in_order, 1), (at_once, PARALLEL_CALLS)] {
            if chain.is_empty() {
                continue;
            }
            let member = self.clone();
            tokio::spawn(async move {
                let over = member.crew.over.clone();
                let all = stream::iter(chain).for_each_concurrent(width, |(call, held)| {
                    let member = &member;
                    async move { member.carry_out(&call, &held).await }
                });
                tokio::select! {
                    () = all => {}
                    () = over.cancelled() => {}
                }
            });
        }
        Ok(())
    }

    async fn carry_out(&self, call: &ToolCall, held: &Held) {
        if self.crew.drain.is_cancelled() {
            // it was not begun: the next pod does it
            return;
        }
        let started = std::time::Instant::now();
        let end = match self.start(call, held).await {
            Ok(Some(end)) => end,
            Ok(None) => return,
            Err(Halt::Error(error)) => {
                tracing::error!(agent = %self.id, call = %call.id, %error, "a tool call failed");
                CallEnd::error(FAILED_INSIDE)
            }
            Err(halt) => {
                tracing::debug!(agent = %self.id, call = %call.id, ?halt, "a tool call was left");
                return;
            }
        };
        tracing::info!(
            agent = %self.id,
            call = %call.id,
            tool = %call.name,
            server = call.mcp_server,
            millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            failed = end.is_error,
            "tool call ended"
        );
        if let Err(halt) = self.store_result(call, end).await {
            tracing::warn!(agent = %self.id, call = %call.id, ?halt, "a result was not stored");
        }
    }

    /// Marks the call as started and carries it out; `None` when somebody else decided about it meanwhile.
    async fn start(&self, call: &ToolCall, held: &Held) -> Flow<Option<CallEnd>> {
        if held.cancel.is_cancelled() {
            return Ok(Some(CallEnd::error(INTERRUPTED)));
        }
        let rule = match self.rule_for(call).await? {
            Ok(rule) => rule,
            Err(reason) => return Ok(Some(CallEnd::error(reason))),
        };
        let mut step = self.step().await?;
        let asks = rule.permission == Permission::AlwaysAsk;
        let started = step.start_call(&call.id, asks).await?;
        if started == (Start::NeedsApproval { is_put_off: true }) {
            step.tell(&self.approval_message(call)).await?;
        }
        step.commit().await?;
        if started != Start::Runs {
            return Ok(None);
        }
        let end = match call.kind {
            CallKind::BuiltIn => self.run_tool(call, &held.cancel).await?,
            CallKind::Mcp => match rule.server {
                Some((server, environment_id)) => {
                    self.call_server(call, &server, &environment_id, &held.cancel)
                        .await?
                }
                None => CallEnd::error(NO_TOOL),
            },
            CallKind::Platform => tokio::select! {
                end = self.call_platform(call) => end?,
                () = held.cancel.cancelled() => CallEnd::error(INTERRUPTED),
            },
            CallKind::Integration => tokio::select! {
                end = self.call_integration(call) => end?,
                () = held.cancel.cancelled() => CallEnd::error(INTERRUPTED),
            },
        };
        Ok(Some(end))
    }

    /// The environment may have changed since the model asked for the call. The error says why it cannot begin.
    async fn rule_for(&self, call: &ToolCall) -> Flow<Result<Rule, String>> {
        if matches!(call.kind, CallKind::Platform | CallKind::Integration) {
            return Ok(Ok(Rule {
                permission: Permission::AlwaysAllow,
                server: None,
            }));
        }
        let (environment, servers) = self.allowed_servers().await?;
        if call.kind == CallKind::BuiltIn {
            let permission = self.engine().permission(&environment, &call.name);
            return Ok(permission
                .map(|permission| Rule {
                    permission,
                    server: None,
                })
                .ok_or_else(|| NO_TOOL.to_owned()));
        }
        let server = servers
            .into_iter()
            .find(|server| Some(&server.name) == call.mcp_server.as_ref());
        let Some(server) = server else {
            return Ok(Err(NO_TOOL.to_owned()));
        };
        let is_meant = call
            .mcp_server_url
            .as_ref()
            .is_some_and(|url| is_same_server(url, &server.url));
        if !is_meant {
            return Ok(Err(format!(
                "The call was not carried out: the MCP server '{}' has another address since you asked for it. Call it \
                 again if you still want it.",
                server.name
            )));
        }
        Ok(server
            .tools
            .permission(&call.name)
            .map(|permission| Rule {
                permission,
                server: Some((server, environment.id)),
            })
            .ok_or_else(|| NO_TOOL.to_owned()))
    }

    async fn call_integration(&self, call: &ToolCall) -> Flow<CallEnd> {
        let engine = self.engine();
        let agent = engine.db.agent(&self.id).await?.ok_or(Halt::Gone)?;
        for integration in self.crew.integrations.iter() {
            let tools = integration.tools(&agent).await?;
            if !tools.iter().any(|tool| tool.name == call.name) {
                continue;
            }
            let desk = self.desk().await?;
            let output = integration
                .call(IntegrationCall {
                    agent: &agent,
                    tool: &call.name,
                    input: &call.input,
                    sandbox: &desk,
                })
                .await?;
            return Ok(CallEnd {
                content: output.content,
                is_error: output.is_error,
                file_ids: output.file_ids,
                ..CallEnd::default()
            });
        }
        Ok(CallEnd::error(format!(
            "You do not have the tool '{}' any more.",
            call.name
        )))
    }
}

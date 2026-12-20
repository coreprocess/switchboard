//! Tool calls: carrying out those that wait, and handing their results to the model.

use futures::{
    StreamExt,
    stream::{self, FuturesUnordered},
};
use switchboard_core::{
    content::{Block, ContentBlock, Message, Role},
    text::cut_bytes,
};
use switchboard_db::run::{CallKind, CallStatus, Thread, ToolCall};
use tokio_util::sync::CancellationToken;

use crate::{
    mcp::{McpError, tool_result},
    run::{Flow, Halt, Run},
    transcript::storable_content,
};

pub(crate) const INTERRUPTED: &str = "The user interrupted this call before it ended.";
const UNKNOWN_OUTCOME: &str = "This call was interrupted by a restart. Whether it had effects is unknown: check the \
                               state before you repeat it.";

/// Text of a result beyond this goes to a file in the sandbox.
const MAX_RESULT_BYTES: usize = 100_000;
/// What the model still sees of such a result.
const EXCERPT_BYTES: usize = 20_000;

/// How many calls of one kind a thread has running at the same time.
const PARALLEL_CALLS: usize = 12;

/// How a call ended, or what it waits for.
pub(crate) enum CallEnd {
    Done {
        content: Vec<ContentBlock>,
        is_error: bool,
    },
    Waiting(Vec<String>),
}

impl CallEnd {
    pub fn text(text: impl Into<String>) -> Self {
        Self::Done {
            content: vec![ContentBlock::text(text)],
            is_error: false,
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self::Done {
            content: vec![ContentBlock::text(text)],
            is_error: true,
        }
    }
}

impl Run {
    /// Carries out every call that can be carried out and returns the IDs of those that wait for someone.
    pub async fn settle(
        &self,
        thread: &Thread,
        calls: Vec<ToolCall>,
        interrupt: &CancellationToken,
    ) -> Flow<Vec<String>> {
        let mut waiting = Vec::new();
        let (mut toolset, mut mcp, mut platform) = (Vec::new(), Vec::new(), Vec::new());
        for call in calls {
            match (call.status, call.kind) {
                (CallStatus::Done, _) => {}
                // subagents end their own work first
                (_, CallKind::Platform) => platform.push(call),
                _ if interrupt.is_cancelled() => {
                    self.finish(thread, &call, CallEnd::error(INTERRUPTED))
                        .await?;
                }
                (CallStatus::NeedsConfirmation | CallStatus::NeedsResult, _)
                | (_, CallKind::Custom) => waiting.push(call.id),
                // this pod waits for every call it starts, so another one started this and is gone
                (CallStatus::Running, _) => {
                    self.finish(thread, &call, CallEnd::error(UNKNOWN_OUTCOME))
                        .await?;
                }
                (CallStatus::Pending, CallKind::Toolset) => toolset.push(call),
                (CallStatus::Pending, CallKind::Mcp) => mcp.push(call),
            }
        }

        // commands may build on each other; calls of servers and subagents stand for themselves
        let in_sandbox = async {
            for call in &toolset {
                self.carry_out(thread, call, interrupt).await?;
            }
            Flow::Ok(())
        };
        let on_servers = async {
            let calls: Vec<_> = mcp
                .iter()
                .map(|call| self.carry_out(thread, call, interrupt))
                .collect();
            let ended: Vec<Flow<()>> = stream::iter(calls)
                .buffer_unordered(PARALLEL_CALLS)
                .collect()
                .await;
            ended.into_iter().collect::<Flow<()>>()
        };
        let by_others = async {
            let running: FuturesUnordered<_> = platform
                .iter()
                .map(|call| self.run_platform_call(thread, call, interrupt))
                .collect();
            let ended: Vec<Flow<Vec<String>>> = running.collect().await;
            ended.into_iter().collect::<Flow<Vec<_>>>()
        };
        // every call that runs ends and stores its result, also when another one halts: nobody could tell later
        // whether a dropped one had effects
        let (in_sandbox, on_servers, by_others) = tokio::join!(in_sandbox, on_servers, by_others);
        in_sandbox?;
        on_servers?;
        waiting.extend(by_others?.into_iter().flatten());
        Ok(waiting)
    }

    async fn carry_out(
        &self,
        thread: &Thread,
        call: &ToolCall,
        interrupt: &CancellationToken,
    ) -> Flow<()> {
        if interrupt.is_cancelled() {
            return self.finish(thread, call, CallEnd::error(INTERRUPTED)).await;
        }
        if self.drain.is_cancelled() {
            return Err(Halt::Draining);
        }
        let mut step = self.step().await?;
        step.start_call(&call.id).await?;
        step.commit().await?;
        let started = std::time::Instant::now();
        let end = match call.kind {
            CallKind::Mcp => self.call_server(thread, call, interrupt).await?,
            _ => self.run_tool(thread, call, interrupt).await?,
        };
        tracing::info!(
            session = %self.session.id,
            call = %call.id,
            tool = %call.name,
            server = call.mcp_server_name,
            millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            failed = matches!(end, CallEnd::Done { is_error: true, .. }),
            "tool call ended"
        );
        self.finish(thread, call, end).await
    }

    async fn call_server(
        &self,
        thread: &Thread,
        call: &ToolCall,
        interrupt: &CancellationToken,
    ) -> Flow<CallEnd> {
        let server = thread
            .agent
            .mcp_servers
            .iter()
            .find(|server| Some(&server.name) == call.mcp_server_name.as_ref());
        let Some(server) = server else {
            return Ok(CallEnd::error("The agent has no such MCP server."));
        };
        let states = tokio::select! {
            states = self.servers.connect(std::slice::from_ref(server)) => states,
            () = interrupt.cancelled() => return Ok(CallEnd::error(INTERRUPTED)),
        };
        let connected = match states.into_iter().next() {
            Some(Ok(connected)) => connected,
            Some(Err(failed)) => {
                return Ok(CallEnd::error(format!(
                    "The MCP server '{}' is not available: {}",
                    server.name, failed.error
                )));
            }
            None => return Ok(CallEnd::error("The MCP server is not available.")),
        };
        let result = connected
            .connection
            .call(&call.name, &call.input, interrupt)
            .await;
        Ok(match result {
            Ok(result) => {
                let (content, is_error) = tool_result(result);
                CallEnd::Done { content, is_error }
            }
            Err(McpError::Cancelled) => CallEnd::error(INTERRUPTED),
            Err(McpError::Refused(reason)) => CallEnd::error(reason),
            Err(error) => CallEnd::error(format!(
                "The call of the MCP server '{}' failed: {error}",
                server.name
            )),
        })
    }

    /// Stores how the call ended; a call that waits stays open.
    pub async fn finish(&self, thread: &Thread, call: &ToolCall, end: CallEnd) -> Flow<()> {
        let CallEnd::Done { content, is_error } = end else {
            return Ok(());
        };
        let content = self.offload(thread, call, storable_content(content)).await;
        let mut step = self.step().await?;
        step.finish_call(thread, call, content, is_error).await?;
        step.commit().await?;
        Ok(())
    }

    /// Puts a text that is too long for the conversation into a file, where the agent can search it.
    async fn offload(
        &self,
        thread: &Thread,
        call: &ToolCall,
        content: Vec<ContentBlock>,
    ) -> Vec<ContentBlock> {
        let mut kept = Vec::with_capacity(content.len());
        for (index, block) in content.into_iter().enumerate() {
            let text = match block {
                ContentBlock::Text { text } if text.len() > MAX_RESULT_BYTES => text,
                other => {
                    kept.push(other);
                    continue;
                }
            };
            let path = format!("/tmp/tool-results/{}-{index}.txt", call.id);
            let saved = crate::tools::has_toolset(&thread.agent)
                && self
                    .workspace
                    .write_file(&path, text.as_bytes())
                    .await
                    .is_ok();
            let place = if saved {
                format!("the complete text is in {path}")
            } else {
                "ask for less to see the rest".to_owned()
            };
            kept.push(ContentBlock::text(format!(
                "{}\n\n[The result is {} bytes long and cut here; {place}.]",
                cut_bytes(&text, EXCERPT_BYTES),
                text.len()
            )));
        }
        kept
    }

    /// Hands the results of the finished calls to the model.
    pub async fn deliver(&self, thread: &Thread) -> Flow<()> {
        let calls = self.engine.db.open_calls(&thread.id).await?;
        let content = calls
            .into_iter()
            .map(|call| Block::ToolResult {
                tool_use_id: call.provider_call_id,
                content: call.result,
                is_error: call.is_error,
            })
            .collect();
        let message = Message {
            role: Role::User,
            content,
        };
        let mut step = self.step().await?;
        step.append_message(thread, &message).await?;
        step.deliver_results(thread).await?;
        step.commit().await?;
        Ok(())
    }
}

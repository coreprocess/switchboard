//! A model that answers as the test says.

use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use serde_json::Value;
use switchboard_core::{
    content::{Block, text_of},
    model::{
        ModelError, ModelInfo, ModelRequest, ModelResponse, ModelStop, Models, Price, Processing,
        Provider, TextSink,
    },
    money::Usd,
    usage::Usage,
};
use tokio_util::sync::CancellationToken;

pub type Answer = Result<ModelResponse, ModelError>;
type Script = dyn Fn(&ModelRequest) -> Answer + Send + Sync;

/// In place of a summary of its reasoning: the answer never comes.
const FOREVER: &str = "forever";
/// The same: the connection breaks after the text.
const BROKEN: &str = "broken";

pub struct ScriptedModels {
    script: Box<Script>,
    requests: Mutex<Vec<ModelRequest>>,
    /// Models that were taken away.
    missing: Mutex<Vec<String>>,
    /// The provider does not say which models there are.
    unknown: AtomicBool,
}

impl ScriptedModels {
    pub fn new(script: impl Fn(&ModelRequest) -> Answer + Send + Sync + 'static) -> Self {
        Self {
            script: Box::new(script),
            requests: Mutex::default(),
            missing: Mutex::default(),
            unknown: AtomicBool::default(),
        }
    }

    pub fn requests(&self) -> Vec<ModelRequest> {
        self.requests.lock().expect("no panic").clone()
    }

    pub fn take_away(&self, model: &str) {
        let mut missing = self.missing.lock().expect("no panic");
        missing.push(model.to_owned());
    }

    pub fn set_unknown(&self, unknown: bool) {
        self.unknown.store(unknown, Ordering::SeqCst);
    }

    pub fn bring_back(&self) {
        self.missing.lock().expect("no panic").clear();
    }
}

#[async_trait]
impl Models for ScriptedModels {
    async fn list(&self) -> Result<Vec<ModelInfo>, ModelError> {
        if self.unknown.load(Ordering::SeqCst) {
            return Err(ModelError::Failed("the list is out of reach".to_owned()));
        }
        let model = |id: &str, context_window: i64, price: Option<Price>| ModelInfo {
            id: id.to_owned(),
            provider: Provider::Anthropic,
            model: id.to_owned(),
            version: "1".to_owned(),
            resource: "test".to_owned(),
            processing: Processing::Eu,
            context_window,
            max_output_tokens: 1_000,
            price,
        };
        let price = Price {
            input: Usd::from_micros(1_000_000),
            cached_input: Usd::from_micros(1_000_000),
            cache_write: Usd::from_micros(1_000_000),
            output: Usd::from_micros(1_000_000),
        };
        let mut models = vec![
            model("big", 1_000_000, Some(price)),
            model("free", 1_000_000, None),
            model("small", 1_000, Some(price)),
        ];
        let missing = self.missing.lock().expect("no panic");
        models.retain(|model| !missing.contains(&model.id));
        Ok(models)
    }

    async fn respond(
        &self,
        request: ModelRequest,
        sink: &dyn TextSink,
        cancel: &CancellationToken,
    ) -> Answer {
        self.requests
            .lock()
            .expect("no panic")
            .push(request.clone());
        let response = (self.script)(&request)?;
        if response.thinking_summary.as_deref() == Some(FOREVER) {
            cancel.cancelled().await;
            return Err(ModelError::Cancelled);
        }
        for block in &response.content {
            if let Block::Text { text } = block {
                sink.text(text);
            }
        }
        if response.thinking_summary.as_deref() == Some(BROKEN) {
            return Err(ModelError::Failed("the connection broke".to_owned()));
        }
        Ok(response)
    }
}

/// Each answer uses 110 tokens and costs 110 micro-dollars.
fn response(content: Vec<Block>, stop: ModelStop) -> ModelResponse {
    ModelResponse {
        content,
        thinking_summary: None,
        stop,
        usage: Usage {
            input_tokens: 100,
            output_tokens: 10,
            list_cost_usd: Usd::from_micros(110),
            ..Usage::default()
        },
    }
}

pub fn says(text: &str) -> Answer {
    let text = Block::Text {
        text: text.to_owned(),
    };
    Ok(response(vec![text], ModelStop::EndTurn))
}

pub fn calls(tools: &[(&str, Value)]) -> Answer {
    let content = tools
        .iter()
        .enumerate()
        .map(|(index, (name, input))| Block::ToolUse {
            id: format!("call_{index}"),
            name: (*name).to_owned(),
            input: input.clone(),
        })
        .collect();
    Ok(response(content, ModelStop::ToolUse))
}

/// A request that ends only when it is cancelled.
pub fn hangs() -> Answer {
    let mut endless = response(Vec::new(), ModelStop::EndTurn);
    endless.thinking_summary = Some(FOREVER.to_owned());
    Ok(endless)
}

/// A request whose connection breaks after the model wrote this.
pub fn breaks_after(text: &str) -> Answer {
    let mut answer = says(text)?;
    answer.thinking_summary = Some(BROKEN.to_owned());
    Ok(answer)
}

/// Whether the request is of the agent with this name.
pub fn is(request: &ModelRequest, name: &str) -> bool {
    let line = format!("You are the agent \"{name}\"");
    request.system.contains(&line)
}

/// The latest message as the model reads it, results of tools included.
pub fn latest_raw(request: &ModelRequest) -> String {
    let message = request.messages.last().expect("a message");
    let parts: Vec<String> = message
        .content
        .iter()
        .map(|block| match block {
            Block::Text { text } => text.clone(),
            Block::ToolResult { content, .. } => text_of(content),
            other => format!("{other:?}"),
        })
        .collect();
    parts.join("\n")
}

/// The same without the lines that say who wrote it.
pub fn latest(request: &ModelRequest) -> String {
    let raw = latest_raw(request);
    let lines: Vec<&str> = raw
        .lines()
        .filter(|line| !line.starts_with("[switchboard:message]"))
        .collect();
    lines.join("\n")
}

/// The script of an agent that does what it is told: each line `> tool {json}` of a message is a tool call. It answers
/// with what it read last.
pub fn obedient(request: &ModelRequest) -> Answer {
    let message = request.messages.last().expect("a message");
    let wanted: Vec<(&str, Value)> = message
        .content
        .iter()
        .filter_map(|block| match block {
            Block::Text { text } => Some(text.lines()),
            _ => None,
        })
        .flatten()
        .filter_map(|line| {
            let (tool, input) = line.strip_prefix("> ")?.split_once(' ')?;
            Some((tool, serde_json::from_str(input).ok()?))
        })
        .collect();
    if wanted.is_empty() {
        return says(&latest(request));
    }
    calls(&wanted)
}

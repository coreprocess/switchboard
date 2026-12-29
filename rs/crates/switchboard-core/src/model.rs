//! The port to language models, and the catalogue of deployed ones.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use utoipa::ToSchema;

use crate::{
    content::{Block, Message},
    money::Usd,
    setup::Effort,
    usage::Usage,
};

const MAX_STRENGTHS_CHARS: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Provider {
    Anthropic,
    Openai,
}

/// Where a deployment processes requests, as its Azure SKU and region define it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Processing {
    /// The EU data zone.
    Eu,
    /// The US data zone.
    Us,
    /// Any Azure region in the world.
    Global,
    /// Only the region the resource is in.
    Region { name: String },
}

/// List prices in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Price {
    pub input: Usd,
    pub cached_input: Usd,
    /// Writing to the cache; providers without such a price charge the input price.
    pub cache_write: Usd,
    pub output: Usd,
}

impl Price {
    /// The list cost of some tokens, rounded up to a micro-dollar.
    pub fn cost(&self, usage: &Usage) -> Usd {
        let parts = [
            (usage.input_tokens, self.input),
            (usage.cache_read_input_tokens, self.cached_input),
            (usage.cache_creation_input_tokens, self.cache_write),
            (usage.output_tokens, self.output),
        ];
        // tokens × micro-dollars per million tokens = millionths of micro-dollars
        let total: i128 = parts
            .iter()
            .map(|(tokens, price)| i128::from(*tokens) * i128::from(price.micros()))
            .sum();
        let micros = (total + 999_999) / 1_000_000;
        Usd::from_micros(i64::try_from(micros).unwrap_or(i64::MAX))
    }
}

/// A deployed model an agent can use.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModelInfo {
    /// The deployment's name: what agents refer to.
    pub id: String,
    pub provider: Provider,
    /// The model behind the deployment, for example `gpt-6-sol`.
    pub model: String,
    pub version: String,
    /// The AI resource the deployment belongs to.
    pub resource: String,
    pub processing: Processing,
    pub context_window: i64,
    pub max_output_tokens: i64,
    /// Absent when Switchboard knows no price: such a model cannot be used with a budget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Price>,
}

/// What an admin says about a model; agents see it when they choose one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModelNote {
    /// 1 is the strongest league.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub league: Option<i32>,
    /// What the model is good at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strengths: Option<String>,
}

impl ModelNote {
    pub fn validate(&self) -> crate::Result<()> {
        if self.league.is_some_and(|league| !(1..=9).contains(&league)) {
            return Err(crate::Error::invalid("league: 1 (strongest) to 9"));
        }
        let chars = self
            .strengths
            .as_deref()
            .unwrap_or_default()
            .chars()
            .count();
        if chars > MAX_STRENGTHS_CHARS {
            return Err(crate::Error::invalid(format!(
                "strengths: at most {MAX_STRENGTHS_CHARS} characters"
            )));
        }
        Ok(())
    }
}

/// A tool as a model sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

/// One request. Files in messages are resolved: sources are `Base64` or `Text`, never `File`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequest {
    /// `ModelInfo::id`.
    pub model: String,
    pub system: String,
    pub tools: Vec<ToolSpec>,
    pub messages: Vec<Message>,
    pub effort: Option<Effort>,
    pub max_output_tokens: i64,
    /// The same for all requests of one conversation, so the provider finds its cache.
    pub cache_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelStop {
    EndTurn,
    ToolUse,
    MaxTokens,
    Refusal { explanation: Option<String> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelResponse {
    /// Text, tool calls and opaque blocks, in the model's order.
    pub content: Vec<Block>,
    /// What the provider shows of the model's reasoning.
    pub thinking_summary: Option<String>,
    pub stop: ModelStop,
    /// With the list cost, where a price is known.
    pub usage: Usage,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ModelError {
    #[error("the model is overloaded")]
    Overloaded,
    /// The provider takes no more requests for the moment. Which of its limits that is, only its own words tell.
    #[error("the model's rate limit is reached{}", in_the_providers_words(.code, .message))]
    RateLimited {
        /// How long the provider asks to wait.
        retry_after: Option<std::time::Duration>,
        /// The provider's name for the error; empty when it gave none.
        code: String,
        /// The provider's sentence about it; empty when it gave none.
        message: String,
    },
    #[error("the conversation is longer than the model's context window")]
    ContextTooLong,
    /// The provider no longer accepts the opaque blocks of earlier answers; the conversation goes on without them.
    #[error("the provider refused earlier reasoning: {0}")]
    StaleReasoning(String),
    #[error("no access to the model: {0}")]
    Unauthorized(String),
    /// The request will fail again as it is.
    #[error("the model refused the request: {0}")]
    Invalid(String),
    /// The connection broke or the provider failed; worth another try.
    #[error("the request to the model failed: {0}")]
    Failed(String),
    #[error("the request was cancelled")]
    Cancelled,
}

impl ModelError {
    pub const fn is_transient(&self) -> bool {
        matches!(
            self,
            Self::Overloaded | Self::RateLimited { .. } | Self::Failed(_)
        )
    }

    /// Whether the provider is busy: it works, but takes no more for now. That ends by itself, at a time nobody knows.
    pub const fn is_busy(&self) -> bool {
        matches!(self, Self::Overloaded | Self::RateLimited { .. })
    }
}

fn in_the_providers_words(code: &str, message: &str) -> String {
    match (message.is_empty(), code.is_empty()) {
        (true, true) => String::new(),
        (true, false) => format!(" ({code})"),
        (false, true) => format!(": {message}"),
        (false, false) => format!(": {message} ({code})"),
    }
}

/// Receives text while the model writes it.
pub trait TextSink: Send + Sync {
    fn text(&self, delta: &str);
}

/// The deployed models. Implementations do not retry: the caller decides and records it.
#[async_trait]
pub trait Models: Send + Sync {
    /// All models agents can use, sorted by name.
    async fn list(&self) -> Result<Vec<ModelInfo>, ModelError>;

    async fn find(&self, id: &str) -> Result<Option<ModelInfo>, ModelError> {
        Ok(self.list().await?.into_iter().find(|model| model.id == id))
    }

    /// Sends one request and returns the complete answer; text goes to the sink as it arrives. Cancelling ends the
    /// request with [`ModelError::Cancelled`].
    async fn respond(
        &self,
        request: ModelRequest,
        sink: &dyn TextSink,
        cancel: &CancellationToken,
    ) -> Result<ModelResponse, ModelError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_at_list_prices() {
        let price = Price {
            input: Usd::from_micros(4_000_000),
            cached_input: Usd::from_micros(200_000),
            cache_write: Usd::from_micros(5_000_000),
            output: Usd::from_micros(20_000_000),
        };
        let usage = Usage {
            input_tokens: 1_000_000,
            cache_read_input_tokens: 10,
            cache_creation_input_tokens: 0,
            output_tokens: 500_000,
            list_cost_usd: Usd::default(),
        };
        assert_eq!(price.cost(&usage).micros(), 14_000_002);
    }

    #[test]
    fn a_rate_limit_in_the_providers_words() {
        let limit = |code: &str, message: &str| {
            let error = ModelError::RateLimited {
                retry_after: None,
                code: code.into(),
                message: message.into(),
            };
            error.to_string()
        };
        assert_eq!(limit("", ""), "the model's rate limit is reached");
        assert_eq!(limit("429", ""), "the model's rate limit is reached (429)");
        assert_eq!(
            limit("", "Too many tokens per minute."),
            "the model's rate limit is reached: Too many tokens per minute."
        );
        assert_eq!(
            limit("rate_limit_exceeded", "Too many tokens per minute."),
            "the model's rate limit is reached: Too many tokens per minute. (rate_limit_exceeded)"
        );
    }
}

//! Claude on Azure, through the Messages API.

mod answer;
mod request;

use serde_json::Value;
use switchboard_core::model::{ModelError, ModelInfo, ModelRequest};

use self::answer::ClaudeAnswer;
use crate::{answer::Protocol, failure::ProviderError};

pub struct Messages {
    model: String,
    body: Value,
    replays_reasoning: bool,
}

impl Messages {
    pub fn new(request: &ModelRequest, info: &ModelInfo) -> Result<Self, ModelError> {
        Ok(Self {
            model: info.model.clone(),
            body: request::body(request, info)?,
            replays_reasoning: request::replays_reasoning(request, info),
        })
    }
}

impl Protocol for Messages {
    type Answer = ClaudeAnswer;

    fn path(&self) -> &'static str {
        "/anthropic/v1/messages"
    }

    fn headers(&self) -> &'static [(&'static str, &'static str)] {
        &[("anthropic-version", "2023-06-01")]
    }

    fn body(&self) -> &Value {
        &self.body
    }

    fn answer(&self) -> ClaudeAnswer {
        ClaudeAnswer::new(self.model.clone())
    }

    /// The API has one error type for all invalid requests; only the message tells them apart.
    fn recognise(&self, error: &ProviderError) -> Option<ModelError> {
        let message = error.message.as_str();
        if message.contains("prompt is too long") || message.contains("exceed context limit") {
            return Some(ModelError::ContextTooLong);
        }
        let about_reasoning = message.starts_with("messages.")
            && (message.contains("signature") || message.contains("thinking"));
        (self.replays_reasoning && about_reasoning)
            .then(|| ModelError::StaleReasoning(message.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use switchboard_core::{
        content::{Block, Message, Role},
        model::Provider,
    };

    use super::*;
    use crate::testing::{model, request};

    fn recognised(messages: Vec<Message>, message: &str) -> Option<ModelError> {
        let info = model(Provider::Anthropic, "claude-opus-5-5");
        let messages = Messages::new(&request(messages), &info).expect("a request");
        let error = json!({"type": "error", "error": {"type": "invalid_request_error", "message": message}});
        messages.recognise(&ProviderError::from_json(&error))
    }

    fn with_reasoning() -> Vec<Message> {
        let thinking = json!({"type": "thinking", "thinking": "", "signature": "s"});
        vec![Message {
            role: Role::Assistant,
            content: vec![Block::Opaque {
                provider: Provider::Anthropic,
                model: "claude-opus-5-5".into(),
                data: thinking,
            }],
        }]
    }

    #[test]
    fn refused_reasoning() {
        let changed = "messages.1.content.0: Invalid `signature` in `thinking` block. The block is bound to a \
                       different conversation.";
        assert_eq!(
            recognised(with_reasoning(), changed),
            Some(ModelError::StaleReasoning(changed.into()))
        );
        // Without reasoning in the request, leaving it out would change nothing.
        assert_eq!(recognised(Vec::new(), changed), None);
        let other = "messages.1.content.0.tool_use.input: Input should be an object";
        assert_eq!(recognised(with_reasoning(), other), None);
    }

    #[test]
    fn too_long_a_conversation() {
        let message = "prompt is too long: 2800057 tokens > 1000000 maximum";
        assert_eq!(
            recognised(Vec::new(), message),
            Some(ModelError::ContextTooLong)
        );
    }
}

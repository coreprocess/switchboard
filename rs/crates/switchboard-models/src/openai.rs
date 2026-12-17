//! OpenAI models on Azure, through the Responses API. Nothing is stored there: every request carries the whole
//! conversation, with the model's reasoning in encrypted form.

mod answer;
mod request;

use serde_json::Value;
use switchboard_core::model::{ModelError, ModelInfo, ModelRequest};

use self::answer::OpenAiAnswer;
use crate::{answer::Protocol, failure::ProviderError};

pub struct Responses {
    model: String,
    body: Value,
}

impl Responses {
    pub fn new(request: &ModelRequest, info: &ModelInfo) -> Result<Self, ModelError> {
        Ok(Self {
            model: info.model.clone(),
            body: request::body(request, info)?,
        })
    }
}

impl Protocol for Responses {
    type Answer = OpenAiAnswer;

    fn path(&self) -> &'static str {
        "/openai/v1/responses"
    }

    fn headers(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }

    fn body(&self) -> &Value {
        &self.body
    }

    fn answer(&self) -> OpenAiAnswer {
        OpenAiAnswer::new(self.model.clone())
    }

    fn recognise(&self, error: &ProviderError) -> Option<ModelError> {
        recognise(error)
    }
}

/// The same errors come as the answer to a request and inside a stream.
fn recognise(error: &ProviderError) -> Option<ModelError> {
    if error.is(&["context_length_exceeded"]) {
        return Some(ModelError::ContextTooLong);
    }
    let refuses_reasoning = error.is(&["invalid_encrypted_content"])
        || error.message.contains("'reasoning' was provided without");
    refuses_reasoning.then(|| ModelError::StaleReasoning(error.message.clone()))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn errors_with_a_meaning_of_their_own() {
        let recognised = |code: &str| {
            let error =
                json!({"error": {"type": "invalid_request_error", "code": code, "message": "no"}});
            recognise(&ProviderError::from_json(&error))
        };
        assert_eq!(
            recognised("invalid_encrypted_content"),
            Some(ModelError::StaleReasoning("no".into()))
        );
        assert_eq!(
            recognised("context_length_exceeded"),
            Some(ModelError::ContextTooLong)
        );
        assert_eq!(recognised("unsupported_value"), None);
    }
}

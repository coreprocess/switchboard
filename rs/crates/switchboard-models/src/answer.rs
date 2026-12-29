//! What the protocols have in common: a stream of JSON events that builds up one answer.

use serde_json::Value;
use switchboard_core::model::{ModelError, ModelResponse, TextSink};

use crate::{
    failure::ProviderError,
    http::{self, EventStream},
};

/// A request in a provider's form, and how that provider answers it.
pub trait Protocol {
    type Answer: Answer;

    fn path(&self) -> &'static str;
    fn headers(&self) -> &'static [(&'static str, &'static str)];
    fn body(&self) -> &Value;
    fn answer(&self) -> Self::Answer;
    /// Recognises the errors whose meaning only the provider's own words tell.
    fn recognise(&self, error: &ProviderError) -> Option<ModelError>;
}

pub trait Answer: Send {
    /// Takes in the next event and returns whether the answer is complete with it.
    fn take(&mut self, event: &Value, sink: &dyn TextSink) -> Result<bool, ModelError>;

    /// The complete answer, still without its cost.
    fn finish(self) -> ModelResponse;
}

pub async fn read<A: Answer>(
    mut answer: A,
    mut stream: EventStream,
    sink: &dyn TextSink,
) -> Result<ModelResponse, ModelError> {
    while let Some(data) = stream.next().await? {
        let event: Value = serde_json::from_str(&data)
            .map_err(|error| ModelError::Failed(format!("an unreadable event: {error}")))?;
        let is_complete = answer.take(&event, sink).inspect_err(|error| {
            http::log(stream.request_id(), error, "a model broke off an answer");
        })?;
        if is_complete {
            return Ok(answer.finish());
        }
    }
    Err(ModelError::Failed(
        "the stream ended before the answer was complete".into(),
    ))
}

/// The parts of a reasoning summary as one text.
pub fn join_summary(parts: &[String]) -> Option<String> {
    let parts: Vec<&str> = parts
        .iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

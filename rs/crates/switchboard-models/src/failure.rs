//! What went wrong, in the terms of [`ModelError`].

use std::time::Duration;

use reqwest::{StatusCode, header::HeaderMap};
use serde_json::Value;
use switchboard_core::model::ModelError;

const MAX_MESSAGE_CHARS: usize = 1000;
const MAX_NAME_CHARS: usize = 64;

/// An error as a provider describes it: in the body of a refused request, or in the middle of a stream.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ProviderError {
    /// Anthropic's `type`, OpenAI's `type` and `code`.
    kinds: Vec<String>,
    pub message: String,
}

impl ProviderError {
    /// Reads `{"error": {…}}`, or the object inside it. Gateways in front of the models use both forms.
    pub fn from_json(json: &Value) -> Self {
        let error = json
            .get("error")
            .filter(|error| !error.is_null())
            .unwrap_or(json);
        let text = |key: &str| error.get(key).and_then(Value::as_str).map(str::to_owned);
        // some gateways give the HTTP status as the code, as a number
        let number = |key: &str| {
            error
                .get(key)
                .and_then(Value::as_u64)
                .map(|code| code.to_string())
        };
        let message = text("message").or_else(|| error.as_str().map(str::to_owned));
        let code = text("code").or_else(|| number("code"));
        Self {
            kinds: [text("type"), code].into_iter().flatten().collect(),
            message: message
                .unwrap_or_default()
                .chars()
                .take(MAX_MESSAGE_CHARS)
                .collect(),
        }
    }

    pub fn is(&self, kinds: &[&str]) -> bool {
        self.kinds.iter().any(|kind| kinds.contains(&kind.as_str()))
    }

    /// The failure when there is no HTTP status to go by.
    pub fn into_model_error(self) -> ModelError {
        if self.is_overload() {
            ModelError::Overloaded
        } else if self.is(&[
            "rate_limit_error",
            "rate_limit_exceeded",
            "too_many_requests",
        ]) {
            self.into_rate_limit(None)
        } else if self.is(&["authentication_error", "permission_error"]) {
            ModelError::Unauthorized(self.describe())
        } else if self.is(&["invalid_request_error", "invalid_prompt", "content_filter"]) {
            ModelError::Invalid(self.describe())
        } else {
            ModelError::Failed(self.describe())
        }
    }

    fn is_overload(&self) -> bool {
        self.is(&["overloaded_error", "server_is_overloaded", "slow_down"])
    }

    fn describe(self) -> String {
        if self.message.is_empty() {
            self.kinds.join(", ")
        } else {
            self.message
        }
    }

    /// Keeps what the provider says: it has several limits, and only its words tell which one was reached.
    fn into_rate_limit(self, retry_after: Option<Duration>) -> ModelError {
        ModelError::RateLimited {
            retry_after,
            code: self.code(),
            message: self.message,
        }
    }

    /// The provider's names for the error, which also go to the log: only what looks like a name is one, since a
    /// gateway may fill these fields with anything. An event in a stream that carries the error itself has the type
    /// `error`, which names nothing.
    fn code(&self) -> String {
        let names: Vec<&str> = self
            .kinds
            .iter()
            .map(String::as_str)
            .filter(|kind| *kind != "error" && is_name(kind))
            .collect();
        names.join("/")
    }
}

fn is_name(text: &str) -> bool {
    let is_of_a_name = |byte: u8| byte.is_ascii_alphanumeric() || b"_-.".contains(&byte);
    !text.is_empty() && text.len() <= MAX_NAME_CHARS && text.bytes().all(is_of_a_name)
}

/// The failure of a request answered with an error status.
pub fn from_status(status: StatusCode, headers: &HeaderMap, error: ProviderError) -> ModelError {
    if status == StatusCode::TOO_MANY_REQUESTS {
        return error.into_rate_limit(retry_after(headers));
    }
    let overloaded = error.is_overload();
    let described = match error.describe() {
        message if message.is_empty() => format!("HTTP status {status}"),
        message => message,
    };
    match status.as_u16() {
        503 | 529 => ModelError::Overloaded,
        401 | 403 => ModelError::Unauthorized(described),
        // The request has more bytes than the API takes. Only a shorter conversation helps, as with too many tokens.
        413 => ModelError::ContextTooLong,
        _ if overloaded => ModelError::Overloaded,
        408 => ModelError::Failed(described),
        _ if status.is_client_error() => ModelError::Invalid(described),
        _ => ModelError::Failed(described),
    }
}

fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let number = |name: &str| headers.get(name)?.to_str().ok()?.trim().parse::<u64>().ok();
    number("retry-after-ms")
        .map(Duration::from_millis)
        .or_else(|| number("retry-after").map(Duration::from_secs))
}

#[cfg(test)]
mod tests {
    use reqwest::header::HeaderValue;
    use serde_json::json;

    use super::*;

    fn failure(status: u16, body: &Value) -> ModelError {
        let status = StatusCode::from_u16(status).expect("a status");
        from_status(status, &HeaderMap::new(), ProviderError::from_json(body))
    }

    #[test]
    fn statuses() {
        let body = json!({"error": {"type": "x", "message": "no"}});
        assert_eq!(failure(529, &body), ModelError::Overloaded);
        assert_eq!(failure(503, &body), ModelError::Overloaded);
        assert_eq!(failure(500, &body), ModelError::Failed("no".into()));
        assert_eq!(failure(408, &body), ModelError::Failed("no".into()));
        assert_eq!(failure(403, &body), ModelError::Unauthorized("no".into()));
        assert_eq!(failure(404, &body), ModelError::Invalid("no".into()));
        assert_eq!(failure(413, &body), ModelError::ContextTooLong);
        let overloaded = json!({"type": "error", "error": {"type": "overloaded_error"}});
        assert_eq!(failure(500, &overloaded), ModelError::Overloaded);
    }

    #[test]
    fn bodies_of_gateways() {
        let flat = json!({"statusCode": 401, "message": "Access denied"});
        assert_eq!(
            failure(401, &flat),
            ModelError::Unauthorized("Access denied".into())
        );
        let unreadable = failure(502, &Value::Null);
        assert_eq!(
            unreadable,
            ModelError::Failed("HTTP status 502 Bad Gateway".into())
        );
    }

    #[test]
    fn the_wait_after_a_rate_limit() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("30"));
        assert_eq!(retry_after(&headers), Some(Duration::from_secs(30)));
        headers.insert("retry-after-ms", HeaderValue::from_static("1500"));
        assert_eq!(retry_after(&headers), Some(Duration::from_millis(1500)));
        assert_eq!(retry_after(&HeaderMap::new()), None);
    }

    #[test]
    fn a_rate_limit_keeps_what_the_provider_says() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("33"));
        let refused = |body: Value| {
            let status = StatusCode::TOO_MANY_REQUESTS;
            from_status(status, &headers, ProviderError::from_json(&body))
        };
        let limit = |code: &str, message: &str| ModelError::RateLimited {
            retry_after: Some(Duration::from_secs(33)),
            code: code.into(),
            message: message.into(),
        };
        let openai = json!({"error": {"code": "429", "message": "Too many tokens per minute."}});
        assert_eq!(refused(openai), limit("429", "Too many tokens per minute."));
        let anthropic =
            json!({"type": "error", "error": {"type": "rate_limit_error", "message": "Slower."}});
        assert_eq!(refused(anthropic), limit("rate_limit_error", "Slower."));
        let both =
            json!({"error": {"type": "requests", "code": "rate_limit_exceeded", "message": ""}});
        assert_eq!(refused(both), limit("requests/rate_limit_exceeded", ""));
        assert_eq!(refused(Value::Null), limit("", ""));
        let number = json!({"error": {"code": 429, "message": "Too many requests."}});
        assert_eq!(refused(number), limit("429", "Too many requests."));
        // the status decides, whatever the body calls it
        let busy = json!({"error": {"type": "overloaded_error", "message": "Busy."}});
        assert_eq!(refused(busy), limit("overloaded_error", "Busy."));
    }

    #[test]
    fn only_names_count_as_a_code() {
        let code = |kind: &str| ProviderError::from_json(&json!({"type": kind})).code();
        assert_eq!(code("rate_limit_error"), "rate_limit_error");
        assert_eq!(code("Rate-Limit.2"), "Rate-Limit.2");
        assert_eq!(code("what the user wrote"), "");
        assert_eq!(code("line\nbreak"), "");
        assert_eq!(code(&"x".repeat(MAX_NAME_CHARS + 1)), "");
    }

    #[test]
    fn errors_in_a_stream() {
        let error = |body: Value| ProviderError::from_json(&body).into_model_error();
        assert_eq!(
            error(json!({"type": null, "code": "rate_limit_exceeded", "message": "slower"})),
            ModelError::RateLimited {
                retry_after: None,
                code: "rate_limit_exceeded".into(),
                message: "slower".into(),
            }
        );
        // the event is the error: its type names the event, not the limit
        assert_eq!(
            error(json!({"type": "error", "code": "rate_limit_exceeded", "message": "slower"})),
            ModelError::RateLimited {
                retry_after: None,
                code: "rate_limit_exceeded".into(),
                message: "slower".into(),
            }
        );
        assert_eq!(
            error(json!({"error": {"type": "overloaded_error", "message": "busy"}})),
            ModelError::Overloaded
        );
        assert_eq!(
            error(json!({"error": {"type": "api_error", "message": "broken"}})),
            ModelError::Failed("broken".into())
        );
    }
}

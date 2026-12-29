//! The models deployed on Azure, behind the port of `switchboard-core`.

use std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use switchboard_core::{
    azure::TokenSource,
    model::{ModelError, ModelInfo, ModelRequest, ModelResponse, Models, Provider, TextSink},
};
use tokio_util::sync::CancellationToken;

use crate::{
    answer::{self, Protocol},
    anthropic::Messages,
    catalog::{Catalog, Deployment, config::CatalogConfig},
    http::{self, Endpoint},
    openai::Responses,
};

const SCOPE: &str = "https://ai.azure.com/.default";

pub struct AzureModels {
    catalog: Catalog,
    tokens: Arc<dyn TokenSource>,
    http: reqwest::Client,
    max_silence: Duration,
}

impl AzureModels {
    /// Fails only when the HTTP client cannot be set up. Models are listed when they are first asked for.
    pub fn new(config: CatalogConfig, tokens: Arc<dyn TokenSource>) -> reqwest::Result<Self> {
        let http = http::client()?;
        Ok(Self {
            catalog: Catalog::new(config, Arc::clone(&tokens), http.clone()),
            tokens,
            http,
            max_silence: http::MAX_SILENCE,
        })
    }

    async fn answer(
        &self,
        request: &ModelRequest,
        sink: &dyn TextSink,
    ) -> Result<ModelResponse, ModelError> {
        let deployment = self.catalog.find(&request.model).await?.ok_or_else(|| {
            ModelError::Invalid(format!("there is no deployed model '{}'", request.model))
        })?;
        let mut response = match deployment.info.provider {
            Provider::Anthropic => {
                let messages = Messages::new(request, &deployment.info)?;
                self.call(&deployment, &messages, sink).await
            }
            Provider::Openai => {
                let responses = Responses::new(request, &deployment.info)?;
                self.call(&deployment, &responses, sink).await
            }
        }?;
        if let Some(tariff) = &deployment.tariff {
            response.usage.list_cost_usd = tariff.cost(&response.usage);
        }
        Ok(response)
    }

    async fn call(
        &self,
        deployment: &Deployment,
        protocol: &impl Protocol,
        sink: &dyn TextSink,
    ) -> Result<ModelResponse, ModelError> {
        // Usually Entra ID is out of reach for a moment; a lasting problem shows in the message after the retries.
        let token = self
            .tokens
            .token(SCOPE)
            .await
            .map_err(|error| ModelError::Failed(error.to_string()))?;
        let endpoint = Endpoint {
            base: &deployment.endpoint,
            token: &token,
            max_silence: self.max_silence,
        };
        let stream = http::send(&self.http, &endpoint, protocol).await?;
        answer::read(protocol.answer(), stream, sink).await
    }
}

#[async_trait]
impl Models for AzureModels {
    async fn list(&self) -> Result<Vec<ModelInfo>, ModelError> {
        let deployments = self.catalog.deployments().await?;
        Ok(deployments
            .iter()
            .map(|deployment| deployment.info.clone())
            .collect())
    }

    async fn find(&self, id: &str) -> Result<Option<ModelInfo>, ModelError> {
        Ok(self.catalog.find(id).await?.map(|found| found.info))
    }

    async fn respond(
        &self,
        request: ModelRequest,
        sink: &dyn TextSink,
        cancel: &CancellationToken,
    ) -> Result<ModelResponse, ModelError> {
        // Dropping the work closes the connection, which also stops the model.
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(ModelError::Cancelled),
            response = self.answer(&request, sink) => response,
        }
    }
}

#[cfg(test)]
mod tests {
    use axum::{
        Json, Router,
        body::{Body, Bytes},
        extract::State,
        http::{HeaderMap, StatusCode},
        response::IntoResponse,
        routing::post,
    };
    use futures::{StreamExt, stream};
    use serde_json::{Value, json};
    use switchboard_core::content::{ContentBlock, Message};

    use super::*;
    use crate::testing::{self, Collected, FixedToken};

    const CLAUDE: &str = include_str!("../tests/fixtures/claude_text.sse");
    const OPENAI: &str = include_str!("../tests/fixtures/openai_text.sse");

    /// How the API behaves in a test.
    #[derive(Clone, Copy)]
    enum Behaviour {
        Answers,
        /// Sends the beginning of an answer, then nothing.
        FallsSilent,
        /// Closes the connection in the middle of an answer.
        BreaksOff,
        LimitsRates,
    }

    fn respond(behaviour: Behaviour, answer: &'static str) -> axum::response::Response {
        let beginning = || stream::iter([Ok::<_, std::io::Error>(Bytes::from(&answer[..900]))]);
        match behaviour {
            Behaviour::Answers => answer.into_response(),
            Behaviour::FallsSilent => {
                Body::from_stream(beginning().chain(stream::pending())).into_response()
            }
            Behaviour::BreaksOff => Body::from_stream(beginning()).into_response(),
            Behaviour::LimitsRates => {
                let error = json!({"error": {"code": "rate_limit_exceeded", "message": "slower"}});
                let headers = [("retry-after", "7")];
                (StatusCode::TOO_MANY_REQUESTS, headers, Json(error)).into_response()
            }
        }
    }

    async fn models(behaviour: Behaviour) -> AzureModels {
        let claude = |State(behaviour), headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer invented");
            assert_eq!(headers["anthropic-version"], "2023-06-01");
            assert_eq!(body["model"], "opus");
            respond(behaviour, CLAUDE)
        };
        let openai = |State(behaviour), headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["authorization"], "Bearer invented");
            assert_eq!(body["model"], "sol");
            respond(behaviour, OPENAI)
        };
        let router = Router::new()
            .route("/anthropic/v1/messages", post(claude))
            .route("/openai/v1/responses", post(openai))
            .with_state(behaviour);
        let endpoint = testing::serve(router).await;
        let catalog = json!([
            {"id": "opus", "model": "claude-opus-5-5", "endpoint": endpoint},
            {"id": "sol", "model": "gpt-6-sol", "endpoint": endpoint, "processing": {"type": "eu"}},
        ]);
        let config = CatalogConfig::parse("", &catalog.to_string()).expect("a configuration");
        let mut models = AzureModels::new(config, Arc::new(FixedToken)).expect("a client");
        models.max_silence = Duration::from_millis(200);
        models
    }

    async fn ask(
        models: &AzureModels,
        model: &str,
        cancel: &CancellationToken,
    ) -> (Result<ModelResponse, ModelError>, String) {
        let mut request = testing::request(vec![Message::user([ContentBlock::text("Trees?")])]);
        request.model = model.into();
        let sink = Collected::default();
        let response = models.respond(request, &sink, cancel).await;
        (response, sink.text())
    }

    #[tokio::test]
    async fn both_providers_answer_with_their_cost() {
        let models = models(Behaviour::Answers).await;
        for (model, price) in [("opus", [4, 20].map(f64::from)), ("sol", [2.4, 12.0])] {
            let (response, text) = ask(&models, model, &CancellationToken::new()).await;
            let usage = response.expect("an answer").usage;
            assert!(text.contains("Oak"), "{text}");
            #[allow(clippy::cast_precision_loss)]
            let cost = usage.input_tokens as f64 * price[0] + usage.output_tokens as f64 * price[1];
            #[allow(clippy::cast_precision_loss)]
            let charged = usage.list_cost_usd.micros() as f64;
            assert!(cost > 0.0 && (charged - cost).abs() <= 1.0, "{model}");
        }
    }

    #[tokio::test]
    async fn an_unknown_model() {
        let models = models(Behaviour::Answers).await;
        let (response, _) = ask(&models, "other", &CancellationToken::new()).await;
        assert!(matches!(response, Err(ModelError::Invalid(_))));
        assert_eq!(models.find("other").await, Ok(None));
        assert_eq!(models.list().await.expect("a list").len(), 2);
    }

    #[tokio::test]
    async fn cancelling_ends_a_silent_stream() {
        let mut models = models(Behaviour::FallsSilent).await;
        models.max_silence = Duration::from_secs(60);
        let cancel = CancellationToken::new();
        let canceller = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            cancel.cancel();
        };
        let asking = ask(&models, "opus", &cancel);
        let both = async { tokio::join!(asking, canceller) };
        let ((response, _), ()) = tokio::time::timeout(Duration::from_secs(5), both)
            .await
            .expect("a prompt end");
        assert_eq!(response, Err(ModelError::Cancelled));
    }

    #[tokio::test]
    async fn silence_and_broken_streams_are_failures() {
        for behaviour in [Behaviour::FallsSilent, Behaviour::BreaksOff] {
            let models = models(behaviour).await;
            for model in ["opus", "sol"] {
                let (response, _) = ask(&models, model, &CancellationToken::new()).await;
                assert!(
                    matches!(response, Err(ModelError::Failed(_))),
                    "{response:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_rate_limit_says_how_long_to_wait() {
        let models = models(Behaviour::LimitsRates).await;
        let (response, _) = ask(&models, "sol", &CancellationToken::new()).await;
        let limit = ModelError::RateLimited {
            retry_after: Some(Duration::from_secs(7)),
            code: "rate_limit_exceeded".into(),
            message: "slower".into(),
        };
        assert_eq!(response, Err(limit));
    }
}

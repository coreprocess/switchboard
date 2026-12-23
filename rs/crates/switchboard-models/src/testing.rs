//! Helpers of the unit tests.

use std::{path::PathBuf, sync::Mutex};

use async_trait::async_trait;
use axum::Router;
use switchboard_core::{
    azure::{TokenError, TokenSource},
    content::Message,
    model::{ModelInfo, ModelRequest, Processing, Provider, TextSink},
    setup::Effort,
};
use url::Url;

/// Serves the routes on a port of this machine until the test ends.
pub async fn serve(router: Router) -> Url {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a free port");
    let address = listener.local_addr().expect("an address");
    tokio::spawn(async move { axum::serve(listener, router).await });
    Url::parse(&format!("http://{address}")).expect("an address")
}

pub fn temporary_file(name: &str, content: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!("switchboard-{}-{name}", std::process::id()));
    std::fs::write(&path, content).expect("a writable directory");
    path
}

#[derive(Default)]
pub struct Collected(Mutex<String>);

impl Collected {
    pub fn text(&self) -> String {
        self.0.lock().expect("no panic").clone()
    }
}

impl TextSink for Collected {
    fn text(&self, delta: &str) {
        self.0.lock().expect("no panic").push_str(delta);
    }
}

pub fn model(provider: Provider, model: &str) -> ModelInfo {
    ModelInfo {
        id: "deployment".into(),
        provider,
        model: model.into(),
        version: "1".into(),
        resource: "example".into(),
        processing: Processing::Global,
        context_window: 1_000_000,
        max_output_tokens: 128_000,
        price: None,
    }
}

pub fn request(messages: Vec<Message>) -> ModelRequest {
    ModelRequest {
        model: "deployment".into(),
        system: "You help.".into(),
        tools: Vec::new(),
        messages,
        effort: Some(Effort::High),
        max_output_tokens: 1000,
        cache_key: "conversation".into(),
    }
}

pub struct FixedToken;

#[async_trait]
impl TokenSource for FixedToken {
    async fn token(&self, _scope: &str) -> Result<String, TokenError> {
        Ok("invented".into())
    }
}

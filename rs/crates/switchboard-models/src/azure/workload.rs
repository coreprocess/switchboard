//! Microsoft Entra Workload ID: the cluster gives the pod a signed token, which Entra exchanges for access tokens.

use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use serde::Deserialize;
use switchboard_core::azure::TokenError;
use url::Url;

use super::{AccessToken, TokenIssuer};

const DEFAULT_AUTHORITY: &str = "https://login.microsoftonline.com/";
const ASSERTION_TYPE: &str = "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) struct WorkloadIdentity {
    endpoint: Url,
    client_id: String,
    token_file: PathBuf,
    http: reqwest::Client,
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    expires_in: u64,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
    #[serde(default)]
    error_description: String,
}

impl WorkloadIdentity {
    pub(super) fn new(
        tenant: &str,
        client_id: String,
        token_file: PathBuf,
        authority: Option<&str>,
    ) -> Result<Self, TokenError> {
        let authority = authority.unwrap_or(DEFAULT_AUTHORITY).trim_end_matches('/');
        let endpoint = Url::parse(&format!("{authority}/{tenant}/oauth2/v2.0/token"))
            .map_err(|error| TokenError(format!("AZURE_AUTHORITY_HOST: {error}")))?;
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| TokenError(error.to_string()))?;
        Ok(Self {
            endpoint,
            client_id,
            token_file,
            http,
        })
    }
}

#[async_trait]
impl TokenIssuer for WorkloadIdentity {
    async fn issue(&self, identity: Option<&str>, scope: &str) -> Result<AccessToken, TokenError> {
        // Read every time: the cluster replaces the file before the token in it expires.
        let assertion = tokio::fs::read_to_string(&self.token_file)
            .await
            .map_err(|error| TokenError(format!("AZURE_FEDERATED_TOKEN_FILE: {error}")))?;
        let asked_at = SystemTime::now();
        let response = self
            .http
            .post(self.endpoint.clone())
            .form(&[
                ("grant_type", "client_credentials"),
                ("client_id", identity.unwrap_or(&self.client_id)),
                ("scope", scope),
                ("client_assertion_type", ASSERTION_TYPE),
                ("client_assertion", assertion.trim()),
            ])
            .send()
            .await
            .map_err(unreachable)?;
        let status = response.status();
        let body = response.bytes().await.map_err(unreachable)?;
        if !status.is_success() {
            return Err(TokenError(refusal(status, &body)));
        }
        let granted: Granted = serde_json::from_slice(&body)
            // The error's text could quote the body, which holds the token.
            .map_err(|_| TokenError("Microsoft Entra ID sent no token".into()))?;
        Ok(AccessToken {
            secret: granted.access_token,
            expires_at: asked_at + Duration::from_secs(granted.expires_in),
        })
    }
}

fn unreachable(error: reqwest::Error) -> TokenError {
    TokenError(format!(
        "cannot reach Microsoft Entra ID: {}",
        error.without_url()
    ))
}

fn refusal(status: reqwest::StatusCode, body: &[u8]) -> String {
    let Ok(refused) = serde_json::from_slice::<Refused>(body) else {
        return format!("Microsoft Entra ID answered {status}");
    };
    // The lines after the first one are trace IDs.
    let description = refused.error_description.lines().next().unwrap_or_default();
    format!("Microsoft Entra ID: {}: {description}", refused.error)
}

#[cfg(test)]
mod tests {
    use axum::{Form, Json, Router, http::StatusCode, routing::post};
    use serde_json::{Value, json};

    use super::*;
    use crate::testing;

    type Fields = std::collections::HashMap<String, String>;

    async fn token(Form(form): Form<Fields>) -> (StatusCode, Json<Value>) {
        let complete = form["grant_type"] == "client_credentials"
            && form["client_assertion_type"] == ASSERTION_TYPE
            && form["client_assertion"] == "signed-by-the-cluster"
            && ["client", "other-client"].contains(&form["client_id"].as_str());
        if complete && form["scope"] == "https://example.com/.default" {
            return (
                StatusCode::OK,
                Json(
                    json!({"token_type": "Bearer", "expires_in": 3599, "access_token": format!("token of {}", form["client_id"])}),
                ),
            );
        }
        let refusal =
            json!({"error": "invalid_scope", "error_description": "AADSTS1: no\r\nTrace ID: 1"});
        (StatusCode::BAD_REQUEST, Json(refusal))
    }

    async fn identity(token_file: &std::path::Path) -> WorkloadIdentity {
        let router = Router::new().route("/tenant/oauth2/v2.0/token", post(token));
        let authority = testing::serve(router).await;
        WorkloadIdentity::new(
            "tenant",
            "client".into(),
            token_file.into(),
            Some(authority.as_str()),
        )
        .expect("an identity")
    }

    #[tokio::test]
    async fn exchanges_the_token_of_the_cluster() {
        let file = testing::temporary_file("workload-token", "signed-by-the-cluster\n");
        let identity = identity(&file).await;
        let token = identity.issue(None, "https://example.com/.default").await;
        let token = token.expect("a token");
        assert_eq!(token.secret, "token of client");
        assert!(token.expires_at > SystemTime::now() + Duration::from_secs(3500));
        let other = identity.issue(Some("other-client"), "https://example.com/.default");
        assert_eq!(
            other.await.expect("a token").secret,
            "token of other-client"
        );
        let error = identity.issue(None, "other").await.err().expect("an error");
        assert_eq!(error.0, "Microsoft Entra ID: invalid_scope: AADSTS1: no");
    }
}

//! Signing in to MCP servers: discovery, registration as a client, authorization code with PKCE, refresh.

use std::time::Duration;

use base64::{Engine as _, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use sha2::{Digest, Sha256};
use switchboard_core::{
    Error, Result, Timestamp, credential::Credential, credential::CredentialAuth, id::random_token,
};
use switchboard_db::credentials::{OauthSecret, Secret};
use time::OffsetDateTime;
use url::Url;
use utoipa::ToSchema;

use super::{Denial, McpHttp, OauthError, Renewal, TokenRefusal, describe, transport};

const TIMEOUT: Duration = Duration::from_secs(20);
/// How long a person may take for a sign-in.
const FLOW_LIFETIME: Duration = Duration::from_secs(15 * 60);
const CLIENT_NAME: &str = "Switchboard";

/// What the browser's return needs; stored encrypted.
#[derive(Serialize, Deserialize)]
struct Flow {
    verifier: String,
    redirect_uri: String,
    issuer: String,
    issuer_in_response: bool,
    token_endpoint: String,
    client_id: String,
    client_secret: Option<String>,
    resource: String,
}

#[derive(Deserialize)]
struct ResourceMetadata {
    resource: Option<String>,
    #[serde(default)]
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Vec<String>,
}

#[derive(Deserialize)]
struct ServerMetadata {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    registration_endpoint: Option<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
}

#[derive(Deserialize)]
struct Registration {
    client_id: String,
    client_secret: Option<String>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_in: Option<i64>,
}

#[derive(Deserialize, Default)]
struct ErrorAnswer {
    #[serde(default)]
    error: String,
    #[serde(default)]
    error_description: String,
}

/// What the browser brings back from a sign-in, as the server put it into the address.
#[derive(Deserialize, ToSchema)]
pub struct SignInResult {
    pub state: String,
    pub code: Option<String>,
    pub iss: Option<String>,
    pub error: Option<String>,
    pub error_description: Option<String>,
}

/// Why no tokens came, with the words for people, which may hold what the authorization server wrote.
pub(super) enum RefreshError {
    /// The sign-in is over; a person has to repeat it.
    Refused(Denial, String),
    /// Worth another try later.
    Failed(Renewal, String),
}

impl McpHttp {
    /// Prepares a sign-in for the credential and returns the page the person has to open; only they can finish it.
    pub async fn start_sign_in(
        &self,
        credential_id: &str,
        person_id: &str,
        redirect_uri: &str,
    ) -> Result<Url> {
        let credential = self
            .db
            .credential(credential_id)
            .await?
            .ok_or_else(|| Error::not_found("the credential"))?;
        let CredentialAuth::McpOauth { mcp_server_url } = &credential.auth else {
            return Err(Error::invalid("the credential is not a sign-in"));
        };
        let server = Url::parse(mcp_server_url).map_err(Error::internal)?;
        let resource = self.discover_resource(&server).await?;
        let metadata = self.discover_server(&server, &resource).await?;
        let client = self.register(&server, &metadata, redirect_uri).await?;

        let state = random_token(43);
        let verifier = random_token(64);
        let mut page = endpoint(&server, &metadata.authorization_endpoint)?;
        let target = resource
            .resource
            .clone()
            .unwrap_or_else(|| mcp_server_url.clone());
        page.query_pairs_mut()
            .append_pair("response_type", "code")
            .append_pair("client_id", &client.client_id)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("state", &state)
            .append_pair("code_challenge", &challenge(&verifier))
            .append_pair("code_challenge_method", "S256")
            .append_pair("resource", &target);
        if !resource.scopes_supported.is_empty() {
            page.query_pairs_mut()
                .append_pair("scope", &resource.scopes_supported.join(" "));
        }
        let flow = Flow {
            verifier,
            redirect_uri: redirect_uri.to_owned(),
            issuer: metadata.issuer,
            issuer_in_response: metadata.authorization_response_iss_parameter_supported,
            token_endpoint: endpoint(&server, &metadata.token_endpoint)?.into(),
            client_id: client.client_id,
            client_secret: client.client_secret,
            resource: target,
        };
        let expires_at = OffsetDateTime::now_utc() + FLOW_LIFETIME;
        self.db
            .start_flow(&state, credential_id, person_id, &flow, expires_at.into())
            .await?;
        Ok(page)
    }

    /// Exchanges the code the browser brought back for tokens and stores them with the credential.
    pub async fn finish_sign_in(
        &self,
        person_id: &str,
        result: SignInResult,
    ) -> Result<Credential> {
        let (credential_id, flow): (String, Flow) = self
            .db
            .take_flow(&result.state, person_id)
            .await?
            .ok_or_else(unknown_sign_in)?;
        if let Some(error) = result.error {
            let detail = result.error_description.unwrap_or(error);
            return Err(Error::invalid(format!("the sign-in was refused: {detail}")));
        }
        // a code of another server must not be sent to this one
        let other_issuer = match &result.iss {
            Some(issuer) => issuer != &flow.issuer,
            None => flow.issuer_in_response,
        };
        if other_issuer {
            return Err(Error::invalid("the sign-in came back from another server"));
        }
        let code = result
            .code
            .ok_or_else(|| Error::invalid("the sign-in came back without a code"))?;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("redirect_uri", &flow.redirect_uri),
            ("code_verifier", &flow.verifier),
            ("client_id", &flow.client_id),
            ("resource", &flow.resource),
        ];
        if let Some(secret) = &flow.client_secret {
            form.push(("client_secret", secret));
        }
        let tokens = self
            .request_tokens(&flow.token_endpoint, &form)
            .await
            .map_err(
                |(RefreshError::Refused(_, reason) | RefreshError::Failed(_, reason))| {
                    Error::invalid(format!("the sign-in could not be completed: {reason}"))
                },
            )?;
        let secret = Secret::Oauth(OauthSecret {
            expires_at: expiry(tokens.expires_in),
            access_token: tokens.access_token,
            refresh_token: tokens.refresh_token,
            token_endpoint: flow.token_endpoint,
            client_id: flow.client_id,
            client_secret: flow.client_secret,
            resource: Some(flow.resource),
        });
        self.db.store_secret(&credential_id, &secret).await?;
        self.db
            .credential(&credential_id)
            .await?
            .ok_or_else(|| Error::not_found("the credential"))
    }

    pub(super) async fn refresh(
        &self,
        current: &OauthSecret,
    ) -> std::result::Result<OauthSecret, RefreshError> {
        let Some(refresh_token) = &current.refresh_token else {
            let expired = "the sign-in has expired".to_owned();
            return Err(RefreshError::Refused(Denial::SignInExpired, expired));
        };
        let mut form = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token.as_str()),
            ("client_id", &current.client_id),
        ];
        if let Some(secret) = &current.client_secret {
            form.push(("client_secret", secret));
        }
        if let Some(resource) = &current.resource {
            form.push(("resource", resource));
        }
        let tokens = self.request_tokens(&current.token_endpoint, &form).await?;
        Ok(OauthSecret {
            expires_at: expiry(tokens.expires_in),
            access_token: tokens.access_token,
            // servers that do not rotate send none: the old one stays valid
            refresh_token: tokens
                .refresh_token
                .or_else(|| current.refresh_token.clone()),
            ..current.clone()
        })
    }

    async fn request_tokens(
        &self,
        url: &str,
        form: &[(&str, &str)],
    ) -> std::result::Result<Tokens, RefreshError> {
        let response = self
            .http
            .post(url)
            .header(header::ACCEPT, "application/json")
            .form(form)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|error| {
                let transport = transport(&error);
                RefreshError::Failed(Renewal::Transport(transport), transport.words().to_owned())
            })?;
        let status = response.status();
        if status.is_success() {
            return response.json().await.map_err(|_| {
                let empty = "the answer holds no tokens".to_owned();
                RefreshError::Failed(Renewal::NoTokens, empty)
            });
        }
        let ErrorAnswer {
            error,
            error_description,
        } = response.json().await.unwrap_or_default();
        let reason = format!("status {}: {error} {error_description}", status.as_u16());
        let reason = reason.trim_end().to_owned();
        // what stays of it from one try to the next: the status and a code the standards know
        let refusal = TokenRefusal {
            status: status.as_u16(),
            error: OauthError::of(&error),
        };
        if status == StatusCode::UNAUTHORIZED || refusal.error.is_final() {
            return Err(RefreshError::Refused(
                Denial::RenewalRefused(refusal),
                reason,
            ));
        }
        Err(RefreshError::Failed(Renewal::Refused(refusal), reason))
    }

    /// Which authorization server protects the MCP server: it says so when asked without a token, or at a
    /// well-known place.
    async fn discover_resource(&self, server: &Url) -> Result<ResourceMetadata> {
        let mut places = Vec::new();
        let response = self
            .http
            .get(server.clone())
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|error| Error::invalid(describe(&error)))?;
        let hint = response
            .headers()
            .get(header::WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .and_then(metadata_hint);
        if let Some(hint) = hint {
            places.push(endpoint(server, &hint)?);
        }
        places.extend(well_known(server, "oauth-protected-resource"));
        let mut other = None;
        for place in places {
            let metadata: Option<ResourceMetadata> = self.get_json(place).await?;
            let Some(metadata) = metadata else { continue };
            match &metadata.resource {
                Some(resource) if !covers(resource, server) => other = Some(resource.clone()),
                _ => return Ok(metadata),
            }
        }
        // a token for something else must not be asked for in this server's name
        if let Some(resource) = other {
            return Err(Error::invalid(format!(
                "the server names '{resource}' as what is protected, which is not its own address"
            )));
        }
        // servers older than this discovery are their own authorization server
        Ok(ResourceMetadata {
            resource: None,
            authorization_servers: Vec::new(),
            scopes_supported: Vec::new(),
        })
    }

    async fn discover_server(
        &self,
        server: &Url,
        resource: &ResourceMetadata,
    ) -> Result<ServerMetadata> {
        let issuer = match resource.authorization_servers.first() {
            Some(issuer) => endpoint(server, issuer)?,
            None => server.join("/").map_err(Error::internal)?,
        };
        let mut places = well_known(&issuer, "oauth-authorization-server");
        places.extend(well_known(&issuer, "openid-configuration"));
        // OpenID providers put it behind the issuer's path
        let path = issuer.path().trim_end_matches('/');
        places.extend(issuer.join(&format!("{path}/.well-known/openid-configuration")));
        let mut other = None;
        for place in places {
            let metadata: Option<ServerMetadata> = self.get_json(place).await?;
            match metadata {
                Some(metadata) if is_issuer(&metadata.issuer, &issuer) => return Ok(metadata),
                Some(metadata) => other = Some(metadata.issuer),
                None => {}
            }
        }
        if let Some(other) = other {
            return Err(Error::invalid(format!(
                "the authorization server {issuer} calls itself '{other}'; Switchboard does not sign in where names differ"
            )));
        }
        Err(Error::invalid(
            "the server does not say how to sign in (no authorization server metadata)",
        ))
    }

    async fn register(
        &self,
        server: &Url,
        metadata: &ServerMetadata,
        redirect_uri: &str,
    ) -> Result<Registration> {
        let Some(url) = &metadata.registration_endpoint else {
            return Err(Error::invalid(
                "the server does not let clients register themselves; use a fixed token instead",
            ));
        };
        let methods = &metadata.token_endpoint_auth_methods_supported;
        let public = methods.is_empty() || methods.iter().any(|method| method == "none");
        let body = json!({
            "client_name": CLIENT_NAME,
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": if public { "none" } else { "client_secret_post" },
        });
        let response = self
            .http
            .post(endpoint(server, url)?)
            .json(&body)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|error| Error::invalid(describe(&error)))?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let ErrorAnswer {
                error,
                error_description,
            } = response.json().await.unwrap_or_default();
            return Err(Error::invalid(format!(
                "the server did not accept Switchboard as a client (status {status}: {error} {error_description}); \
                 it may have to allow the address {redirect_uri}"
            )));
        }
        response
            .json()
            .await
            .map_err(|_| Error::invalid("the server's answer to the registration is not readable"))
    }

    /// A JSON document, or nothing when there is none of this kind.
    async fn get_json<T: DeserializeOwned>(&self, url: Url) -> Result<Option<T>> {
        let response = self
            .http
            .get(url)
            .header(header::ACCEPT, "application/json")
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|error| Error::invalid(describe(&error)))?;
        if !response.status().is_success() {
            return Ok(None);
        }
        Ok(response.json().await.ok())
    }
}

/// For who comes too late, twice, or with a sign-in somebody else began.
pub fn unknown_sign_in() -> Error {
    Error::invalid("the sign-in is unknown or has expired; start it again")
}

/// The address a server names. It must be encrypted, unless the MCP server itself is not (development).
fn endpoint(server: &Url, address: &str) -> Result<Url> {
    let url = Url::parse(address).map_err(|_| {
        Error::invalid(format!("the server names '{address}', which is no address"))
    })?;
    if url.scheme() == "https" || (server.scheme() == "http" && url.scheme() == "http") {
        return Ok(url);
    }
    Err(Error::invalid(format!(
        "the server names '{address}', which is not encrypted"
    )))
}

/// Whether what a server says it protects includes the server: the same address, or one above it.
fn covers(resource: &str, server: &Url) -> bool {
    let Ok(resource) = Url::parse(resource) else {
        return false;
    };
    let above = resource.path().trim_end_matches('/');
    let rest = server.path().strip_prefix(above);
    resource.origin() == server.origin()
        && rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Whether the metadata is of the authorization server that was asked (RFC 8414, section 3.3): another one could collect
/// codes that are meant for it. A trailing slash makes no difference.
fn is_issuer(named: &str, asked: &Url) -> bool {
    Url::parse(named).is_ok_and(|named| {
        named.as_str().trim_end_matches('/') == asked.as_str().trim_end_matches('/')
    })
}

/// The places of a well-known document: with the URL's path behind it, then without.
fn well_known(url: &Url, document: &str) -> Vec<Url> {
    let path = url.path().trim_end_matches('/');
    let mut places = vec![format!("/.well-known/{document}{path}")];
    if !path.is_empty() {
        places.push(format!("/.well-known/{document}"));
    }
    places
        .iter()
        .filter_map(|place| url.join(place).ok())
        .collect()
}

/// `resource_metadata` of a `WWW-Authenticate` header.
fn metadata_hint(header: &str) -> Option<String> {
    let (_, rest) = header.split_once("resource_metadata=")?;
    let value = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => rest.split([',', ' ']).next()?,
    };
    Some(value.to_owned())
}

fn challenge(verifier: &str) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

fn expiry(expires_in: Option<i64>) -> Option<Timestamp> {
    expires_in.map(|seconds| (OffsetDateTime::now_utc() + time::Duration::seconds(seconds)).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn well_known_places() {
        let url = Url::parse("https://mcp.example.com/tools/mcp").expect("a URL");
        let places: Vec<String> = well_known(&url, "oauth-protected-resource")
            .into_iter()
            .map(String::from)
            .collect();
        assert_eq!(
            places,
            [
                "https://mcp.example.com/.well-known/oauth-protected-resource/tools/mcp",
                "https://mcp.example.com/.well-known/oauth-protected-resource",
            ]
        );
    }

    #[test]
    fn metadata_is_of_the_server_that_was_asked() {
        let url = |url: &str| Url::parse(url).expect("a URL");
        let server = url("https://mcp.example.com/tools/mcp");
        for own in [
            "https://mcp.example.com",
            "https://mcp.example.com/",
            "https://mcp.example.com/tools",
            "https://mcp.example.com/tools/mcp/",
        ] {
            assert!(covers(own, &server), "{own}");
        }
        for other in [
            "https://other.example.com/tools/mcp",
            "http://mcp.example.com/tools/mcp",
            "https://mcp.example.com/too",
            "https://mcp.example.com/tools/mcp/more",
            "mcp",
        ] {
            assert!(!covers(other, &server), "{other}");
        }
        let asked = url("https://login.example.com");
        assert!(is_issuer("https://login.example.com", &asked));
        assert!(is_issuer("https://login.example.com/", &asked));
        assert!(!is_issuer("https://login.example.com/other", &asked));
        assert!(!is_issuer("https://evil.example.com", &asked));
    }

    #[test]
    fn the_hint_is_read_with_and_without_quotes() {
        let quoted = r#"Bearer realm="x", resource_metadata="https://a.example.com/m", scope="s""#;
        assert_eq!(
            metadata_hint(quoted).as_deref(),
            Some("https://a.example.com/m")
        );
        let plain = "Bearer resource_metadata=https://a.example.com/m, scope=s";
        assert_eq!(
            metadata_hint(plain).as_deref(),
            Some("https://a.example.com/m")
        );
    }

    #[test]
    fn secrets_go_only_to_encrypted_addresses() {
        let server = Url::parse("https://mcp.example.com/mcp").expect("a URL");
        assert!(endpoint(&server, "http://login.example.com/token").is_err());
        assert!(endpoint(&server, "https://login.example.com/token").is_ok());
        let local = Url::parse("http://localhost:9000/mcp").expect("a URL");
        assert!(endpoint(&local, "http://localhost:9000/token").is_ok());
    }

    #[test]
    fn the_challenge_of_the_standard() {
        // RFC 7636, appendix B
        assert_eq!(
            challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }
}

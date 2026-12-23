//! Who sends a request: Microsoft Entra ID tokens and the two roles.

use std::{sync::Arc, time::Duration};

use axum::{
    extract::{FromRequestParts, MatchedPath, Request, State},
    http::{HeaderMap, Method, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use jsonwebtoken::{Algorithm, Validation, decode};
use serde::{Deserialize, Serialize};
use switchboard_openid::{KeyError, SigningKeys};
use url::Url;
use utoipa::ToSchema;

use crate::{
    AppState,
    config::SignIn,
    error::{ApiError, ApiResult, ErrorKind},
};

const AUTHORITY: &str = "https://login.microsoftonline.com";
const ADMIN_ROLE: &str = "Switchboard.Admin";
const USER_ROLE: &str = "Switchboard.User";
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Has the rights an admin gave them, workspace by workspace.
    User,
    /// Changes everything.
    Admin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Identity {
    /// The Entra object ID.
    pub id: String,
    pub name: String,
    pub role: Role,
}

/// What a token says about its person.
#[derive(Debug, Deserialize)]
struct Claims {
    oid: String,
    tid: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    roles: Vec<String>,
    /// Only in the ID token of a sign-in that asked for it.
    #[serde(default)]
    nonce: Option<String>,
}

/// The app registration people sign in to.
pub struct Entra {
    pub tenant_id: String,
    pub client_id: String,
    /// The address of Microsoft Entra ID.
    pub authority: String,
    pub http: reqwest::Client,
    keys: SigningKeys,
}

pub enum Authenticator {
    Entra(Box<Entra>),
    Open,
}

impl Authenticator {
    pub fn new(sign_in: &SignIn) -> reqwest::Result<Self> {
        Self::with_authority(sign_in, AUTHORITY)
    }

    /// Like `new`, with another address of Microsoft Entra ID (tests).
    pub fn with_authority(sign_in: &SignIn, authority: &str) -> reqwest::Result<Self> {
        match sign_in {
            SignIn::Open => Ok(Self::Open),
            SignIn::Entra {
                tenant_id,
                client_id,
            } => {
                let http = reqwest::Client::builder()
                    .timeout(TIMEOUT)
                    .redirect(reqwest::redirect::Policy::none())
                    .build()?;
                let metadata =
                    format!("{authority}/{tenant_id}/v2.0/.well-known/openid-configuration");
                let metadata = Url::parse(&metadata).expect("an address");
                Ok(Self::Entra(Box::new(Entra {
                    tenant_id: tenant_id.clone(),
                    client_id: client_id.clone(),
                    authority: authority.to_owned(),
                    keys: SigningKeys::new(metadata, http.clone()),
                    http,
                })))
            }
        }
    }

    pub async fn identify(&self, headers: &HeaderMap) -> ApiResult<Identity> {
        match self {
            Self::Entra(entra) => {
                let token = bearer(headers).ok_or_else(|| unauthenticated("Sign in first."))?;
                entra.person(token).await
            }
            Self::Open => Ok(Identity::developer()),
        }
    }
}

impl Entra {
    /// The person an access token of this app speaks for.
    async fn person(&self, token: &str) -> ApiResult<Identity> {
        self.verify(token).await?.into_identity()
    }

    /// The person of an ID token that answers the sign-in with this nonce; `None` for a renewed sign-in.
    pub async fn signed_in(&self, id_token: &str, nonce: Option<&str>) -> ApiResult<Identity> {
        let claims = self.verify(id_token).await?;
        if nonce.is_some() && claims.nonce.as_deref() != nonce {
            return Err(unauthenticated("The answer belongs to another sign-in."));
        }
        claims.into_identity()
    }

    async fn verify(&self, token: &str) -> ApiResult<Claims> {
        let key = self.keys.key_of(token).await.map_err(|error| match error {
            KeyError::Refused(why) => unauthenticated(why),
            KeyError::NoKeys => ApiError::new(
                ErrorKind::UnavailableError,
                "Microsoft Entra ID cannot be reached to check the sign-in.",
            ),
        })?;
        let mut validation = Validation::new(Algorithm::RS256);
        validation.validate_nbf = true;
        validation.set_audience(&[&self.client_id]);
        validation.set_issuer(&[format!("{AUTHORITY}/{}/v2.0", self.tenant_id)]);
        validation.set_required_spec_claims(&["exp", "aud", "iss"]);
        let claims = decode::<Claims>(token, &key.decoding, &validation)
            .map_err(|error| unauthenticated(error.to_string()))?
            .claims;
        if claims.tid != self.tenant_id {
            return Err(unauthenticated("The sign-in belongs to another tenant."));
        }
        Ok(claims)
    }
}

impl Claims {
    fn into_identity(self) -> ApiResult<Identity> {
        let role = role_of(&self.roles).ok_or_else(|| {
            ApiError::new(
                ErrorKind::PermissionError,
                "You have no role in Switchboard. Ask an administrator to assign one to you.",
            )
        })?;
        Ok(Identity {
            name: self.name.unwrap_or_else(|| self.oid.clone()),
            id: self.oid,
            role,
        })
    }
}

impl Identity {
    /// Who works with a server nobody signs in to.
    pub fn developer() -> Self {
        Self {
            id: "developer".to_owned(),
            name: "Developer".to_owned(),
            role: Role::Admin,
        }
    }
}

fn role_of(roles: &[String]) -> Option<Role> {
    roles
        .iter()
        .filter_map(|role| match role.as_str() {
            ADMIN_ROLE => Some(Role::Admin),
            USER_ROLE => Some(Role::User),
            _ => None,
        })
        .max()
}

fn unauthenticated(why: impl Into<String>) -> ApiError {
    ApiError::new(ErrorKind::AuthenticationError, why)
}

/// The token of an `Authorization: Bearer …` header.
pub fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| token.trim())
        .filter(|token| !token.is_empty())
}

/// Lets only signed-in people with any role pass.
pub async fn require_user(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let identity = state.authenticator.identify(request.headers()).await;
    pass(identity, Role::User, request, next).await
}

/// Lets only admins pass.
pub async fn require_admin(
    State(state): State<Arc<AppState>>,
    request: Request,
    next: Next,
) -> Response {
    let identity = state.authenticator.identify(request.headers()).await;
    pass(identity, Role::Admin, request, next).await
}

async fn pass(
    identity: ApiResult<Identity>,
    needed: Role,
    mut request: Request,
    next: Next,
) -> Response {
    let identity = match identity {
        Ok(identity) if identity.role >= needed => identity,
        Ok(_) => {
            return ApiError::new(
                ErrorKind::PermissionError,
                "Only administrators of Switchboard can do this.",
            )
            .into_response();
        }
        Err(error) => return error.into_response(),
    };
    let changes = request.method() != Method::GET;
    let trail = changes.then(|| {
        let route = request
            .extensions()
            .get::<MatchedPath>()
            .map(|path| path.as_str().to_owned())
            .unwrap_or_default();
        (request.method().clone(), route, identity.id.clone())
    });
    request.extensions_mut().insert(identity);
    let response = next.run(request).await;
    if let Some((method, route, person)) = trail {
        tracing::info!(%method, route, person, status = response.status().as_u16(), "changed");
    }
    response
}

/// The person behind the request. Only routes behind `require_user` or `require_admin` have one.
impl<S: Send + Sync> FromRequestParts<S> for Identity {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> ApiResult<Self> {
        parts
            .extensions
            .get::<Self>()
            .cloned()
            .ok_or_else(|| unauthenticated("Sign in first."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_highest_role_counts() {
        let roles = |names: &[&str]| {
            names
                .iter()
                .map(|&name| name.to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(role_of(&roles(&[USER_ROLE, ADMIN_ROLE])), Some(Role::Admin));
        assert_eq!(role_of(&roles(&[USER_ROLE])), Some(Role::User));
        assert_eq!(role_of(&roles(&["Reader"])), None);
    }

    #[test]
    fn only_bearer_tokens_are_read() {
        let read = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::AUTHORIZATION, value.parse().expect("a header"));
            bearer(&headers).map(str::to_owned)
        };
        assert_eq!(read("bearer abc"), Some("abc".to_owned()));
        assert_eq!(read("Basic abc"), None);
        assert_eq!(read("Bearer "), None);
    }
}

//! The HTTP side of Switchboard: the API, the web app, and the addresses other services call.
//!
//! Every handler of the API carries a `#[utoipa::path]` description and is registered through `utoipa_axum`, so a
//! route cannot exist without its entry in `spec/openapi.json`. Routes are registered either for users or for
//! admins, and the router checks that role. What a user may do depends on the workspace: every handler for users
//! asks `access::Access` before it reads or changes something.

use std::sync::Arc;

use axum::{
    Router,
    extract::{MatchedPath, Request},
    middleware::from_fn_with_state,
};
use switchboard_core::{
    model::Models,
    service::{ChannelService, Integration},
};
use switchboard_db::{Db, wake::Wake};
use switchboard_engine::Engine;
use tower_http::trace::{DefaultOnResponse, TraceLayer};
use tracing::Level;
use utoipa::{
    Modify, OpenApi,
    openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme},
};
use utoipa_axum::router::OpenApiRouter;

pub mod access;
pub mod config;
pub mod error;
pub mod identity;
mod mcp;
mod routes;
pub mod serve;
mod web;

use config::Config;
use identity::{Authenticator, require_admin, require_user};

/// What every handler can reach.
pub struct AppState {
    pub config: Config,
    pub db: Db,
    pub wake: Wake,
    pub engine: Engine,
    pub models: Arc<dyn Models>,
    pub authenticator: Authenticator,
    /// What adds tools and places to agents, such as Teams.
    pub integrations: Vec<Arc<dyn Integration>>,
    /// Assigns channels; absent without an integration that has some.
    pub channels: Option<Arc<dyn ChannelService>>,
}

type ApiRouter = OpenApiRouter<Arc<AppState>>;

#[derive(OpenApi)]
#[openapi(
    info(
        title = "Switchboard",
        description = "Agents and what they work with. Every answer that is not a success carries an `ErrorBody`.",
        version = "1"
    ),
    components(schemas(
        error::ErrorBody,
        error::ErrorDetail,
        error::ErrorKind,
        routes::stream::TextPreview
    )),
    security(("entra" = [])),
    modifiers(&BearerToken)
)]
struct ApiDoc;

struct BearerToken;

impl Modify for BearerToken {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        openapi.info.license = None;
        let components = openapi.components.get_or_insert_with(Default::default);
        let scheme = HttpBuilder::new()
            .scheme(HttpAuthScheme::Bearer)
            .bearer_format("JWT")
            .description(Some("An access token of Microsoft Entra ID for this app"))
            .build();
        components.add_security_scheme("entra", SecurityScheme::Http(scheme));
    }
}

fn describe(
    users: ApiRouter,
    admins: ApiRouter,
) -> (Router<Arc<AppState>>, utoipa::openapi::OpenApi) {
    OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(users)
        .merge(admins)
        .merge(routes::for_everyone())
        .split_for_parts()
}

/// The API's description as it is checked in: pretty-printed JSON with a final newline.
pub fn openapi_json() -> String {
    let (_, document) = describe(routes::for_users(), routes::for_admins());
    let mut json = document.to_pretty_json().expect("the description is JSON");
    json.push('\n');
    json
}

/// The whole application. `hooks` answers the addresses the services of integrations call.
pub fn app(state: Arc<AppState>, hooks: Router) -> Router {
    let users = routes::for_users().route_layer(from_fn_with_state(state.clone(), require_user));
    let admins = routes::for_admins().route_layer(from_fn_with_state(state.clone(), require_admin));
    let (api, _) = describe(users, admins);
    api.merge(routes::for_services())
        .merge(mcp::router(&state))
        .with_state(state.clone())
        .merge(hooks)
        .fallback_service(web::app(&state.config))
        .layer(
            TraceLayer::new_for_http()
                .make_span_with(request_span)
                .on_response(DefaultOnResponse::new().level(Level::DEBUG)),
        )
}

/// The method and the route as declared: an address as sent can carry codes and tokens.
fn request_span(request: &Request) -> tracing::Span {
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map_or("(web app)", MatchedPath::as_str);
    tracing::info_span!("request", method = %request.method(), route)
}

//! The built web app: its files, and its first page for every address it knows itself.

use axum::{
    Router,
    http::{HeaderValue, StatusCode, Uri, header},
    response::{IntoResponse, Response},
    routing::any,
};
use switchboard_core::Error;
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

use crate::{config::Config, error::ApiError};

/// Only this server's scripts run. Styles are written into the page by the component library; the sign-in library
/// talks to Microsoft and renews sign-ins in a hidden frame.
const CONTENT_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob:; font-src 'self' data:; connect-src 'self' https://login.microsoftonline.com; \
     frame-src https://login.microsoftonline.com; frame-ancestors 'self'; base-uri 'none'; form-action 'none'; \
     object-src 'none'";
/// The build puts a hash into the names of these files.
const HASHED: &str = "public, max-age=31536000, immutable";

pub fn app(config: &Config) -> Router {
    let Some(dir) = &config.web_dir else {
        return Router::new().fallback(not_found);
    };
    let assets = Router::new()
        .fallback_service(ServeDir::new(dir.join("assets")))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static(HASHED),
        ));
    let pages = ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html")));
    Router::new()
        .nest("/assets", assets)
        // programs that look for something here must not be answered with a page
        .route("/v1/{*path}", any(not_found))
        .route("/mcp", any(not_found))
        .route("/.well-known/{*path}", any(not_found))
        .fallback_service(pages)
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(CONTENT_POLICY),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
}

async fn not_found(uri: Uri) -> Response {
    if uri.path() == "/" {
        return (
            StatusCode::OK,
            "Switchboard runs; WEB_DIR names no web app.",
        )
            .into_response();
    }
    ApiError::from(Error::not_found("the address")).into_response()
}

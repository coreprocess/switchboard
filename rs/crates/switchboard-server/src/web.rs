//! The built web app: its files, and its first page for every address it knows itself.

use axum::{
    Router,
    extract::Request,
    http::{HeaderValue, StatusCode, Uri, header},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{any, get},
};
use percent_encoding::percent_decode_str;
use switchboard_core::Error;
use tower_http::{
    services::{ServeDir, ServeFile},
    set_header::SetResponseHeaderLayer,
};

use crate::{config::Config, error::ApiError};

/// Where the frame of an MCP server's configuration page begins (`spec/mcp-configuration.md`). The web app names
/// the same address.
const VIEW_LOADER: &str = "/mcp-view-loader.html";
/// The page of a server gets an origin of its own that has no name, runs its own scripts and styles, and loads and
/// reaches nothing. The policy stays with the document the loader turns into.
const VIEW_POLICY: &str = "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; \
     style-src 'unsafe-inline'; img-src data:; font-src data:";

/// Only this server's scripts run. Styles are written into the page by the component library; the sign-in library
/// talks to Microsoft with requests of its own and signs in in the whole window, never in a frame. So the only frame
/// is the loader of a configuration page, named by its full address: with `'self'`, or with any other host, a page in
/// that frame could send the frame there, and a browser no longer looks at the path once an address redirects. What
/// stays is the loader's own address, with any query the page adds: such a request reaches this server and nobody
/// else, and the web app closes a frame that comes back to the loader. A browser takes an encoded spelling of that
/// address for the same one; `only_the_loader_as_written` answers none of them, and a proxy in front that decodes
/// paths makes the loader of them, never the web app.
fn content_policy(config: &Config) -> HeaderValue {
    let policy = format!(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; \
         font-src 'self' data:; connect-src 'self' https://login.microsoftonline.com; \
         frame-src {}{VIEW_LOADER}; frame-ancestors 'self'; base-uri 'none'; \
         form-action 'none'; object-src 'none'",
        config.origin()
    );
    HeaderValue::from_str(&policy).expect("an origin is made of characters a header takes")
}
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
        .layer(middleware::from_fn(only_the_loader_as_written))
        .layer(SetResponseHeaderLayer::if_not_present(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::CONTENT_SECURITY_POLICY,
            content_policy(config),
        ))
        // after the policy of the app, which is not the loader's
        .route(VIEW_LOADER, get(view_loader))
        .layer(SetResponseHeaderLayer::overriding(
            header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            header::REFERRER_POLICY,
            HeaderValue::from_static("no-referrer"),
        ))
}

/// The document every frame of a configuration page starts with. It takes the page from the web app and writes it
/// into itself.
async fn view_loader() -> Response {
    let headers = [
        (header::CONTENT_SECURITY_POLICY, VIEW_POLICY),
        (header::CACHE_CONTROL, "no-cache"),
    ];
    (headers, Html(include_str!("view_loader.html"))).into_response()
}

/// Refuses every address that reads as the loader's once its `%` escapes are resolved, but is not written like it.
/// A browser compares an address with the one in `frame-src` after resolving them, so a page could send its frame
/// there, and the files of the web app would answer with the app's first page, as for every address they do not know.
async fn only_the_loader_as_written(request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let reads_as_loader = percent_decode_str(path).eq(VIEW_LOADER.bytes());
    if reads_as_loader && path != VIEW_LOADER {
        return ApiError::from(Error::not_found("the address")).into_response();
    }
    next.run(request).await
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

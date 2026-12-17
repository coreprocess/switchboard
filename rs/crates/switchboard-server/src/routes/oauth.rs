//! Where the browser comes back to after a sign-in to an MCP server.

use std::sync::Arc;

use axum::{Router, extract::State, response::Redirect, routing::get};
use switchboard_engine::mcp::oauth::SignInResult;

use crate::{
    AppState,
    error::{ApiError, Params},
};

pub const CALLBACK: &str = "/oauth/callback";

pub fn router() -> Router<Arc<AppState>> {
    Router::new().route(CALLBACK, get(callback))
}

/// The random `state` an admin's request created is what allows this call; it works once.
async fn callback(
    State(state): State<Arc<AppState>>,
    result: Result<Params<SignInResult>, ApiError>,
) -> Redirect {
    let finished = match result {
        Ok(Params(result)) => state
            .engine
            .mcp()
            .finish_sign_in(result)
            .await
            .map_err(ApiError::from),
        Err(error) => Err(error),
    };
    let mut page = state.config.address("/vaults");
    match finished {
        Ok(credential) => page.set_path(&format!("/vaults/{}", credential.vault_id)),
        Err(error) => {
            page.query_pairs_mut()
                .append_pair("sign_in_error", error.message());
        }
    }
    Redirect::to(page.as_str())
}

//! The endpoint the Bot Framework sends activities to.

use std::sync::Arc;

use axum::{
    Json, Router,
    body::{Body, to_bytes},
    extract::State,
    http::{HeaderMap, StatusCode, header::AUTHORIZATION},
    response::{IntoResponse, Response},
    routing::post,
};
use serde_json::json;
use tokio_util::task::TaskTracker;

use super::{
    activity::Activity,
    auth::{AuthError, Authenticator},
    bot::TeamsBot,
    platform::TeamsPlatform,
};

const MAX_BODY: usize = 1024 * 1024;

pub struct Messages {
    auth: Authenticator,
    pub(super) bot: Arc<TeamsBot>,
    platform: Arc<TeamsPlatform>,
    tasks: TaskTracker,
}

impl Messages {
    pub const fn new(
        auth: Authenticator,
        bot: Arc<TeamsBot>,
        platform: Arc<TeamsPlatform>,
        tasks: TaskTracker,
    ) -> Self {
        Self {
            auth,
            bot,
            platform,
            tasks,
        }
    }

    /// Whether the activity can be answered at all.
    fn is_complete(&self, activity: &Activity) -> bool {
        activity.kind.is_some()
            && activity.conversation.id.is_some()
            && activity
                .service_url
                .as_ref()
                .is_some_and(|url| self.platform.connector().allows(url))
    }
}

pub fn router(messages: Arc<Messages>) -> Router {
    Router::new()
        .route("/api/messages", post(receive))
        .with_state(messages)
}

async fn receive(
    State(messages): State<Arc<Messages>>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let Ok(body) = to_bytes(body, MAX_BODY).await else {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    let Ok(body) = String::from_utf8(body.into()) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let Ok(activity) = serde_json::from_str::<Activity>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let token = headers
        .get(AUTHORIZATION)
        .map(|value| value.to_str().unwrap_or_default());
    match messages.auth.verify(token, &activity).await {
        Ok(()) => {}
        Err(AuthError::NoKeys) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        Err(error) => {
            tracing::info!(%error, "activity refused");
            let body = Json(json!({ "jwt-auth-error": error.to_string() }));
            return (StatusCode::UNAUTHORIZED, body).into_response();
        }
    }
    if !messages.is_complete(&activity) {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let is_invoke = activity.is_invoke();
    // in a task of its own: Teams closing the connection must not stop it halfway
    let handling = {
        let messages = Arc::clone(&messages);
        async move { messages.bot.take(&activity, &body).await }
    };
    let handled = messages.tasks.spawn(handling).await;
    let answer = match handled {
        Ok(Ok(answer)) => answer,
        Ok(Err(error)) => {
            tracing::error!(%error, "activity not kept");
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
        // it is kept, so another attempt follows
        Err(error) => {
            tracing::error!(%error, "activity not handled");
            None
        }
    };
    match answer {
        Some(body) => Json(body).into_response(),
        None if is_invoke => StatusCode::NOT_IMPLEMENTED.into_response(),
        None => StatusCode::OK.into_response(),
    }
}

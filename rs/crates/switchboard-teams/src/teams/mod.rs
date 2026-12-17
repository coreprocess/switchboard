//! Microsoft Teams: the bot people talk to, and Teams as a chat platform.

pub(crate) mod activity;
mod admin;
pub(crate) mod auth;
mod bot;
mod connector;
mod graph;
mod graph_message;
pub(crate) mod hosts;
mod html;
pub(crate) mod http;
mod messages;
mod platform;
mod settings_card;
mod status;

use std::sync::Arc;

use axum::Router;
use sqlx::PgPool;
use switchboard_core::{azure::TokenSource, service::SessionService};
use url::Url;

use crate::{
    config::TeamsConfig,
    platform::ChannelPlatform,
    store::Store,
    switchboard::{Parts, Switchboard},
};
use auth::{Authenticator, OPENID_METADATA};
use bot::TeamsBot;
use connector::Connector;
use graph::{GRAPH_BASE, Graph};
use hosts::Hosts;
use http::Retries;
use messages::Messages;
use platform::TeamsPlatform;

/// Where Microsoft's services are; only tests have others.
#[derive(Debug, Clone)]
pub(crate) struct Endpoints {
    pub openid_metadata: Url,
    pub graph: Url,
    pub hosts: Hosts,
    pub retries: Retries,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            openid_metadata: Url::parse(OPENID_METADATA).expect("a valid address"),
            graph: Url::parse(GRAPH_BASE).expect("a valid address"),
            hosts: Hosts::default(),
            retries: Retries::default(),
        }
    }
}

/// Switchboard in Microsoft Teams, as one pod runs it. The tables of `db/migrations/0002_teams.sql` must exist.
pub struct Teams {
    switchboard: Arc<Switchboard>,
    messages: Arc<Messages>,
}

impl Teams {
    /// Fails only when the HTTP client cannot be set up.
    pub fn new(
        config: TeamsConfig,
        pool: PgPool,
        sessions: Arc<dyn SessionService>,
        tokens: Arc<dyn TokenSource>,
    ) -> reqwest::Result<Self> {
        Self::with(config, pool, sessions, tokens, Endpoints::default(), |_| {})
    }

    /// Like `new`, with other endpoints and changes to the pod's parts.
    pub(crate) fn with(
        config: TeamsConfig,
        pool: PgPool,
        sessions: Arc<dyn SessionService>,
        tokens: Arc<dyn TokenSource>,
        endpoints: Endpoints,
        change: impl FnOnce(&mut Parts),
    ) -> reqwest::Result<Self> {
        let http = http::client()?;
        let store = Store::new(pool);
        let connector = Connector::new(
            http.clone(),
            Arc::clone(&tokens),
            endpoints.hosts,
            endpoints.retries,
        );
        let graph = Graph::new(http.clone(), tokens, endpoints.graph, endpoints.retries);
        let platform = Arc::new(TeamsPlatform::new(store.clone(), connector, graph));
        let auth = Authenticator::new(config.app_id.clone(), endpoints.openid_metadata, http);
        let as_port: Arc<dyn ChannelPlatform> = Arc::clone(&platform) as _;
        let mut parts = Parts::new(Arc::new(config), store, sessions, as_port);
        change(&mut parts);
        let switchboard = Switchboard::new(parts);
        let bot = TeamsBot::new(Arc::clone(&switchboard), Arc::clone(&platform));
        let messages = Messages::new(auth, bot, platform, switchboard.tasks.clone());
        Ok(Self {
            switchboard,
            messages: Arc::new(messages),
        })
    }

    /// `POST /api/messages`, the address of the bot.
    pub fn router(&self) -> Router {
        messages::router(Arc::clone(&self.messages))
    }

    /// Starts the background work: following sessions, the scheduler of jobs, waits, the daily cleanup and the
    /// check of read access. Call it once, inside a Tokio runtime.
    pub fn start(&self) {
        self.switchboard.start();
    }

    /// Finishes what has begun (for at most some seconds) and hands this pod's sessions over to other pods. Stop
    /// taking requests first.
    pub async fn stop(&self) {
        self.switchboard.stop().await;
    }

    #[cfg(test)]
    pub(crate) fn switchboard(&self) -> &Arc<Switchboard> {
        &self.switchboard
    }
}

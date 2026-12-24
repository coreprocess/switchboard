//! Microsoft Teams: the bot people talk to, and Teams as a chat platform.

pub(crate) mod activity;
pub(crate) mod auth;
mod bot;
mod connector;
mod graph;
mod graph_message;
pub(crate) mod hosts;
mod html;
pub(crate) mod http;
mod incoming;
pub(crate) mod limits;
mod messages;
mod platform;
mod status;

use std::sync::Arc;

use axum::Router;
use switchboard_core::{artifact::Artifacts, azure::TokenSource, service::AgentService};
use switchboard_db::Db;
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

/// Switchboard in Microsoft Teams, as one pod runs it: an `Integration` for the engine, the `ChannelService` for the
/// API, and the bot's endpoint. The tables of `db/migrations/0002_teams.sql` must exist.
pub struct Teams {
    db: Db,
    switchboard: Arc<Switchboard>,
    messages: Arc<Messages>,
}

impl Teams {
    /// Fails only when the HTTP client cannot be set up.
    pub fn new(
        config: TeamsConfig,
        db: Db,
        agents: Arc<dyn AgentService>,
        tokens: Arc<dyn TokenSource>,
        artifacts: Option<Arc<dyn Artifacts>>,
    ) -> reqwest::Result<Self> {
        let endpoints = Endpoints::default();
        Self::with(config, db, agents, tokens, endpoints, |parts| {
            parts.artifacts = artifacts;
        })
    }

    /// Like `new`, with other endpoints and changes to the pod's parts.
    pub(crate) fn with(
        config: TeamsConfig,
        db: Db,
        agents: Arc<dyn AgentService>,
        tokens: Arc<dyn TokenSource>,
        endpoints: Endpoints,
        change: impl FnOnce(&mut Parts),
    ) -> reqwest::Result<Self> {
        let http = http::client()?;
        let store = Store::new(db.pool().clone());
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
        let mut parts = Parts::new(Arc::new(config), store, agents, as_port);
        change(&mut parts);
        let switchboard = Switchboard::new(parts);
        let bot = TeamsBot::new(Arc::clone(&switchboard), Arc::clone(&platform));
        let bot = Arc::new(bot);
        let messages = Messages::new(auth, bot, platform, switchboard.tasks.clone());
        Ok(Self {
            db,
            switchboard,
            messages: Arc::new(messages),
        })
    }

    /// `POST /api/messages`, the address of the bot. It needs no sign-in: Microsoft's token stands for it.
    pub fn router(&self) -> Router {
        messages::router(Arc::clone(&self.messages))
    }

    /// Starts the background work: activities that were left behind, signs of work, the regular look at teams and
    /// channels, and the cleanup. Call it once, inside a Tokio runtime.
    pub fn start(&self) {
        self.switchboard.start();
        let bot = Arc::clone(&self.messages.bot);
        self.switchboard.tasks.spawn(bot.handle_left_regularly());
    }

    /// One look at the activities other pods left behind.
    #[cfg(test)]
    pub(crate) async fn handle_left(&self) -> crate::error::Result<()> {
        self.messages.bot.handle_left().await
    }

    /// Finishes what has begun, for at most some seconds. Stop taking requests first.
    pub async fn stop(&self) {
        self.switchboard.stop().await;
    }

    pub(crate) const fn switchboard(&self) -> &Arc<Switchboard> {
        &self.switchboard
    }

    pub(crate) const fn db(&self) -> &Db {
        &self.db
    }
}

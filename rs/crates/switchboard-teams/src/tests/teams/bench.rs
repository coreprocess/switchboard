//! A pod behind its endpoint, with the local server as Teams and activities as Teams sends them.

use std::{sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header::AUTHORIZATION},
};
use serde_json::{Map, Value, json};
use switchboard_core::azure::{TokenError, TokenSource};
use tower::ServiceExt;

use super::{
    server::{GROUP, TeamsServer},
    signer::{KEY_ID, MICROSOFT, claims},
};
use crate::{
    moment::{iso, parse_iso},
    platform::ChannelPlatform,
    store::bindings::Binding,
    switchboard::Switchboard,
    teams::{Endpoints, Teams, hosts::Hosts, http::Retries},
    tests::support::{
        ADMIN, CHANNEL, CONVERSATION_DEPLOYMENT, FAST, MovedClock, TEAM, TENANT, USER,
        bench::add_deployments,
        config,
        database::TestDatabase,
        eventually, init_log,
        sessions::FakeSessions,
        world::{Post, World},
    },
};

pub const BOT: &str = "28:switchboard-bot";
pub const RETRIES: Retries = Retries {
    count: 3,
    delay: Duration::from_millis(5),
};

/// Tokens that name their scope.
pub struct ScopeTokens;

#[async_trait::async_trait]
impl TokenSource for ScopeTokens {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        Ok(format!("token for {scope}"))
    }
}

pub struct TeamsBench {
    pub server: Arc<TeamsServer>,
    pub world: Arc<World>,
    pub sessions: Arc<FakeSessions>,
    pub clock: MovedClock,
    pub teams: Teams,
    _database: TestDatabase,
}

#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    /// `null` when there is none.
    pub body: Value,
}

impl Reply {
    /// What the answer to a card click shows.
    pub fn shown(&self) -> String {
        match &self.body["value"] {
            Value::String(text) => text.clone(),
            card => card.to_string(),
        }
    }
}

/// Not bound yet; without background work unless `running`.
pub async fn teams_bench(running: bool) -> TeamsBench {
    init_log();
    let database = TestDatabase::new().await;
    let clock = MovedClock::default();
    let world_clock = clock.clone();
    let world = Arc::new(World::new(move || world_clock.now()));
    let server = TeamsServer::start(Arc::clone(&world)).await;
    server.publish(vec![MICROSOFT.published(KEY_ID, &["msteams"])]);
    let sessions = FakeSessions::new();
    add_deployments(&sessions);
    let endpoints = Endpoints {
        openid_metadata: server.at("openid"),
        graph: server.at("graph"),
        hosts: Hosts::with_test_host("127.0.0.1"),
        retries: RETRIES,
    };
    let teams = Teams::with(
        config(&[]),
        database.pool.clone(),
        Arc::clone(&sessions) as _,
        Arc::new(ScopeTokens),
        endpoints,
        |parts| {
            parts.clock = clock.as_clock();
            parts.timing = FAST;
        },
    )
    .expect("a client");
    if running {
        teams.start();
    }
    TeamsBench {
        server,
        world,
        sessions,
        clock,
        teams,
        _database: database,
    }
}

pub fn jane() -> Value {
    json!({ "id": "29:user", "name": "Jane Doe", "aadObjectId": USER })
}

pub fn ada() -> Value {
    json!({ "id": "29:admin", "name": "Ada Admin", "aadObjectId": ADMIN })
}

/// The JSON object with the other's members added or replaced.
pub fn with(mut value: Value, changes: Value) -> Value {
    let (Value::Object(members), Value::Object(changes)) = (&mut value, changes) else {
        panic!("objects");
    };
    members.extend(changes);
    value
}

impl TeamsBench {
    pub fn sb(&self) -> &Arc<Switchboard> {
        self.teams.switchboard()
    }

    pub fn platform(&self) -> &Arc<dyn ChannelPlatform> {
        &self.sb().platform
    }

    /// What activities from this thread have in common.
    fn activity(&self, channel_id: &str, root_id: Option<&str>) -> Value {
        let id = self.world.new_id();
        let root_id = root_id.unwrap_or(&id);
        json!({
            "type": "message",
            "id": id,
            "timestamp": iso(self.clock.now()),
            "channelId": "msteams",
            "serviceUrl": self.server.url,
            "from": jane(),
            "recipient": { "id": BOT, "name": "Switchboard" },
            "conversation": {
                "id": format!("{channel_id};messageid={root_id}"),
                "conversationType": "channel",
                "tenantId": TENANT,
                "isGroup": true,
            },
            "channelData": {
                "tenant": { "id": TENANT },
                "team": { "id": TEAM, "aadGroupId": GROUP, "name": "Dev Agents" },
                "channel": { "id": channel_id },
            },
        })
    }

    /// A post in the ops channel, or a reply in one of its threads.
    pub fn message(&self, root_id: Option<&str>, text: &str) -> Value {
        with(self.activity(CHANNEL, root_id), json!({ "text": text }))
    }

    /// A post that mentions Switchboard.
    pub fn mention(&self, channel_id: &str, text: &str) -> Value {
        let mention = json!({
            "type": "mention",
            "mentioned": { "id": BOT, "name": "Switchboard" },
            "text": "<at>Switchboard</at>",
        });
        let text = format!("<at>Switchboard</at> {text}");
        with(
            self.activity(channel_id, None),
            json!({ "text": text, "entities": [mention] }),
        )
    }

    /// A card click as Teams sends it: with the team's thread ID, but no group ID.
    pub fn click(&self, root_id: &str, verb: &str, data: Value) -> Value {
        let mut click = with(
            self.activity(CHANNEL, Some(root_id)),
            json!({
                "type": "invoke",
                "name": "adaptiveCard/action",
                "value": { "action": { "type": "Action.Execute", "verb": verb, "data": data } },
            }),
        );
        click["channelData"]["team"] = json!({ "id": TEAM });
        click
    }

    /// Sends a request as it is.
    pub async fn request(&self, authorization: Option<&str>, body: impl Into<Body>) -> Reply {
        let mut request = Request::post("/api/messages").header("content-type", "application/json");
        if let Some(value) = authorization {
            request = request.header(AUTHORIZATION, value);
        }
        let request = request.body(body.into()).expect("a request");
        let response = self.teams.router().oneshot(request).await;
        let response = response.expect("answered");
        let status = response.status();
        let body = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("read");
        Reply {
            status,
            body: serde_json::from_slice(&body).unwrap_or_default(),
        }
    }

    /// Delivers an activity with Microsoft's token. A message in a channel shows in Teams before the bot hears of
    /// it.
    pub async fn deliver(&self, activity: &Value) -> Reply {
        self.show(activity);
        let token = MICROSOFT.bearer(KEY_ID, &claims(self.server.url.as_str()));
        self.request(Some(&token), activity.to_string()).await
    }

    /// Puts a person's message into the channel without telling the bot.
    pub fn show(&self, activity: &Value) {
        let text = |pointer: &str| {
            let value = activity.pointer(pointer).and_then(Value::as_str);
            value.unwrap_or_default().to_owned()
        };
        let conversation = text("/conversation/id");
        let Some((channel_id, root_id)) = conversation.split_once(";messageid=") else {
            return;
        };
        if text("/type") != "message" {
            return;
        }
        self.world.person_posted(Post {
            channel_id: channel_id.to_owned(),
            root_id: root_id.to_owned(),
            id: text("/id"),
            person: Some((text("/from/name"), text("/from/aadObjectId"))),
            subject: None,
            text: text("/text"),
            mentions: Vec::new(),
            card: None,
            images: Vec::new(),
            at: parse_iso(&text("/timestamp")).expect("a time"),
            deleted: false,
        });
    }

    /// A command in the ops channel; returns what Switchboard answered in its thread.
    pub async fn command(&self, from: Value, word: &str) -> String {
        let command = with(self.mention(CHANNEL, word), json!({ "from": from }));
        let reply = self.deliver(&command).await;
        assert_eq!(reply.status, StatusCode::OK);
        let root_id = command["id"].as_str().expect("an ID");
        self.world.shown(root_id).pop().unwrap_or_default()
    }

    /// Save on the settings card, by the admin.
    pub async fn save(&self, inputs: Value) -> Reply {
        let data = json!({
            "switchboard_settings": CHANNEL,
            "conversation_deployment": CONVERSATION_DEPLOYMENT,
            "job_deployment": "",
            "job_enabled": "true",
            "job_cron": "",
            "job_timezone": "Europe/Berlin",
        });
        let click = self.click("1", "switchboard.settings.save", with(data, inputs));
        self.deliver(&with(click, json!({ "from": ada() }))).await
    }

    pub async fn bind(&self) {
        let reply = self.save(json!({})).await;
        assert!(reply.shown().contains("Saved by Ada Admin"), "{reply:?}");
    }

    pub async fn binding(&self) -> Option<Binding> {
        let bindings = self.sb().store.bindings().await.expect("read");
        bindings.into_iter().next()
    }

    pub async fn shows(&self, root_id: &str, text: &str) {
        eventually(&format!("\"{text}\" in the thread"), async || {
            self.world
                .shown(root_id)
                .iter()
                .any(|shown| shown.contains(text))
        })
        .await;
    }
}

/// The data of a card's first action.
pub fn first_action_data(post: &Post) -> Value {
    let card: &Map<String, Value> = post.card.as_ref().expect("a card");
    card["actions"][0]["data"].clone()
}

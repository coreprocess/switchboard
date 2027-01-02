//! A pod behind its endpoint, with the local server as Teams and activities as Teams sends them.

use std::{sync::Arc, time::Duration};

use axum::{
    body::{Body, to_bytes},
    http::{HeaderMap, Request, StatusCode, header::AUTHORIZATION},
};
use serde_json::{Value, json};
use switchboard_core::{
    agent::Agent,
    azure::{TokenError, TokenSource},
    channel::Channel,
    service::ChannelService,
};
use switchboard_db::testing::TestDb;
use tower::ServiceExt;

use super::{
    server::{GROUP, TeamsServer},
    signer::{KEY_ID, MICROSOFT, claims},
};
use crate::{
    moment::{iso, parse_iso},
    platform::ChannelPlatform,
    switchboard::Switchboard,
    teams::{Endpoints, Teams, hosts::Hosts, http::Retries},
    tests::support::{
        ADMIN, CHANNEL, FAST, MovedClock, TEAM, TENANT, USER,
        agents::Agents,
        bench::{Received, lead, profession, received},
        config, eventually, init_log, jane as jane_as_person,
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
    pub agents: Arc<Agents>,
    pub clock: MovedClock,
    pub teams: Teams,
    pub test: TestDb,
    space_id: String,
    profession_id: String,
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

fn pod(server: &TeamsServer, test: &TestDb, agents: &Arc<Agents>, clock: &MovedClock) -> Teams {
    let endpoints = Endpoints {
        openid_metadata: server.at("openid"),
        graph: server.at("graph"),
        hosts: Hosts::with_test_host("127.0.0.1"),
        retries: RETRIES,
    };
    let teams = Teams::with(
        config(&[]),
        test.db.clone(),
        Arc::clone(agents) as _,
        Arc::new(ScopeTokens),
        endpoints,
        |parts| {
            parts.clock = clock.as_clock();
            parts.timing = FAST;
        },
    );
    teams.expect("a client")
}

/// Knows no team yet; without background work.
pub async fn teams_bench() -> TeamsBench {
    init_log();
    let test = TestDb::new().await;
    let clock = MovedClock::default();
    let world_clock = clock.clone();
    let world = Arc::new(World::new(move || world_clock.now()));
    let server = TeamsServer::start(Arc::clone(&world)).await;
    server.publish(vec![MICROSOFT.published(KEY_ID, &["msteams"])]);
    let agents = Arc::new(Agents::new(test.db.clone()));
    let teams = pod(&server, &test, &agents, &clock);
    let space_id = test.space().await;
    TeamsBench {
        server,
        world,
        agents,
        clock,
        teams,
        profession_id: profession(&test.db, &space_id).await,
        space_id,
        test,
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

pub fn id(activity: &Value) -> &str {
    activity["id"].as_str().expect("an ID")
}

impl TeamsBench {
    pub fn sb(&self) -> &Arc<Switchboard> {
        self.teams.switchboard()
    }

    /// Another pod over the same database, whose agents can always be reached.
    pub fn other_pod(&self) -> Teams {
        let agents = Arc::new(Agents::new(self.test.db.clone()));
        pod(&self.server, &self.test, &agents, &self.clock)
    }

    pub fn platform(&self) -> &Arc<dyn ChannelPlatform> {
        &self.sb().platform
    }

    /// The team's news when the app was added to it.
    pub async fn installed(&self) {
        let news = with(
            self.activity(CHANNEL, None),
            json!({ "type": "installationUpdate", "action": "add" }),
        );
        assert_eq!(self.deliver(&news).await.status, StatusCode::OK);
    }

    pub async fn channels(&self) -> Vec<Channel> {
        self.test.db.channels().await.expect("read")
    }

    pub async fn channel(&self, name: &str) -> Channel {
        let mut channels = self.channels().await.into_iter();
        channels
            .find(|channel| channel.name == name)
            .expect("a channel")
    }

    /// A lead that has the ops channel, and has been told so.
    pub async fn assigned(&self) -> Agent {
        self.installed().await;
        let otto = lead(&self.test.db, &self.space_id, &self.profession_id, "Otto").await;
        let ops = self.channel("ops").await;
        let assigned = self
            .teams
            .assign(&ops.id, Some(&otto.id), &jane_as_person())
            .await;
        assigned.expect("assigned");
        self.told(&otto, 1).await;
        otto
    }

    pub async fn received(&self, agent: &Agent) -> Vec<Received> {
        received(&self.test.db, &agent.id).await
    }

    /// Waits until the agent has got so many messages from Teams.
    pub async fn told(&self, agent: &Agent, count: usize) -> Received {
        eventually(&format!("{count} messages"), async || {
            self.received(agent).await.len() >= count
        })
        .await;
        self.received(agent).await.swap_remove(count - 1)
    }

    /// What activities from this thread have in common.
    pub fn activity(&self, channel_id: &str, root_id: Option<&str>) -> Value {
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

    /// News of the team, as `conversationUpdate` brings them.
    pub fn news(&self, event: &str, channel: Value) -> Value {
        let mut news = with(
            self.activity(TEAM, None),
            json!({ "type": "conversationUpdate" }),
        );
        news["channelData"]["eventType"] = event.into();
        news["channelData"]["channel"] = channel;
        news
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

    /// Sends a request to the bot's address as it is.
    pub async fn request(&self, authorization: Option<&str>, body: impl Into<Body>) -> Reply {
        let mut request = Request::post("/api/messages").header("content-type", "application/json");
        if let Some(value) = authorization {
            request = request.header(AUTHORIZATION, value);
        }
        let request = request.body(body.into()).expect("a request");
        let (status, _, body) = self.answered(request).await;
        Reply {
            status,
            body: serde_json::from_slice(&body).unwrap_or_default(),
        }
    }

    pub async fn answered(&self, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let response = self.teams.router().oneshot(request).await;
        let (parts, body) = response.expect("answered").into_parts();
        let body = to_bytes(body, usize::MAX).await.expect("read");
        (parts.status, parts.headers, body.to_vec())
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
            pictures: Vec::new(),
            images: Vec::new(),
            files: Vec::new(),
            at: parse_iso(&text("/timestamp")).expect("a time"),
            deleted: false,
        });
    }

    /// A mention with this text in the ops channel; returns what Switchboard answered in its thread.
    pub async fn asked(&self, text: &str) -> String {
        let mention = self.mention(CHANNEL, text);
        assert_eq!(self.deliver(&mention).await.status, StatusCode::OK);
        self.world.shown(id(&mention)).join("\n")
    }
}

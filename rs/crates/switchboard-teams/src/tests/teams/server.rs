//! The world behind the HTTP services of Teams: the Bot Framework connector, Microsoft Graph, and the signing keys.

use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex, MutexGuard},
};

use axum::{
    Json, Router,
    extract::{Path, Query, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde_json::{Value, json};
use url::Url;

use crate::{
    moment::iso,
    platform::{Fetched, Mention, Outbound, Picture},
    teams::activity::split_conversation_id,
    tests::support::{
        TEAM,
        world::{Post, Reading, World},
    },
};

pub const GROUP: &str = "00000000-0000-0000-0000-00000000000a";
const CARD: &str = "application/vnd.microsoft.card.adaptive";

/// A request to one of the services.
#[derive(Debug, Clone)]
pub struct Call {
    pub method: String,
    /// With its query.
    pub path: String,
    pub authorization: Option<String>,
}

/// What a service answers instead of doing anything.
#[derive(Debug, Clone)]
pub struct Planned {
    pub status: StatusCode,
    pub retry_after: Option<&'static str>,
    pub body: Value,
}

impl Planned {
    pub fn status(status: u16) -> Self {
        Self {
            status: StatusCode::from_u16(status).expect("a status"),
            retry_after: None,
            body: json!({}),
        }
    }
}

pub struct TeamsServer {
    pub world: Arc<World>,
    /// Ends with a slash, like the service URLs of Teams.
    pub url: Url,
    calls: Mutex<Vec<Call>>,
    planned: Mutex<VecDeque<Planned>>,
    created: Mutex<Vec<Value>>,
    keys: Mutex<Vec<Value>>,
    /// Served at `/attachments/{id}`.
    pub attachments: Mutex<HashMap<String, Fetched>>,
}

type Server = State<Arc<TeamsServer>>;

fn locked<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().expect("no poison")
}

impl TeamsServer {
    pub async fn start(world: Arc<World>) -> Arc<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a free port");
        let address = listener.local_addr().expect("an address");
        let server = Arc::new(Self {
            world,
            url: Url::parse(&format!("http://{address}/")).expect("a URL"),
            calls: Mutex::default(),
            planned: Mutex::default(),
            created: Mutex::default(),
            keys: Mutex::default(),
            attachments: Mutex::default(),
        });
        let routes = routes(Arc::clone(&server));
        tokio::spawn(async move { axum::serve(listener, routes).await });
        server
    }

    pub fn at(&self, path: &str) -> Url {
        self.url.join(path).expect("a path")
    }

    /// The signing keys Microsoft publishes; none means the service is down.
    pub fn publish(&self, keys: Vec<Value>) {
        *locked(&self.keys) = keys;
    }

    /// The next calls to the connector or Graph are answered like this.
    pub fn plan(&self, answers: impl IntoIterator<Item = Planned>) {
        locked(&self.planned).extend(answers);
    }

    pub fn calls(&self, wanted: impl Fn(&Call) -> bool) -> Vec<Call> {
        let calls = locked(&self.calls);
        calls.iter().filter(|call| wanted(call)).cloned().collect()
    }

    /// Requests that started threads.
    pub fn created(&self) -> Vec<Value> {
        locked(&self.created).clone()
    }
}

fn routes(server: Arc<TeamsServer>) -> Router {
    let services = Router::new()
        .route("/v3/teams/{team}", get(team))
        .route("/v3/teams/{team}/conversations", get(channels))
        .route("/v3/conversations", post(create))
        .route("/v3/conversations/{conversation}/activities", post(send))
        .route(
            "/v3/conversations/{conversation}/activities/{id}",
            put(update).post(answer),
        )
        .route(
            "/v3/conversations/{conversation}/activities/{id}/reactions/{reaction}",
            put(react).delete(unreact),
        )
        .route("/attachments/{id}", get(attachment))
        .route(
            "/graph/teams/{group}/channels/{channel}/messages",
            get(threads),
        )
        .route(
            "/graph/teams/{group}/channels/{channel}/messages/{root}",
            get(thread),
        )
        .route(
            "/graph/teams/{group}/channels/{channel}/messages/{root}/replies",
            get(replies),
        )
        .route(
            "/graph/teams/{group}/channels/{channel}/messages/{root}/replies/{id}",
            get(reply),
        )
        .route(
            "/graph/teams/{group}/channels/{channel}/messages/{root}/hostedContents/{id}/$value",
            get(hosted),
        )
        .layer(middleware::from_fn_with_state(Arc::clone(&server), noted));
    Router::new()
        .route("/openid", get(metadata))
        .route("/keys", get(keys))
        .merge(services)
        .with_state(server)
}

/// Notes the call, and gives the planned answer if there is one.
async fn noted(State(server): Server, request: Request, next: Next) -> Response {
    let authorization = request.headers().get(header::AUTHORIZATION);
    locked(&server.calls).push(Call {
        method: request.method().to_string(),
        path: request.uri().to_string(),
        authorization: authorization
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned),
    });
    let planned = locked(&server.planned).pop_front();
    if let Some(planned) = planned {
        let mut response = (planned.status, Json(planned.body)).into_response();
        if let Some(seconds) = planned.retry_after {
            let value = header::HeaderValue::from_static(seconds);
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        return response;
    }
    if request.uri().path().starts_with("/graph/") {
        match server.world.read() {
            Reading::Works => {}
            Reading::Denied => return StatusCode::FORBIDDEN.into_response(),
            Reading::Down => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        }
    }
    next.run(request).await
}

async fn metadata(State(server): Server) -> Json<Value> {
    Json(json!({ "jwks_uri": server.at("keys") }))
}

async fn keys(State(server): Server) -> Response {
    let keys = locked(&server.keys).clone();
    if keys.is_empty() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    Json(json!({ "keys": keys })).into_response()
}

async fn team(Path(team): Path<String>) -> Response {
    if team != TEAM {
        return StatusCode::NOT_FOUND.into_response();
    }
    Json(json!({ "id": TEAM, "name": "Dev Agents", "aadGroupId": GROUP })).into_response()
}

async fn channels(State(server): Server) -> Json<Value> {
    let listed = locked(&server.world.listed);
    let channels: Vec<Value> = listed
        .iter()
        .map(|channel| {
            // the General channel has no name there
            let name = (channel.channel_id != TEAM).then_some(&channel.name);
            json!({ "id": channel.channel_id, "name": name })
        })
        .collect();
    Json(json!({ "conversations": channels }))
}

fn picture(attachment: &Value) -> Picture {
    let url = attachment["contentUrl"].as_str().expect("an address");
    let data = url.strip_prefix("data:image/png;base64,");
    Picture {
        name: attachment["name"].as_str().expect("a name").to_owned(),
        media_type: "image/png",
        data: BASE64_STANDARD
            .decode(data.expect("a PNG"))
            .expect("Base64"),
    }
}

fn mention(entity: &Value) -> Mention {
    let text = |pointer: &str| entity.pointer(pointer).and_then(Value::as_str);
    Mention {
        id: text("/mentioned/id").expect("an ID").to_owned(),
        name: text("/mentioned/name").expect("a name").to_owned(),
    }
}

fn content(activity: &Value) -> Outbound {
    if let Some(card) = activity.pointer("/attachments/0/content") {
        return Outbound::Card(card.as_object().expect("a card").clone());
    }
    let list = |name: &str| activity[name].as_array().cloned().unwrap_or_default();
    Outbound::Text {
        text: activity["text"].as_str().unwrap_or_default().to_owned(),
        mentions: list("entities").iter().map(mention).collect(),
        pictures: list("attachments").iter().map(picture).collect(),
    }
}

async fn create(State(server): Server, Json(body): Json<Value>) -> Json<Value> {
    locked(&server.created).push(body.clone());
    let channel = body
        .pointer("/channelData/channel/id")
        .and_then(Value::as_str);
    let channel = channel.expect("a channel");
    let post = server
        .world
        .posted(channel, None, &content(&body["activity"]));
    Json(json!({ "id": format!("{channel};messageid={}", post.id), "activityId": post.id }))
}

fn post_into(server: &TeamsServer, conversation: &str, activity: &Value) -> Json<Value> {
    let (channel, root) = conversation
        .split_once(";messageid=")
        .unwrap_or((conversation, "none"));
    let post = server.world.posted(channel, Some(root), &content(activity));
    Json(json!({ "id": post.id }))
}

async fn send(
    State(server): Server,
    Path(conversation): Path<String>,
    Json(activity): Json<Value>,
) -> Json<Value> {
    post_into(&server, &conversation, &activity)
}

async fn answer(
    State(server): Server,
    Path((conversation, _)): Path<(String, String)>,
    Json(activity): Json<Value>,
) -> Json<Value> {
    post_into(&server, &conversation, &activity)
}

fn gone() -> Response {
    let error =
        json!({ "code": "ActivityDeletedInConversation", "message": "Message has been deleted." });
    (StatusCode::FORBIDDEN, Json(json!({ "error": error }))).into_response()
}

async fn update(
    State(server): Server,
    Path((_, id)): Path<(String, String)>,
    Json(activity): Json<Value>,
) -> Response {
    if !server.world.changed(&id, &content(&activity)) {
        return gone();
    }
    Json(json!({ "id": id })).into_response()
}

fn reacted(server: &TeamsServer, path: &(String, String, String), remove: bool) -> Response {
    let (conversation, id, reaction) = path;
    let root_id = split_conversation_id(conversation).1.expect("a thread");
    if !server.world.react(root_id, id, reaction, remove) {
        return StatusCode::NOT_FOUND.into_response();
    }
    StatusCode::OK.into_response()
}

async fn react(
    State(server): Server,
    Path(path): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    if !headers.contains_key(header::CONTENT_LENGTH) {
        return StatusCode::LENGTH_REQUIRED.into_response();
    }
    reacted(&server, &path, false)
}

async fn unreact(State(server): Server, Path(path): Path<(String, String, String)>) -> Response {
    reacted(&server, &path, true)
}

fn file(fetched: Option<Fetched>) -> Response {
    let Some(fetched) = fetched else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let kind = fetched.media_type.unwrap_or_default();
    ([(header::CONTENT_TYPE, kind)], fetched.data).into_response()
}

async fn attachment(State(server): Server, Path(id): Path<String>) -> Response {
    file(locked(&server.attachments).get(&id).cloned())
}

fn graph_message(post: &Post) -> Value {
    let from = match &post.person {
        Some((name, id)) => json!({ "user": { "id": id, "displayName": name } }),
        None => json!({ "user": null, "application": { "displayName": "Switchboard" } }),
    };
    let body = match post.person {
        Some(_) => json!({ "contentType": "html", "content": post.text }),
        None => json!({ "contentType": "text", "content": post.text }),
    };
    let cards = post.card.iter().map(|card| {
        let card = serde_json::to_string(card).expect("JSON");
        json!({ "contentType": CARD, "content": card })
    });
    let files = post.files.iter().map(|name| {
        let address = format!("https://example.sharepoint.com/sites/ops/{name}");
        json!({ "contentType": "reference", "contentUrl": address, "name": name })
    });
    let attachments: Vec<Value> = cards.chain(files).collect();
    json!({
        "id": post.id,
        "messageType": "message",
        "createdDateTime": iso(post.at),
        "deletedDateTime": post.deleted.then(|| iso(post.at)),
        "subject": post.subject,
        "from": from,
        "body": body,
        "attachments": attachments,
    })
}

/// One page of a list, with a link to the next one.
fn page(
    server: &TeamsServer,
    path: &str,
    query: &HashMap<String, String>,
    items: &[Value],
) -> Response {
    let number = |name: &str| {
        query
            .get(name)
            .and_then(|value| value.parse::<usize>().ok())
    };
    let (size, skip) = (
        number("$top").unwrap_or(20),
        number("$skiptoken").unwrap_or(0),
    );
    let end = skip + size;
    let shown: Vec<&Value> = items.iter().skip(skip).take(size).collect();
    let mut body = json!({ "value": shown });
    if end < items.len() {
        let next = format!("{}graph/{path}?$top={size}&$skiptoken={end}", server.url);
        body["@odata.nextLink"] = next.into();
    }
    Json(body).into_response()
}

async fn threads(
    State(server): Server,
    Path((group, channel)): Path<(String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let roots: Vec<Value> = server
        .world
        .threads(&channel)
        .iter()
        .filter_map(|thread| {
            let (root, replies): (Vec<&Post>, Vec<&Post>) =
                thread.iter().partition(|post| post.is_root());
            let mut root = graph_message(root.first()?);
            root["replies"] = replies.into_iter().map(graph_message).collect();
            Some(root)
        })
        .collect();
    let path = format!("teams/{group}/channels/{channel}/messages");
    page(&server, &path, &query, &roots)
}

async fn thread(
    State(server): Server,
    Path((_, channel, root)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    // like Graph: replies are expanded only when listing threads
    if query.contains_key("$expand") {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let posts = server.world.thread(&channel, &root);
    let Some(root) = posts.iter().find(|post| post.is_root()) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Json(graph_message(root)).into_response()
}

async fn replies(
    State(server): Server,
    Path((group, channel, root)): Path<(String, String, String)>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let posts = server.world.thread(&channel, &root);
    // like Graph: newest first
    let replies: Vec<Value> = posts
        .iter()
        .rev()
        .filter(|post| !post.is_root())
        .map(graph_message)
        .collect();
    let path = format!("teams/{group}/channels/{channel}/messages/{root}/replies");
    page(&server, &path, &query, &replies)
}

async fn reply(
    State(server): Server,
    Path((_, channel, root, id)): Path<(String, String, String, String)>,
) -> Response {
    let posts = server.world.thread(&channel, &root);
    let Some(reply) = posts.iter().find(|post| !post.is_root() && post.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    Json(graph_message(reply)).into_response()
}

async fn hosted(
    State(server): Server,
    Path((_, _, _, id)): Path<(String, String, String, String)>,
) -> Response {
    file(locked(&server.world.images).get(&id).cloned())
}

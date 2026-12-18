//! Who gets in.

use axum::http::StatusCode;
use serde_json::{Value, json};
use switchboard_server::identity::Authenticator;

use crate::{
    common::Server,
    entra::{APP, Entra, TENANT},
};

type Change = fn(&mut Value);

async fn server(entra: &Entra) -> Server {
    let variables = [("ENTRA_TENANT_ID", TENANT), ("ENTRA_CLIENT_ID", APP)];
    Server::with(&variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
    .await
}

#[tokio::test]
async fn nothing_is_readable_without_a_sign_in() {
    let entra = Entra::start().await;
    let server = server(&entra).await;
    let document: Value =
        serde_json::from_str(&switchboard_server::openapi_json()).expect("the description");
    let mut checked = 0;
    for (path, item) in document["paths"].as_object().expect("paths") {
        for method in ["get", "post", "put", "delete"] {
            if item.get(method).is_none() || path == "/v1/sign_in_config" {
                continue;
            }
            let path = path.replace("{version}", "1").replace("{id}", "x_12345678");
            let (status, body) = server.call(&method.to_uppercase(), &path, None).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{method} {path}");
            assert_eq!(body["error"]["type"], "authentication_error");
            checked += 1;
        }
    }
    assert!(checked > 50, "{checked} routes");
    let config = server.ok("GET", "/v1/sign_in_config", None).await;
    assert_eq!(config["scope"], format!("{APP}/.default"));
}

#[tokio::test]
async fn wrong_tokens_are_refused() {
    let entra = Entra::start().await;
    let mut server = server(&entra).await;
    let wrong: [(&str, Change); 5] = [
        ("another app", |claims| claims["aud"] = json!("other")),
        ("another issuer", |claims| {
            claims["iss"] = json!("https://login.example.com");
        }),
        ("another tenant", |claims| claims["tid"] = json!("other")),
        ("an old token", |claims| claims["exp"] = json!(1_000_000)),
        ("no person", |claims| {
            claims.as_object_mut().expect("claims").remove("oid");
        }),
    ];
    for (what, change) in wrong {
        server.token = Some(entra.token(change));
        let (status, _) = server.call("GET", "/v1/me", None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{what}");
    }
    let other_key = Entra::start().await;
    server.token = Some(other_key.token(|_| {}));
    let (status, _) = server.call("GET", "/v1/me", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "another key");

    server.token = Some(entra.token(|claims| claims["roles"] = json!(["Reader"])));
    let (status, _) = server.call("GET", "/v1/me", None).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no role");
}

#[tokio::test]
async fn users_work_with_sessions_and_admins_change_definitions() {
    let entra = Entra::start().await;
    let mut server = server(&entra).await;
    server.token = Some(entra.token(|claims| claims["roles"] = json!(["Switchboard.Admin"])));
    let deployment = server.deploy().await;

    server.token = Some(entra.token(|_| {}));
    let me = server.ok("GET", "/v1/me", None).await;
    assert_eq!((&me["name"], &me["role"]), (&json!("Ada"), &json!("user")));
    let agent = json!({"name": "mine", "model": {"id": "echo"}});
    let (status, body) = server.call("POST", "/v1/agents", Some(agent)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"]["type"], "permission_error");

    let start = json!({"deployment_id": deployment, "content": []});
    let session = server.ok("POST", "/v1/sessions", Some(start)).await;
    assert_eq!(session["metadata"]["created_by"], "Ada");
    assert_eq!(session["metadata"]["created_by_id"], "person");
    let path = format!("/v1/sessions/{}", session["id"].as_str().expect("an ID"));
    let result =
        json!({"events": [{"type": "user.custom_tool_result", "custom_tool_use_id": "x"}]});
    let (status, _) = server
        .call("POST", &format!("{path}/events"), Some(result))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = server.call("DELETE", &path, None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn files_are_moved_with_a_link_only() {
    let entra = Entra::start().await;
    let variables = [
        ("ENTRA_TENANT_ID", TENANT),
        ("ENTRA_CLIENT_ID", APP),
        ("AZURE_FEDERATED_TOKEN_FILE", "/nowhere"),
    ];
    let mut server = Server::with(&variables, |sign_in| {
        Authenticator::with_authority(sign_in, &entra.authority).expect("set up")
    })
    .await;
    for token in [None, Some(entra.token(|_| {}))] {
        server.token = token;
        for method in ["GET", "PUT"] {
            let path = "/transfers/forged/report.csv";
            let (status, body) = server.call(method, path, None).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method}");
            assert_eq!(body["error"]["type"], "not_found_error");
        }
    }
}

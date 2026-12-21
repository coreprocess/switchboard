//! Agents, credentials, memory, skills and files over HTTP.

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};

use switchboard_server::identity::Authenticator;

use crate::common::Server;

#[tokio::test]
async fn an_agent_is_changed_on_the_version_one_has_seen() {
    let server = Server::open().await;
    let spec = json!({"name": "ops", "model": {"id": "echo"}});
    let agent = server.create("/v1/agents", spec).await;
    let path = format!("/v1/agents/{}", agent["id"].as_str().expect("an ID"));

    let change =
        json!({"version": 1, "name": "ops", "model": {"id": "echo"}, "system": "Be brief."});
    let second = server.ok("PUT", &path, Some(change.clone())).await;
    assert_eq!(second["version"], 2);
    let stale = json!({"version": 1, "name": "other", "model": {"id": "echo"}});
    let (status, body) = server.call("PUT", &path, Some(stale)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let first = server.ok("GET", &format!("{path}?version=1"), None).await;
    assert!(first.get("system").is_none());
    let versions = server.ok("GET", &format!("{path}/versions"), None).await;
    assert_eq!(versions["data"].as_array().expect("a list").len(), 2);

    server.ok("POST", &format!("{path}/archive"), None).await;
    let all = server.ok("GET", "/v1/agents", None).await;
    assert_eq!(all["data"], json!([]));
    let all = server
        .ok("GET", "/v1/agents?include_archived=true", None)
        .await;
    assert_eq!(all["data"].as_array().expect("a list").len(), 1);
}

#[tokio::test]
async fn deployments_and_environments_are_changed_on_the_state_one_has_seen() {
    let server = Server::open().await;
    server.deploy().await;
    for list in ["/v1/deployments", "/v1/environments"] {
        let listed = server.ok("GET", list, None).await;
        let seen = &listed["data"][0];
        let path = format!("{list}/{}", seen["id"].as_str().expect("an ID"));
        let change = |description: &str, expected: &Value| {
            let mut body = seen.clone();
            body["description"] = json!(description);
            body["expected_updated_at"] = expected.clone();
            Some(body)
        };
        let first = change("first", &seen["updated_at"]);
        let first = server.ok("PUT", &path, first).await;
        let stale = change("stale", &seen["updated_at"]);
        let (status, body) = server.call("PUT", &path, stale).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"]["type"], "conflict_error");
        let kept = server.ok("GET", &path, None).await;
        assert_eq!(kept, first);

        let second = change("second", &first["updated_at"]);
        server.ok("PUT", &path, second).await;
        server
            .ok("PUT", &path, change("whatever", &Value::Null))
            .await;
        let (status, _) = server
            .call("PUT", &path, change("x", &json!("yesterday")))
            .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        server.ok("POST", &format!("{path}/archive"), None).await;
        let late = server
            .call("PUT", &path, change("late", &Value::Null))
            .await;
        assert_eq!(late.0, StatusCode::CONFLICT, "it is archived");
    }
}

#[tokio::test]
async fn mistakes_are_explained() {
    let server = Server::open().await;
    let space = server.space().await;
    let (status, body) = server
        .call(
            "POST",
            "/v1/agents",
            Some(json!({"space_id": space, "name": "ops"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"]["type"], "invalid_request_error");
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(message.contains("model"), "{message}");

    for path in ["/v1/agents/agent_unknown1", "/v1/nothing"] {
        let (status, body) = server.call("GET", path, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        assert_eq!(body["error"]["type"], "not_found_error", "{path}");
    }
}

#[tokio::test]
async fn secrets_go_in_and_never_come_out() {
    let server = Server::open().await;
    let vault = server
        .create("/v1/vaults", json!({"display_name": "main"}))
        .await;
    let path = format!(
        "/v1/vaults/{}/credentials",
        vault["id"].as_str().expect("an ID")
    );
    let spec = json!({
        "display_name": "Token",
        "auth": {"type": "environment_variable", "secret_name": "TOKEN", "allowed_hosts": ["api.example.com"]},
    });
    let credential = server.ok("POST", &path, Some(spec)).await;
    assert_eq!(credential["status"], "needs_attention");
    let secret = format!(
        "/v1/credentials/{}/secret",
        credential["id"].as_str().expect("an ID")
    );
    let (status, _) = server
        .call("PUT", &secret, Some(json!({"token": "two\nlines"})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    server
        .ok("PUT", &secret, Some(json!({"token": "very-secret"})))
        .await;
    let listed = server.ok("GET", &path, None).await;
    assert_eq!(listed["data"][0]["status"], "active");
    assert!(!listed.to_string().contains("very-secret"));

    let allowed = ["https://logs.example.com/mcp"];
    server.test_db.allow_servers(&allowed).await;
    let sign_in = json!({
        "display_name": "Logs", "auth": {"type": "mcp_oauth", "mcp_server_url": "https://logs.example.com/mcp"},
    });
    let credential = server.ok("POST", &path, Some(sign_in)).await;
    let secret = format!(
        "/v1/credentials/{}/secret",
        credential["id"].as_str().expect("an ID")
    );
    let (status, _) = server
        .call("PUT", &secret, Some(json!({"token": "x"})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a sign-in takes no token");
}

#[tokio::test]
async fn a_failed_sign_in_comes_back_to_the_web_app() {
    let server = Server::open().await;
    let response = server
        .send("GET", "/oauth/callback?state=unknown&code=x", None)
        .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let target = response.headers()[header::LOCATION]
        .to_str()
        .expect("an address");
    assert!(
        target.starts_with("http://localhost:8080/vaults?sign_in_error="),
        "{target}"
    );
}

#[tokio::test]
async fn memories_are_not_overwritten_by_accident() {
    let server = Server::open().await;
    let store = server
        .create("/v1/memory_stores", json!({"name": "notes"}))
        .await;
    let store = format!("/v1/memory_stores/{}", store["id"].as_str().expect("an ID"));
    let file = format!("{store}/memory?path=a%2Fb.md");
    let new = json!({"content": "one", "expected_sha256": ""});
    let first = server.ok("PUT", &file, Some(new.clone())).await;
    assert_eq!(
        (&first["path"], &first["content"]),
        (&json!("a/b.md"), &json!("one"))
    );
    let (status, _) = server.call("PUT", &file, Some(new)).await;
    assert_eq!(status, StatusCode::CONFLICT, "the file exists already");
    let change = json!({"content": "two", "expected_sha256": first["content_sha256"]});
    server.ok("PUT", &file, Some(change.clone())).await;
    let change = json!({"content": "three", "expected_sha256": first["content_sha256"]});
    let (status, _) = server.call("PUT", &file, Some(change)).await;
    assert_eq!(status, StatusCode::CONFLICT, "somebody was faster");

    let versions = server
        .ok(
            "GET",
            &format!("{store}/memory_versions?path=a%2Fb.md"),
            None,
        )
        .await;
    assert_eq!(versions["data"][0]["actor"]["name"], "Developer");
    server.ok("DELETE", &file, None).await;
    let files = server.ok("GET", &format!("{store}/memories"), None).await;
    assert_eq!(files["data"], json!([]));
}

#[tokio::test]
async fn skills_are_versioned_folders() {
    let server = Server::open().await;
    // "---\nname: ops\ndescription: Looks at logs\n---\n"
    let main = "LS0tCm5hbWU6IG9wcwpkZXNjcmlwdGlvbjogTG9va3MgYXQgbG9ncwotLS0K";
    let files = json!({"files": [{"path": "SKILL.md", "content": main}]});
    let skill = server.create("/v1/skills", files.clone()).await;
    assert_eq!(skill["name"], "ops");
    let path = format!("/v1/skills/{}", skill["id"].as_str().expect("an ID"));
    let same = server.ok("PUT", &path, Some(files.clone())).await;
    assert_eq!(same["latest_version"], 1, "nothing changed");
    let read = server.ok("GET", &format!("{path}/versions/1"), None).await;
    assert_eq!(read, files);
    let more = json!({"files": [{"path": "SKILL.md", "content": main}, {"path": "x/y.md", "content": "eA=="}]});
    let second = server.ok("PUT", &path, Some(more)).await;
    assert_eq!(second["latest_version"], 2);
}

#[tokio::test]
async fn files_come_back_as_downloads_of_the_session_that_knows_them() {
    let server = Server::open().await;
    let deployment = server.deploy().await;
    let upload = Request::post("/v1/files?name=page.html")
        .header(header::CONTENT_TYPE, "text/html")
        .body(Body::from("<script>alert(1)</script>"))
        .expect("a request");
    let response = server.raw(upload).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let stored: serde_json::Value = serde_json::from_slice(&body).expect("json");
    let file = stored["id"].as_str().expect("an ID");
    let attached = json!([{"type": "document", "source": {"type": "file", "file_id": file}}]);
    let mut sessions = Vec::new();
    for content in [attached, json!([])] {
        let start = json!({"deployment_id": deployment, "content": content});
        let session = server.ok("POST", "/v1/sessions", Some(start)).await;
        let id = session["id"].as_str().expect("an ID");
        sessions.push(format!("/v1/sessions/{id}/files/{file}/content"));
    }
    let (status, _) = server.call("GET", &sessions[1], None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another session's file");
    let old = format!("/v1/files/{file}/content");
    let (status, _) = server.call("GET", &old, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a file alone is not read");
    let response = server.send("GET", &sessions[0], None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment"
    );
    assert_eq!(
        response.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );

    let upload = Request::post("/v1/files?name=..%2Fx")
        .body(Body::from("x"))
        .expect("a request");
    assert_eq!(server.raw(upload).await.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_github_app_needs_no_secret() {
    let server = Server::open().await;
    let allowed = ["https://mcp.example.com", "https://mcp.example.com/v2"];
    server.test_db.allow_servers(&allowed).await;
    let vault = server
        .create("/v1/vaults", json!({"display_name": "main"}))
        .await;
    let path = format!(
        "/v1/vaults/{}/credentials",
        vault["id"].as_str().expect("an ID")
    );
    let mut spec = json!({
        "display_name": "GitHub",
        "auth": {
            "type": "github_app", "app_client_id": "Iv1.0000000000000000",
            "key_url": "https://example.vault.azure.net/keys/app", "accounts": ["acme"],
            "secret_name": "GITHUB_TOKEN", "mcp_server_url": "https://mcp.example.com/",
        },
    });
    let credential = server.ok("POST", &path, Some(spec.clone())).await;
    assert_eq!(credential["status"], "active");
    let credential = format!(
        "/v1/credentials/{}",
        credential["id"].as_str().expect("an ID")
    );
    let secret = json!({"token": "x"});
    let (status, _) = server
        .call("PUT", &format!("{credential}/secret"), Some(secret))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    spec["auth"]["accounts"] = json!(["acme", "acme-labs"]);
    spec["auth"]["mcp_server_url"] = json!("https://mcp.example.com/v2");
    let changed = server.ok("PUT", &credential, Some(spec)).await;
    assert_eq!(changed["auth"]["accounts"][1], "acme-labs");
    let (status, body) = server
        .call("POST", &format!("{credential}/check"), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(
        message.contains("acme-labs: no Azure access token"),
        "{message}"
    );
}

#[tokio::test]
async fn the_own_identity_signs_in_to_configured_servers_only() {
    let app = "00000000-0000-0000-0000-000000000001";
    let servers = format!("https://mcp.example.com/mcp={app}");
    let variables = [
        ("SIGN_IN", "open"),
        ("MCP_IDENTITY_SERVERS", servers.as_str()),
    ];
    let server = Server::with(&variables, |sign_in| {
        Authenticator::new(sign_in).expect("set up")
    })
    .await;
    // the workspace allows both servers: what is refused below is refused by the configuration
    let allowed = [
        "https://mcp.example.com/mcp",
        "https://other.example.com/mcp",
    ];
    server.test_db.allow_servers(&allowed).await;
    let vault = server
        .create("/v1/vaults", json!({"display_name": "main"}))
        .await;
    let path = format!(
        "/v1/vaults/{}/credentials",
        vault["id"].as_str().expect("an ID")
    );
    let spec = |url: &str| {
        json!({
            "display_name": "Data",
            "auth": {"type": "azure_identity", "mcp_server_url": url},
        })
    };
    let other = spec("https://other.example.com/mcp");
    let (status, _) = server.call("POST", &path, Some(other.clone())).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    let credential = spec("https://mcp.example.com/mcp");
    let credential = server.ok("POST", &path, Some(credential)).await;
    assert_eq!(credential["status"], "active");
    let credential = format!(
        "/v1/credentials/{}",
        credential["id"].as_str().expect("an ID")
    );
    let (status, _) = server.call("PUT", &credential, Some(other)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let secret = json!({"token": "x"});
    let (status, _) = server
        .call("PUT", &format!("{credential}/secret"), Some(secret))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

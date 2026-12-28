//! Professions, environments, credentials, memory, skills and files over HTTP.

use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode, header},
};
use serde_json::{Value, json};
use switchboard_server::identity::Authenticator;

use crate::common::{Server, data_of, id_of, read};

/// "---\nname: ops\ndescription: Looks at logs\n---\n"
const SKILL: &str = "LS0tCm5hbWU6IG9wcwpkZXNjcmlwdGlvbjogTG9va3MgYXQgbG9ncwotLS0K";

#[tokio::test]
async fn a_profession_is_changed_on_the_version_one_has_seen() {
    let server = Server::open().await;
    let id = server.profession("ops", json!({})).await;
    let path = format!("/v1/professions/{id}");
    let first = server.ok("GET", &path, None).await;
    let change = |based_on: i64, system: &str| {
        let mut change = first.clone();
        change["based_on"] = json!(based_on);
        change["system"] = json!(system);
        Some(change)
    };
    let second = server.ok("PUT", &path, change(1, "Be kind.")).await;
    assert_eq!(second["version"], 2);
    assert_eq!(second["updated_by"]["id"], "developer");
    let (status, body) = server.call("PUT", &path, change(1, "Be loud.")).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    let same = server.ok("PUT", &path, change(2, "Be kind.")).await;
    assert_eq!(same["version"], 2, "nothing changed");

    // going back is saving the old content again
    let versions = server.ok("GET", &format!("{path}/versions"), None).await;
    let oldest = data_of(&versions).last().expect("a version");
    assert_eq!(oldest["system"], "Be brief.");
    let mut back = oldest.clone();
    back["based_on"] = json!(2);
    let third = server.ok("PUT", &path, Some(back)).await;
    assert_eq!(
        (&third["version"], &third["system"]),
        (&json!(3), &json!("Be brief."))
    );
}

#[tokio::test]
async fn one_is_warned_before_a_change_reaches_others() {
    let server = Server::open().await;
    let store = server
        .create("/v1/memory-stores", json!({"name": "notes"}))
        .await;
    let files = json!({"files": [{"path": "SKILL.md", "content": SKILL}]});
    let skill = server.create("/v1/skills", files).await;
    let setup = json!({
        "memory": [{"memory_store_id": store["id"]}], "skill_ids": [skill["id"]],
    });
    let profession = server.profession("ops", setup).await;
    let boss = json!({"profession_ids": [profession]});
    server.profession("boss", boss).await;
    let agent = server.start(&profession, "Go").await;
    let path = format!("/v1/professions/{profession}");
    let environment = server.ok("GET", &path, None).await["environment_id"].clone();
    let environment = environment.as_str().expect("an ID");
    for (thing, named_by) in [
        (format!("/v1/memory-stores/{}", id_of(&store)), "ops"),
        (format!("/v1/skills/{}", id_of(&skill)), "ops"),
        (format!("/v1/environments/{environment}"), "ops"),
        (path.clone(), "boss"),
    ] {
        let affected = format!("{thing}/affected");
        let affected = server.ok("GET", &affected, None).await;
        assert_eq!(
            affected,
            json!({"agents": 1, "professions": [named_by]}),
            "{thing}"
        );
    }

    // an environment that is used stays; everything else is taken out of the setups
    let environment = format!("/v1/environments/{environment}");
    let (status, _) = server.call("DELETE", &environment, None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    for thing in [
        format!("/v1/memory-stores/{}", id_of(&store)),
        format!("/v1/skills/{}", id_of(&skill)),
        path,
    ] {
        server.ok("DELETE", &thing, None).await;
        let (status, _) = server.call("GET", &thing, None).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{thing}");
    }
    let setup = format!("/v1/agents/{agent}/setup");
    let setup = server.ok("GET", &setup, None).await;
    assert_eq!(setup["setup"]["system"], "Be brief.", "it keeps the rest");
    assert_eq!(setup["setup"]["skill_ids"], json!([]));
}

#[tokio::test]
async fn environments_are_changed_on_the_state_one_has_seen() {
    let server = Server::open().await;
    let environment = json!({
        "name": "main", "networking": {"type": "limited"}, "tools": {"default": {"enabled": false}},
    });
    let seen = &server.create("/v1/environments", environment).await;
    let path = format!("/v1/environments/{}", id_of(seen));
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
    assert_eq!(server.ok("GET", &path, None).await, first);
    for unseen in [Value::Null, json!("yesterday")] {
        let (status, _) = server.call("PUT", &path, change("x", &unseen)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unseen}");
    }
    server.ok("DELETE", &path, None).await;
    let (status, _) = server.call("GET", &path, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn mistakes_are_explained() {
    let server = Server::open().await;
    let space = server.space().await;
    let (status, body) = server
        .call(
            "POST",
            "/v1/professions",
            Some(json!({"space_id": space, "name": "ops", "environment_id": "env_1"})),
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
    let path = server.credentials().await;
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
        .call(
            "PUT",
            &secret,
            Some(json!({"based_on": 1, "token": "two\nlines"})),
        )
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    server
        .ok(
            "PUT",
            &secret,
            Some(json!({"based_on": 1, "token": "very-secret"})),
        )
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
        .call("PUT", &secret, Some(json!({"based_on": 1, "token": "x"})))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "a sign-in takes no token");
}

#[tokio::test]
async fn a_new_host_gets_only_what_is_entered_for_it() {
    let server = Server::open().await;
    let path = server.credentials().await;
    let spec = |based_on: i32, name: &str, hosts: &[&str]| {
        json!({
            "based_on": based_on, "display_name": name,
            "auth": {"type": "environment_variable", "secret_name": "TOKEN", "allowed_hosts": hosts},
        })
    };
    let both = ["api.example.com", "files.example.com"];
    let created = server
        .ok("POST", &path, Some(spec(0, "Token", &both)))
        .await;
    let credential = format!("/v1/credentials/{}", id_of(&created));
    let secret = format!("{credential}/secret");
    let token = |based_on: i32| Some(json!({"based_on": based_on, "token": "very-secret"}));
    server.ok("PUT", &secret, token(1)).await;

    let fewer = Some(spec(1, "Files", &both[1..]));
    let fewer = server.ok("PUT", &credential, fewer).await;
    assert_eq!(
        (&fewer["status"], &fewer["revision"]),
        (&json!("active"), &json!(2))
    );
    let more = Some(spec(2, "Files", &both));
    let more = server.ok("PUT", &credential, more).await;
    assert_eq!(more["status"], "needs_attention", "{more}");
    let why = more["status_reason"].as_str().expect("a reason");
    assert!(why.contains("a host was added"), "{why}");
    let stored = server.db().secret(&id_of(&created)).await.expect("read");
    assert!(stored.is_none());

    // neither a change nor a secret goes to what somebody else made of it meanwhile
    let stale = Some(spec(2, "Mine", &both[1..]));
    for (path, body) in [(&credential, stale), (&secret, token(2))] {
        let (status, body) = server.call("PUT", path, body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
    }
    server.ok("PUT", &secret, token(3)).await;
    let listed = server.ok("GET", &path, None).await;
    let listed = &listed["data"][0];
    // connections with the old secret notice by this
    assert_ne!(listed["updated_at"], more["updated_at"]);
    assert_eq!(
        (&listed["status"], &listed["display_name"]),
        (&json!("active"), &json!("Files"))
    );
}

#[tokio::test]
async fn nobody_finishes_the_sign_in_of_somebody_else() {
    let server = Server::open().await;
    server
        .test_db
        .allow_servers(&["https://mcp.example.com"])
        .await;
    let path = server.credentials().await;
    let spec = json!({
        "display_name": "Data", "auth": {"type": "mcp_oauth", "mcp_server_url": "https://mcp.example.com"},
    });
    let credential = id_of(&server.ok("POST", &path, Some(spec)).await);
    let me = server.ok("GET", "/v1/me", None).await;
    let me = me["id"].as_str().expect("an ID");
    let result = |state: &str| {
        let result =
            json!({"state": state, "error": "access_denied", "error_description": "Not today"});
        server.call("POST", "/v1/credential_sign_ins", Some(result))
    };
    for (person, told) in [
        (me, "Not today"),
        ("somebody else", "unknown or has expired"),
    ] {
        server.begin_sign_in(person, &credential, person).await;
        let (status, body) = result(person).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let message = body["error"]["message"].as_str().expect("a message");
        assert!(message.contains(told), "{message}");
    }
    // it is left for who began it
    let left = server
        .db()
        .flow_credential("somebody else", "somebody else");
    assert_eq!(left.await.expect("read"), Some(credential));
}

#[tokio::test]
async fn memories_are_not_overwritten_by_accident() {
    let server = Server::open().await;
    let store = server
        .create("/v1/memory-stores", json!({"name": "notes"}))
        .await;
    let store = format!("/v1/memory-stores/{}", store["id"].as_str().expect("an ID"));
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
    assert_eq!(versions["next"], Value::Null);
    server.ok("DELETE", &file, None).await;
    let files = server.ok("GET", &format!("{store}/memories"), None).await;
    assert_eq!(files["data"], json!([]));
}

#[tokio::test]
async fn a_memory_store_is_changed_as_it_was_seen() {
    let server = Server::open().await;
    let store = server
        .create("/v1/memory-stores", json!({"name": "notes"}))
        .await;
    let path = format!("/v1/memory-stores/{}", id_of(&store));
    let change =
        |name: &str| Some(json!({"name": name, "expected_updated_at": store["updated_at"]}));
    server.ok("PUT", &path, change("journal")).await;
    let (status, _) = server.call("PUT", &path, change("diary")).await;
    assert_eq!(status, StatusCode::CONFLICT, "somebody was faster");
    assert_eq!(server.ok("GET", &path, None).await["name"], "journal");
}

#[tokio::test]
async fn every_change_of_a_memory_is_found() {
    let server = Server::open().await;
    let store = server
        .create("/v1/memory-stores", json!({"name": "notes"}))
        .await;
    let store = format!("/v1/memory-stores/{}", id_of(&store));
    for number in 0..65 {
        let content = Some(json!({"content": number.to_string()}));
        server
            .ok("PUT", &format!("{store}/memory?path=a.md"), content)
            .await;
    }
    let mut address = format!("{store}/memory_versions?path=a.md");
    let mut found = Vec::new();
    let mut pages = 0;
    loop {
        let page = server.ok("GET", &address, None).await;
        pages += 1;
        for version in page["data"].as_array().expect("a list") {
            found.push(version["content"].as_str().expect("text").to_owned());
        }
        let Some(next) = page["next"].as_str() else {
            break;
        };
        address = format!("{store}/memory_versions?path=a.md&before={next}");
    }
    let written: Vec<String> = (0..65).rev().map(|number| number.to_string()).collect();
    assert_eq!((found, pages), (written, 3));
}

#[tokio::test]
async fn skills_are_versioned_folders() {
    let server = Server::open().await;
    let files = json!({"files": [{"path": "SKILL.md", "content": SKILL}]});
    let skill = server.create("/v1/skills", files.clone()).await;
    assert_eq!(skill["name"], "ops");
    let path = format!("/v1/skills/{}", skill["id"].as_str().expect("an ID"));
    let save = |based_on: i32, files: &Value| {
        let mut body = files.clone();
        body["based_on"] = json!(based_on);
        Some(body)
    };
    let same = server.ok("PUT", &path, save(1, &files)).await;
    assert_eq!(same["latest_version"], 1, "nothing changed");
    let read = server.ok("GET", &format!("{path}/versions/1"), None).await;
    assert_eq!(read, files);
    let more = json!({"files": [{"path": "SKILL.md", "content": SKILL}, {"path": "x/y.md", "content": "eA=="}]});
    let second = server.ok("PUT", &path, save(1, &more)).await;
    assert_eq!(second["latest_version"], 2);
    let (status, _) = server.call("PUT", &path, save(1, &files)).await;
    assert_eq!(status, StatusCode::CONFLICT, "somebody was faster");
}

#[tokio::test]
async fn files_come_back_as_downloads_of_the_agent_that_has_them() {
    let server = Server::open().await;
    let profession = server.profession("ops", json!({})).await;
    let upload = Request::post("/v1/files?name=page.html")
        .header(header::CONTENT_TYPE, "text/html")
        .body(Body::from("<script>alert(1)</script>"))
        .expect("a request");
    let response = server.raw(upload).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let body = to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("a body");
    let stored: Value = serde_json::from_slice(&body).expect("json");
    assert_eq!(
        (
            &stored["name"],
            &stored["media_type"],
            &stored["size_bytes"]
        ),
        (&json!("page.html"), &json!("text/html"), &json!(25))
    );
    let file = id_of(&stored);
    let agent = server.start(&profession, "Look").await;
    let other = server.start(&profession, "Look").await;
    let message = Some(json!({"file_ids": [file]}));
    let messages = format!("/v1/agents/{agent}/messages");
    server.ok("POST", &messages, message).await;
    let elsewhere = format!("/v1/agents/{other}/files/{file}");
    let (status, _) = server.call("GET", &elsewhere, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "another agent's file");
    let alone = format!("/v1/files/{file}");
    let (status, _) = server.call("GET", &alone, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "a file alone is not read");
    let path = format!("/v1/agents/{agent}/files/{file}");
    let response = server.send("GET", &path, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.headers()[header::CONTENT_DISPOSITION],
        "attachment"
    );
    assert_eq!(
        response.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );
}

#[tokio::test]
async fn uploads_are_checked() {
    let server = Server::open().await;
    let upload = async |name: &str, content: Vec<u8>| {
        let request = Request::post(format!("/v1/files?name={name}")).body(Body::from(content));
        read(server.raw(request.expect("a request")).await).await
    };
    for (name, content) in [
        ("..%2Fx", "x"),
        // becomes a slash when look-alikes are folded
        ("a%EF%BC%8Fb", "x"),
        ("a%0Ab", "x"),
        // not as many characters as a name may have bytes, but more bytes
        (&"%C3%BC".repeat(130), "x"),
        ("empty", ""),
    ] {
        let (status, _) = upload(name, content.into()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{name}");
    }
    let (status, _) = upload("large", vec![b'x'; 30 * 1024 * 1024 + 1]).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    let (_, stored) = upload("%5Bteams%5D.csv", b"x".to_vec()).await;
    assert_eq!(stored["name"], "[user-typed teams].csv");
}

#[tokio::test]
async fn a_github_app_needs_no_secret() {
    let server = Server::open().await;
    let allowed = ["https://mcp.example.com", "https://mcp.example.com/v2"];
    server.test_db.allow_servers(&allowed).await;
    let path = server.credentials().await;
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

    spec["based_on"] = json!(1);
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
async fn a_github_app_is_for_the_accounts_it_names_or_for_all() {
    let server = Server::open().await;
    let path = server.credentials().await;
    let spec = |change: Value| {
        let mut auth = json!({
            "type": "github_app", "app_client_id": "Iv1.0000000000000000",
            "key_url": "https://example.vault.azure.net/keys/app", "accounts": ["acme"],
            "secret_name": "GITHUB_TOKEN",
        });
        for (name, value) in change.as_object().expect("an object") {
            auth[name] = value.clone();
        }
        json!({"display_name": "GitHub", "auth": auth})
    };
    // what clients sent before still means the accounts that are named
    let named = server.ok("POST", &path, Some(spec(json!({})))).await;
    assert_eq!(named["auth"]["all_accounts"], false);

    for bad in [
        // an empty list alone never means all accounts
        json!({"accounts": []}),
        json!({"accounts": [], "all_accounts": false}),
        json!({"accounts": ["a/b"], "all_accounts": true}),
        json!({"all_accounts": "yes"}),
    ] {
        let (status, body) = server.call("POST", &path, Some(spec(bad.clone()))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}: {body}");
    }
    let (_, body) = server
        .call("POST", &path, Some(spec(json!({"accounts": []}))))
        .await;
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(message.contains("all_accounts"), "{message}");

    let all = json!({"accounts": [], "all_accounts": true, "secret_name": "ALL_TOKEN"});
    let all = server.ok("POST", &path, Some(spec(all))).await;
    assert_eq!(all["auth"]["all_accounts"], true);
    assert_eq!(all["auth"]["accounts"], json!([]));
    assert_eq!(all["status"], "active");
    let credential = format!("/v1/credentials/{}", id_of(&all));

    // there is no Azure here that would sign the question to GitHub
    let (status, body) = server
        .call("POST", &format!("{credential}/check"), None)
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let message = body["error"]["message"].as_str().expect("a message");
    assert!(message.starts_with("no Azure access token"), "{message}");

    let mut with_default = spec(json!({"all_accounts": true, "secret_name": "ALL_TOKEN"}));
    with_default["based_on"] = json!(1);
    let changed = server.ok("PUT", &credential, Some(with_default)).await;
    assert_eq!(changed["auth"]["accounts"], json!(["acme"]));
    let mut back = spec(json!({"secret_name": "ALL_TOKEN"}));
    back["based_on"] = json!(2);
    let changed = server.ok("PUT", &credential, Some(back)).await;
    assert_eq!(changed["auth"]["all_accounts"], false);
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
    let path = server.credentials().await;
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
    let mut other = other;
    other["based_on"] = json!(1);
    let (status, _) = server.call("PUT", &credential, Some(other)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let secret = json!({"token": "x"});
    let (status, _) = server
        .call("PUT", &format!("{credential}/secret"), Some(secret))
        .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

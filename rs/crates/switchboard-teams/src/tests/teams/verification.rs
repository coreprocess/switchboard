//! Who may send activities: only the Bot Framework, with a token for this bot, this channel and this address.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};

use super::{
    bench::{Reply, TeamsBench, teams_bench, with},
    signer::{KEY_ID, MICROSOFT, Signer, claims},
};
use crate::{
    moment::system_now,
    teams::{
        activity::Activity,
        auth::{AuthError, Authenticator},
        http,
    },
    tests::support::{APP_ID, CHANNEL},
};

async fn sent_with(bench: &TeamsBench, header: &str) -> Reply {
    let status = bench.mention(CHANNEL, "status");
    bench.request(Some(header), status.to_string()).await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_of_the_bot_framework_opens_the_endpoint() {
    let bench = teams_bench().await;
    let claims = claims(bench.server.url.as_str());
    let reply = sent_with(&bench, &MICROSOFT.bearer(KEY_ID, &claims)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let answers = bench.world.own_posts(|_| true);
    assert_eq!(answers.len(), 1, "the command was answered");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_other_token_is_refused() {
    let bench = teams_bench().await;
    let good = claims(bench.server.url.as_str());
    let now = system_now().unix_timestamp();
    let changed = |changes: Value| MICROSOFT.bearer(KEY_ID, &with(good.clone(), changes));
    let header = |header: Value| format!("Bearer {}", MICROSOFT.token(&header, &good));
    let unsigned = MICROSOFT.bearer(KEY_ID, &good);
    let unsigned = unsigned.rsplit_once('.').expect("three parts").0;
    let cases = [
        ("no bearer", "Basic abc".to_owned()),
        ("no token", "Bearer abc".to_owned()),
        ("no signature", format!("{unsigned}.")),
        ("another key", Signer::new().bearer(KEY_ID, &good)),
        ("an unknown key", MICROSOFT.bearer("key-9", &good)),
        ("no key ID", header(json!({ "alg": "RS256", "typ": "JWT" }))),
        (
            "no algorithm",
            header(json!({ "alg": "none", "kid": KEY_ID })),
        ),
        (
            "another algorithm",
            header(json!({ "alg": "HS256", "kid": KEY_ID })),
        ),
        (
            "another issuer",
            changed(json!({ "iss": "https://example.com" })),
        ),
        (
            "another bot",
            changed(json!({ "aud": "00000000-0000-0000-0000-000000000000" })),
        ),
        ("expired", changed(json!({ "exp": now - 600 }))),
        ("not valid yet", changed(json!({ "nbf": now + 600 }))),
        (
            "not valid yet, as text",
            changed(json!({ "nbf": (now + 600).to_string() })),
        ),
        ("no expiry", changed(json!({ "exp": null }))),
        (
            "another address",
            changed(json!({ "serviceurl": "https://smba.trafficmanager.net/emea/" })),
        ),
        ("no address", changed(json!({ "serviceurl": null }))),
    ];
    for (what, header) in cases {
        let reply = sent_with(&bench, &header).await;
        assert_eq!(reply.status, StatusCode::UNAUTHORIZED, "{what}");
        assert!(
            reply.body["jwt-auth-error"].is_string(),
            "{what}: {reply:?}"
        );
    }
    let status = bench.mention(CHANNEL, "status").to_string();
    let without = bench.request(None, status).await;
    assert_eq!(without.status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        without.body["jwt-auth-error"],
        "authorization header not found"
    );
    assert!(
        bench.world.own_posts(|_| true).is_empty(),
        "nothing was handled"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn clocks_may_differ_by_some_minutes() {
    let bench = teams_bench().await;
    let now = system_now().unix_timestamp();
    for changes in [json!({ "exp": now - 120 }), json!({ "nbf": now + 120 })] {
        let claims = with(claims(bench.server.url.as_str()), changes);
        let reply = sent_with(&bench, &MICROSOFT.bearer(KEY_ID, &claims)).await;
        assert_eq!(reply.status, StatusCode::OK);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_of_other_channels_do_not_vouch_for_teams() {
    let bench = teams_bench().await;
    bench
        .server
        .publish(vec![MICROSOFT.published(KEY_ID, &["webchat"])]);
    let token = MICROSOFT.bearer(KEY_ID, &claims(bench.server.url.as_str()));
    assert_eq!(
        sent_with(&bench, &token).await.status,
        StatusCode::UNAUTHORIZED
    );

    let bench = teams_bench().await;
    bench
        .server
        .publish(vec![MICROSOFT.published(KEY_ID, &["msteams", "webchat"])]);
    let token = MICROSOFT.bearer(KEY_ID, &claims(bench.server.url.as_str()));
    let other = with(
        bench.mention(CHANNEL, "status"),
        json!({ "channelId": "webchat" }),
    );
    let reply = bench.request(Some(&token), other.to_string()).await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_signing_keys_teams_is_asked_to_try_again() {
    let bench = teams_bench().await;
    bench.server.publish(Vec::new());
    let token = MICROSOFT.bearer(KEY_ID, &claims(bench.server.url.as_str()));
    assert_eq!(
        sent_with(&bench, &token).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn new_signing_keys_are_fetched_when_a_token_names_one() {
    let bench = teams_bench().await;
    let service_url = bench.server.url.as_str();
    let activity: Activity =
        serde_json::from_value(bench.mention(CHANNEL, "status")).expect("an activity");
    let authenticator = |pause| {
        let http = http::client().expect("a client");
        Authenticator::new(APP_ID.to_owned(), bench.server.at("openid"), http)
            .with_fetch_pause(pause)
    };
    let (eager, patient) = (
        authenticator(Duration::ZERO),
        authenticator(Duration::from_secs(60)),
    );
    let first = MICROSOFT.bearer(KEY_ID, &claims(service_url));
    for authenticator in [&eager, &patient] {
        assert_eq!(authenticator.verify(Some(&first), &activity).await, Ok(()));
    }

    let successor = Signer::new();
    bench
        .server
        .publish(vec![successor.published("key-2", &["msteams"])]);
    let second = successor.bearer("key-2", &claims(service_url));
    assert_eq!(eager.verify(Some(&second), &activity).await, Ok(()));
    let refused = patient.verify(Some(&second), &activity).await;
    assert!(
        matches!(refused, Err(AuthError::Refused(_))),
        "not fetched again so soon: {refused:?}"
    );

    // while the service is down, the known keys stay good
    bench.server.publish(Vec::new());
    let unknown = successor.bearer("key-3", &claims(service_url));
    assert!(matches!(
        eager.verify(Some(&unknown), &activity).await,
        Err(AuthError::Refused(_))
    ));
    assert_eq!(eager.verify(Some(&second), &activity).await, Ok(()));
}

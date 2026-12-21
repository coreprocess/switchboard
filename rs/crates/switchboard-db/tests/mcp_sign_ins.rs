//! Sign-ins of MCP clients: what works once, and what ends a sign-in.

use switchboard_core::space::Person;
use switchboard_db::{
    Db,
    mcp_sign_ins::{CodeBinding, Tokens},
    testing::TestDb,
};

const BINDING: CodeBinding<'static> = CodeBinding {
    client_id: "client",
    redirect_uri: "http://localhost:4000/callback",
    challenge: "challenge",
};

fn ada() -> Person {
    Person {
        id: "ada".to_owned(),
        name: "Ada".to_owned(),
    }
}

async fn code(db: &Db) -> String {
    db.start_mcp_sign_in(&ada(), "entra-1", BINDING)
        .await
        .expect("started")
}

async fn signed_in(db: &Db) -> Tokens {
    let code = code(db).await;
    let tokens = db.redeem_mcp_code(&code, BINDING).await.expect("asked");
    tokens.expect("tokens")
}

async fn renew(db: &Db, refresh: &str) -> Option<Tokens> {
    let renewal = db.mcp_renewal(refresh, "client").await.expect("asked")?;
    db.renew_mcp_tokens(&renewal.sign_in_id, refresh, &ada(), "entra-2")
        .await
        .expect("asked")
}

async fn run(db: &Db, statement: &'static str) {
    sqlx::query(statement)
        .execute(db.pool())
        .await
        .expect("changed");
}

#[tokio::test]
async fn a_code_works_once_and_only_for_its_client() {
    let test = TestDb::new().await;
    let first = code(&test.db).await;
    let wrong = [
        CodeBinding {
            client_id: "other",
            ..BINDING
        },
        CodeBinding {
            redirect_uri: "http://localhost:4001/callback",
            ..BINDING
        },
        CodeBinding {
            challenge: "other",
            ..BINDING
        },
    ];
    for binding in wrong {
        let tokens = test.db.redeem_mcp_code(&first, binding).await;
        assert!(tokens.expect("asked").is_none(), "{binding:?}");
    }
    let tokens = test.db.redeem_mcp_code(&first, BINDING).await;
    let tokens = tokens.expect("asked").expect("the attempts cost nothing");
    let person = test.db.mcp_person(&tokens.access).await.expect("asked");
    assert_eq!(person, Some(ada()));
    for other in [&tokens.refresh, &first] {
        assert_eq!(test.db.mcp_person(other).await.expect("asked"), None);
    }

    let again = test.db.redeem_mcp_code(&first, BINDING).await;
    assert!(again.expect("asked").is_none());
    let person = test.db.mcp_person(&tokens.access).await.expect("asked");
    assert_eq!(person, None, "a replayed code ends the sign-in");
    assert!(renew(&test.db, &tokens.refresh).await.is_none());
}

#[tokio::test]
async fn several_pods_redeem_a_code_once() {
    let test = TestDb::new().await;
    let other = Db::connect(&test.url, TestDb::cipher())
        .await
        .expect("another pod");
    for _ in 0..10 {
        let code = code(&test.db).await;
        let (one, two) = tokio::join!(
            test.db.redeem_mcp_code(&code, BINDING),
            other.redeem_mcp_code(&code, BINDING)
        );
        let redeemed = [one, two].map(|tokens| tokens.expect("asked").is_some());
        assert_eq!(redeemed.iter().filter(|done| **done).count(), 1);
    }
}

#[tokio::test]
async fn an_old_refresh_token_ends_the_sign_in() {
    let test = TestDb::new().await;
    let db = &test.db;
    let first = signed_in(db).await;
    let foreign = db.mcp_renewal(&first.refresh, "other").await;
    assert!(foreign.expect("asked").is_none());
    assert!(renew(db, &first.access).await.is_none());

    let second = renew(db, &first.refresh).await.expect("renewed");
    let renewal = db.mcp_renewal(&second.refresh, "client").await;
    assert_eq!(
        renewal
            .expect("asked")
            .expect("a sign-in")
            .entra_refresh_token,
        "entra-2"
    );
    let parallel = renew(db, &first.refresh).await;
    assert!(parallel.is_some(), "a client may renew twice at a time");

    run(
        db,
        "update mcp_tokens set used_at = now() - interval '2 minutes' where used_at is not null",
    )
    .await;
    assert!(renew(db, &first.refresh).await.is_none());
    assert_eq!(db.mcp_person(&second.access).await.expect("asked"), None);
}

#[tokio::test]
async fn tokens_and_sign_ins_expire() {
    let test = TestDb::new().await;
    let db = &test.db;
    let tokens = signed_in(db).await;
    run(
        db,
        "update mcp_tokens set expires_at = now() where kind = 'access'",
    )
    .await;
    assert_eq!(db.mcp_person(&tokens.access).await.expect("asked"), None);
    assert!(renew(db, &tokens.refresh).await.is_some());

    let late = code(db).await;
    run(db, "update mcp_tokens set expires_at = now()").await;
    let redeemed = db.redeem_mcp_code(&late, BINDING).await;
    assert!(redeemed.expect("asked").is_none());

    run(db, "update mcp_sign_ins set expires_at = now()").await;
    signed_in(db).await;
    let (count,): (i64,) = sqlx::query_as("select count(*) from mcp_sign_ins")
        .fetch_one(db.pool())
        .await
        .expect("counted");
    assert_eq!(count, 1, "what expired is removed");
}

#[tokio::test]
async fn another_person_does_not_take_over_a_sign_in() {
    let test = TestDb::new().await;
    let tokens = signed_in(&test.db).await;
    let renewal = test.db.mcp_renewal(&tokens.refresh, "client").await;
    let renewal = renewal.expect("asked").expect("a sign-in");
    let bob = Person {
        id: "bob".to_owned(),
        name: "Bob".to_owned(),
    };
    let renewed = test
        .db
        .renew_mcp_tokens(&renewal.sign_in_id, &tokens.refresh, &bob, "entra")
        .await;
    assert!(renewed.expect("asked").is_none());
}

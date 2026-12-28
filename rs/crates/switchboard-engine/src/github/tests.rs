use std::sync::atomic::Ordering;

use super::{fake::serve, *};

pub(super) fn app(key_url: &str) -> GithubApp {
    GithubApp {
        app_client_id: "Iv1.0000000000000000".into(),
        key_url: key_url.into(),
        identity_client_id: Some("signer".into()),
        accounts: vec!["acme".into(), "acme-labs".into()],
        all_accounts: false,
        secret_name: "GITHUB_TOKEN".into(),
        mcp_server_url: None,
    }
}

/// A credential for every account the app is installed for, which names these itself.
fn app_for_all(address: &str, accounts: &[&str]) -> GithubApp {
    GithubApp {
        accounts: accounts.iter().map(|name| (*name).to_owned()).collect(),
        all_accounts: true,
        ..app(&format!("{address}/keys/app"))
    }
}

struct Identities;

#[async_trait::async_trait]
impl TokenSource for Identities {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        Ok(format!("pod for {scope}"))
    }

    async fn token_as(&self, identity: &str, scope: &str) -> Result<String, TokenError> {
        Ok(format!("{identity} for {scope}"))
    }
}

#[tokio::test]
async fn a_token_is_shared_until_it_ends_or_is_refused() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    let (first, second) =
        tokio::join!(apps.token(&app, "acme-labs"), apps.token(&app, "acme-labs"));
    assert_eq!(first.expect("a token"), "ghs_1");
    assert_eq!(second.expect("a token"), "ghs_1");
    let other = apps.other_token(&app, "acme-labs", Some("ghs_1")).await;
    assert_eq!(other.expect("a token"), "ghs_2");
    let late = apps.other_token(&app, "acme-labs", Some("ghs_1")).await;
    assert_eq!(late.expect("a token"), "ghs_2", "somebody was faster");
    assert_eq!(github.granted(), [7, 7]);
    let signer = format!("Bearer signer for {KEY_VAULT_SCOPE}");
    assert!(github.signers().iter().all(|signed| *signed == signer));
}

#[tokio::test]
async fn a_token_that_is_about_to_end_is_replaced() {
    let (address, _) = serve(Duration::from_secs(60)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    for expected in ["ghs_1", "ghs_2"] {
        let token = apps.token(&app, "acme-labs").await;
        assert_eq!(token.expect("a token"), expected);
    }
}

#[tokio::test]
async fn an_account_without_the_app_is_named() {
    let (address, _) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    let error = apps.token(&app, "acme").await.expect_err("not installed");
    assert!(error.to_string().contains("'acme'"), "{error}");
}

#[tokio::test]
async fn a_credential_with_a_list_is_for_its_accounts_only() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app(&format!("{address}/keys/app"));
    for (named, account) in [
        (Some("ACME-LABS"), "acme-labs"),
        // the app is installed there, but the credential is not for it
        (Some("zeta-org"), "acme"),
        (Some("someone"), "acme"),
        (None, "acme"),
    ] {
        let found = apps.account_for(&app, named).await;
        assert_eq!(found.expect("an account"), account, "{named:?}");
    }
    let known = apps.known_account(&app, "zeta-org").await;
    assert_eq!(known.expect("no failure"), None);
    let covered = apps.covered(&app).await.expect("its accounts");
    assert_eq!(covered.accounts, ["acme", "acme-labs"]);
    assert_eq!(covered.default.as_deref(), Some("acme"));
    assert_eq!(github.pages(), 0, "GitHub is not asked");
}

#[tokio::test]
async fn a_credential_for_all_accounts_asks_github_for_them() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    for (named, account) in [
        (Some("ZETA-ORG"), "Zeta-Org"),
        (Some("acme-labs"), "acme-labs"),
        // public repositories of others get the token of the oldest installation that counts
        (Some("someone"), "acme-labs"),
        (Some("paused"), "acme-labs"),
        (Some("an-enterprise"), "acme-labs"),
        (None, "acme-labs"),
    ] {
        let found = apps.account_for(&app, named).await;
        assert_eq!(found.expect("an account"), account, "{named:?}");
    }
    let covered = apps.covered(&app).await.expect("its accounts");
    assert_eq!(covered.accounts, ["acme-labs", "Zeta-Org"]);
    assert_eq!(covered.default.as_deref(), Some("acme-labs"));
    assert_eq!(github.pages(), 3, "every page, once");
    let token = apps.token(&app, "Zeta-Org").await;
    assert_eq!(token.expect("a token"), "ghs_1");
    assert_eq!(github.granted(), [9]);
}

#[tokio::test]
async fn the_first_account_a_credential_names_is_the_default() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &["Zeta-Org"]);
    let unnamed = apps.account_for(&app, None).await;
    assert_eq!(unnamed.expect("an account"), "Zeta-Org");
    let own = apps.account_for(&app, Some("zeta-org")).await;
    assert_eq!(own.expect("an account"), "Zeta-Org");
    assert_eq!(github.pages(), 0, "the credential says it");
    let other = apps.account_for(&app, Some("someone")).await;
    assert_eq!(other.expect("an account"), "Zeta-Org");
    let installed = apps.account_for(&app, Some("ACME-labs")).await;
    assert_eq!(installed.expect("an account"), "acme-labs");
    assert_eq!(github.pages(), 3);
}

/// Without GitHub's list nobody knows whether an account has the app: its request must not get the token of another
/// account, which would fail there or act as somebody else.
#[tokio::test]
async fn a_request_fails_while_github_does_not_list_the_accounts() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    github.is_down.store(true, Ordering::SeqCst);
    let open = app_for_all(&address, &[]);
    for named in [Some("zeta-org"), Some("someone"), None] {
        let failure = apps.account_for(&open, named).await;
        let failure = failure.expect_err("no account");
        assert!(matches!(failure, GithubError::Unlisted(_)), "{failure}");
        assert!(failure.to_string().contains("502"), "{failure}");
    }
    assert!(apps.covered(&open).await.is_err());
    // what the credential names needs no list
    let named = app_for_all(&address, &["acme-labs"]);
    for known in [Some("ACME-LABS"), None] {
        let found = apps.account_for(&named, known).await;
        assert_eq!(found.expect("an account"), "acme-labs", "{known:?}");
    }
    for unknown in ["zeta-org", "someone"] {
        let failure = apps.account_for(&named, Some(unknown)).await;
        assert!(failure.is_err(), "{unknown}");
        assert!(apps.known_account(&named, unknown).await.is_err());
    }
    // a failure is not kept
    github.is_down.store(false, Ordering::SeqCst);
    let found = apps.account_for(&open, Some("zeta-org")).await;
    assert_eq!(found.expect("an account"), "Zeta-Org");
}

#[tokio::test]
async fn installations_are_asked_for_again_after_a_while() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    let new = apps.account_for(&app, Some("new-org")).await;
    assert_eq!(new.expect("an account"), "acme-labs");
    let added = json!({"id": 20, "account": {"login": "New-Org"}, "suspended_at": null});
    github.installations.lock().expect("no panic").push(added);
    let new = apps.account_for(&app, Some("new-org")).await;
    assert_eq!(new.expect("an account"), "acme-labs", "not yet");
    assert_eq!(github.pages(), 3);

    let slot = {
        let listed = apps.listed.lock().expect("no panic");
        Arc::clone(&listed[&app])
    };
    let long_ago = Instant::now().checked_sub(INSTALLATIONS_KEPT);
    {
        let mut listing = slot.lock().expect("no panic");
        let kept = listing.kept.as_mut().expect("a list");
        kept.1 = long_ago.expect("the machine runs longer");
    }
    let new = apps.account_for(&app, Some("new-org")).await;
    assert_eq!(new.expect("an account"), "New-Org");
    assert_eq!(github.pages(), 3 + 4);
}

#[tokio::test]
async fn an_app_without_an_installation_has_no_account() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    github.installations.lock().expect("no panic").truncate(3);
    let found = apps.account_for(&app, Some("zeta-org")).await;
    assert_eq!(found.expect("an account"), "Zeta-Org");
    github.installations.lock().expect("no panic").remove(0);
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    for named in [Some("zeta-org"), None] {
        let failure = apps.account_for(&app, named).await;
        let failure = failure.expect_err("no account");
        assert!(matches!(failure, GithubError::NoAccount), "{failure}");
    }
    assert_eq!(
        apps.check(&app).await,
        Err(GithubError::NoAccount.to_string())
    );
    // the tool says that there is none, and whom the credential names in vain
    let covered = apps.covered(&app).await.expect("no failure");
    assert_eq!((covered.accounts.len(), covered.default), (0, None));
    let named = app_for_all(&address, &["acme"]);
    let covered = apps.covered(&named).await.expect("no failure");
    assert_eq!(covered.accounts.len(), 0);
    assert_eq!(covered.default.as_deref(), Some("acme"));
}

/// GitHub may take as long as a sandbox waits for the hook. Whoever waits meanwhile must not try in turn.
#[tokio::test]
async fn those_who_wait_for_the_list_share_one_answer() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    *github.slowness.lock().expect("no panic") = Duration::from_millis(100);
    github.is_down.store(true, Ordering::SeqCst);
    let asking = (0..5).map(|_| apps.account_for(&app, Some("zeta-org")));
    let answers = join_all(asking).await;
    assert!(answers.iter().all(Result::is_err), "{answers:?}");
    assert_eq!(github.pages(), 1, "one question for all");
    // the failure is kept for nobody who comes later
    assert!(apps.account_for(&app, None).await.is_err());
    assert_eq!(github.pages(), 2);

    github.is_down.store(false, Ordering::SeqCst);
    let asking = (0..5).map(|_| apps.account_for(&app, Some("zeta-org")));
    for answer in join_all(asking).await {
        assert_eq!(answer.expect("an account"), "Zeta-Org");
    }
    assert_eq!(github.pages(), 2 + 3);
}

#[tokio::test]
async fn a_list_without_an_end_is_refused() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    github.is_endless.store(true, Ordering::SeqCst);
    let failure = apps.account_for(&app_for_all(&address, &[]), None).await;
    let failure = failure.expect_err("no account").to_string();
    assert!(
        failure.contains("more than 2000 installations"),
        "{failure}"
    );
    assert_eq!(github.pages(), MAX_PAGES);
}

#[tokio::test]
async fn a_check_says_what_github_lists_and_which_tokens_it_got() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let checked = |installed, tokens: &[&str]| {
        Ok(Checked {
            installed,
            tokens: tokens.iter().map(|name| (*name).to_owned()).collect(),
        })
    };
    // one token shows that GitHub gives the app tokens: the default account's
    let open = app_for_all(&address, &[]);
    assert_eq!(apps.check(&open).await, checked(Some(2), &["acme-labs"]));
    assert_eq!(github.granted(), [7]);
    let named = app_for_all(&address, &["Zeta-Org"]);
    assert_eq!(apps.check(&named).await, checked(Some(2), &["Zeta-Org"]));
    assert_eq!(github.granted(), [7, 9]);
    let both = app_for_all(&address, &["acme", "Zeta-Org"]);
    assert_eq!(
        apps.check(&both).await,
        Err("acme: the app is not installed for the account 'acme'".to_owned())
    );

    let listed = GithubApp {
        accounts: vec!["acme-labs".into()],
        ..app(&format!("{address}/keys/app"))
    };
    assert_eq!(apps.check(&listed).await, checked(None, &["acme-labs"]));
    let failure = apps.check(&app(&format!("{address}/keys/app"))).await;
    assert_eq!(
        failure,
        Err("acme: the app is not installed for the account 'acme'".to_owned())
    );
    let asked = github.pages();
    assert_eq!(asked, 3 * 3, "a check asks anew, and only for all accounts");

    github.is_down.store(true, Ordering::SeqCst);
    let failure = apps.check(&named).await;
    let failure = failure.expect_err("no list");
    assert!(failure.contains("does not say which accounts"), "{failure}");
}

/// Waits until the fake has been asked for this many pages. What happens after it is in the order of events, not
/// of the clock: the fake answers on this thread, so nothing arrives before the next `await`.
async fn pages_asked(github: &fake::Github, pages: usize) {
    for _ in 0..2000 {
        if github.pages() >= pages {
            return;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    panic!("the fake was not asked for {pages} pages");
}

/// A sandbox gives up on the hook before a slow GitHub has answered. The question goes on without those who asked,
/// so that the next ones find its answer.
#[tokio::test]
async fn a_list_arrives_although_everybody_stopped_waiting() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    *github.slowness.lock().expect("no panic") = Duration::from_millis(100);
    // whoever stops waiting drops what it waited with
    let leaves = || {
        let asking = apps.account_for(&app, Some("zeta-org"));
        assert!(asking.now_or_never().is_none(), "no answer yet");
    };
    leaves();
    pages_asked(&github, 1).await;
    assert!(github.pages() < 3, "GitHub is still asked");
    for _ in 0..5 {
        leaves();
    }
    let slot = apps.list_slot(&app);
    let is_kept = || slot.lock().expect("no panic").kept.is_some();
    for _ in 0..2000 {
        if is_kept() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(is_kept(), "nobody gave the question up");
    assert_eq!(github.pages(), 3, "one question");
    let late = apps.account_for(&app, Some("zeta-org")).now_or_never();
    assert_eq!(late.expect("at once").expect("an account"), "Zeta-Org");
    assert_eq!(github.pages(), 3, "the list was kept");
}

#[tokio::test]
async fn a_question_github_never_answers_ends_at_its_deadline() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let mut apps = GithubApps::with_api(Arc::new(Identities), &address);
    // before a single request gives up
    let deadline = TIMEOUT / 2;
    apps.listing_deadline = deadline;
    let app = app_for_all(&address, &[]);
    *github.slowness.lock().expect("no panic") = Duration::from_secs(3600);
    let leaving = apps.account_for(&app, None).now_or_never();
    assert!(leaving.is_none(), "the first one leaves");
    pages_asked(&github, 1).await;
    // from here on nothing but the deadline is waited for, so the clock can be moved by hand; while requests are
    // on their way, a stopped clock would run ahead of them
    tokio::time::pause();
    let staying = (0..5).map(|_| apps.account_for(&app, Some("zeta-org")));
    let (answers, ()) = tokio::join!(join_all(staying), tokio::time::advance(deadline));
    tokio::time::resume();
    for answer in answers {
        let failure = answer.expect_err("no list").to_string();
        assert!(failure.ends_with("no answer within 5 seconds"), "{failure}");
    }
    assert_eq!(github.pages(), 1, "one question for all");
    // the failure is kept for nobody: the next one asks again
    *github.slowness.lock().expect("no panic") = Duration::ZERO;
    let next = apps.account_for(&app, Some("zeta-org")).await;
    assert_eq!(next.expect("an account"), "Zeta-Org");
    assert_eq!(github.pages(), 1 + 3);
}

/// A check waits for a question that was asked before it, for its own and for tokens. Together that may take
/// longer than the admin's request lasts, so the check ends before that and says so.
#[tokio::test]
async fn a_check_that_takes_too_long_says_so() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let mut apps = GithubApps::with_api(Arc::new(Identities), &address);
    // before a single request gives up
    let deadline = TIMEOUT / 2;
    apps.check_deadline = deadline;
    let app = app_for_all(&address, &[]);
    *github.slowness.lock().expect("no panic") = Duration::from_secs(3600);
    let check = apps.check(&app);
    tokio::pin!(check);
    assert!((&mut check).now_or_never().is_none(), "GitHub is asked");
    pages_asked(&github, 1).await;
    tokio::time::pause();
    let (checked, ()) = tokio::join!(check, tokio::time::advance(deadline));
    tokio::time::resume();
    let failure = checked.expect_err("too late");
    assert!(
        failure.starts_with("the check did not finish within 5 seconds: "),
        "{failure}"
    );
    assert_eq!(github.pages(), 1);
}

/// A check asks GitHub anew, which may take long. Nobody who has a list waits for that.
#[tokio::test]
async fn a_check_holds_up_nobody_who_has_a_list() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    let known = apps.account_for(&app, Some("zeta-org")).await;
    assert_eq!(known.expect("an account"), "Zeta-Org");
    let added = json!({"id": 20, "account": {"login": "New-Org"}, "suspended_at": null});
    github.installations.lock().expect("no panic").push(added);
    *github.slowness.lock().expect("no panic") = Duration::from_millis(100);
    let reading = async {
        pages_asked(&github, 3 + 1).await;
        assert!(github.pages() < 3 + 4, "the check still asks");
        apps.account_for(&app, Some("zeta-org")).now_or_never()
    };
    // two checks at once: the second one's list has to be from after its start, so it asks again
    let (first, second, read) = tokio::join!(apps.check(&app), apps.check(&app), reading);
    assert_eq!(read.expect("at once").expect("an account"), "Zeta-Org");
    for checked in [first, second] {
        assert_eq!(checked.expect("it works").installed, Some(3));
    }
    assert_eq!(github.pages(), 3 + 4 + 4);
}

/// What the admin sees after a check is what the agents of this pod get from then on.
#[tokio::test]
async fn a_check_brings_the_new_list_to_everybody() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::with_api(Arc::new(Identities), &address);
    let app = app_for_all(&address, &[]);
    let new = apps.account_for(&app, Some("new-org")).await;
    assert_eq!(new.expect("an account"), "acme-labs");
    let added = json!({"id": 20, "account": {"login": "New-Org"}, "suspended_at": null});
    github.installations.lock().expect("no panic").push(added);
    let checked = apps.check(&app).await.expect("it works");
    assert_eq!(checked.installed, Some(3));
    let new = apps.account_for(&app, Some("new-org")).await;
    assert_eq!(new.expect("an account"), "New-Org");
    assert_eq!(github.pages(), 3 + 4, "the check asked, nobody else");
}

/// A stand-in takes the place of every vault, whatever the credential names.
#[tokio::test]
async fn a_stand_in_signs_for_every_vault() {
    let (address, github) = serve(Duration::from_secs(3600)).await;
    let apps = GithubApps::new(Arc::new(Identities)).with_stand_in(&address);
    let app = app("https://example.vault.azure.net/keys/app");
    let token = apps.token(&app, "acme-labs").await;
    assert_eq!(token.expect("a token"), "ghs_1");
    assert_eq!(github.granted(), [7]);
}

#[test]
fn a_key_signs_with_its_current_or_a_given_version() {
    for (key, url) in [
        ("https://v/keys/a", "https://v/keys/a//sign"),
        ("https://v/keys/a/", "https://v/keys/a//sign"),
        ("https://v/keys/a/1", "https://v/keys/a/1/sign"),
    ] {
        assert_eq!(sign_url(key), url);
    }
}

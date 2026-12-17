//! The Azure provider and the shell against a real sandbox group.
//!
//! `cargo test -p switchboard-sandbox --test azure -- --ignored`, signed in with the Azure CLI as someone who holds
//! "Container Apps SandboxGroup Data Owner" on the group. `SANDBOX_GROUP` (resource ID) and `SANDBOX_REGION` come
//! from the environment or from the repository's `.env`.

mod support;

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use switchboard_core::{
    azure::{TokenError, TokenSource},
    id::random_token,
    sandbox::{EgressHook, NetworkPolicy, SandboxError, SandboxProvider, SandboxSpec},
};
use switchboard_sandbox::{
    aca::{AcaConfig, AcaSandboxes},
    shell::Shell,
};
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

/// The token of whoever is signed in to the Azure CLI; a test ends long before it expires.
struct AzureCli {
    subscription: String,
    token: OnceCell<String>,
}

#[async_trait]
impl TokenSource for AzureCli {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        let fetch = || async {
            let output = tokio::process::Command::new("az")
                .args([
                    "account",
                    "get-access-token",
                    "--query",
                    "accessToken",
                    "--output",
                    "tsv",
                ])
                .args(["--subscription", &self.subscription, "--scope", scope])
                .output()
                .await
                .map_err(|error| TokenError(error.to_string()))?;
            if !output.status.success() {
                return Err(TokenError(
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                ));
            }
            Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
        };
        self.token.get_or_try_init(fetch).await.cloned()
    }
}

fn setting(name: &str) -> String {
    if let Ok(value) = std::env::var(name) {
        return value;
    }
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../.env");
    std::fs::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == name)
        .map(|(_, value)| value.trim().trim_matches('"').to_owned())
        .unwrap_or_else(|| panic!("{name} is neither in the environment nor in .env"))
}

/// Runs a test with a provider of its own and deletes every sandbox it created, also when it fails.
async fn with_provider<F, T>(suspend_after: Duration, test: F)
where
    F: FnOnce(Arc<AcaSandboxes>) -> T,
    T: Future<Output = ()> + Send + 'static,
{
    let group = setting("SANDBOX_GROUP");
    let subscription = group.split('/').nth(2).expect("a resource ID").to_owned();
    let config = AcaConfig {
        owner: format!("test-{}", random_token(12)),
        suspend_after,
        delete_after: Duration::from_secs(60 * 60),
        ..AcaConfig::new(group, setting("SANDBOX_REGION"))
    };
    let tokens = AzureCli {
        subscription,
        token: OnceCell::new(),
    };
    let provider = Arc::new(AcaSandboxes::new(config, Arc::new(tokens)).expect("a valid setup"));
    let result = tokio::spawn(test(provider.clone())).await;
    for sandbox in provider.list().await.expect("the sandboxes of this test") {
        provider
            .delete(&sandbox.id)
            .await
            .expect("a deleted sandbox");
    }
    if let Err(error) = result {
        std::panic::resume_unwind(error.into_panic());
    }
}

const QUARTER: Duration = Duration::from_secs(15 * 60);

#[tokio::test]
#[ignore = "creates sandboxes in Azure"]
async fn the_provider_keeps_its_contract() {
    with_provider(QUARTER, |provider| async move {
        let id = provider
            .create(&support::spec("sesn_azure"))
            .await
            .expect("a sandbox");
        support::check_provider(&*provider, &id, "sesn_azure").await;

        // Every call wakes a sandbox that was suspended meanwhile
        provider.suspend(&id).await.expect("a suspended sandbox");
        let kept = provider.read_file(&id, "/root/kept", 100).await;
        assert_eq!(kept, Ok(b"kept\n".to_vec()));

        support::check_gone(&*provider, &id).await;
    })
    .await;
}

#[tokio::test]
#[ignore = "creates sandboxes in Azure"]
async fn the_shell_runs_commands() {
    with_provider(QUARTER, |provider| async move {
        let id = provider
            .create(&support::spec("sesn_shell"))
            .await
            .expect("a sandbox");
        support::check_shell(&*provider, &id).await;
        support::check_flaky_provider(&*provider, &id).await;
    })
    .await;
}

/// Longer than Azure lets a call take, and longer than the sandbox may be idle.
#[tokio::test]
#[ignore = "creates sandboxes in Azure"]
async fn a_long_command_outlives_calls_and_idle_time() {
    with_provider(Duration::from_secs(60), |provider| async move {
        let id = provider
            .create(&support::spec("sesn_long"))
            .await
            .expect("a sandbox");
        let started = Instant::now();
        let output = Shell::new(&*provider, &id, 1000)
            .run(
                "long",
                "sleep 150; echo done",
                QUARTER,
                &CancellationToken::new(),
            )
            .await
            .expect("the command ends");
        assert_eq!(
            (output.exit_code, output.output.as_str()),
            (Some(0), "done\n")
        );
        let took = started.elapsed();
        assert!((150..160).contains(&took.as_secs()), "{took:?}");
    })
    .await;
}

/// Another pod, or Azure itself, may suspend the sandbox under a running command.
#[tokio::test]
#[ignore = "creates sandboxes in Azure"]
async fn a_command_survives_suspending() {
    with_provider(QUARTER, |provider| async move {
        let id = provider
            .create(&support::spec("sesn_suspended"))
            .await
            .expect("a sandbox");
        let shell = Shell::new(&*provider, &id, 1000);
        let cancel = CancellationToken::new();
        let (output, ()) = tokio::join!(
            shell.run("suspended", "sleep 8; echo done", QUARTER, &cancel),
            async {
                tokio::time::sleep(Duration::from_secs(3)).await;
                provider.suspend(&id).await.expect("a suspended sandbox");
            }
        );
        let output = output.expect("the command ends");
        assert_eq!(
            (output.exit_code, output.output.as_str()),
            (Some(0), "done\n")
        );
    })
    .await;
}

fn hook(hosts: &[&str]) -> EgressHook {
    EgressHook {
        // Reserved for names that never exist: nothing answers there
        url: "https://switchboard.invalid/hooks/egress".to_owned(),
        token: random_token(24),
        hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
    }
}

/// The status of a request from inside the sandbox.
async fn status(provider: &AcaSandboxes, id: &str, url: &str) -> String {
    let command = format!("curl -sS -o /dev/null -m 20 -w '%{{http_code}}' {url} 2>&1");
    let output = provider.exec(id, &command, Duration::from_secs(30)).await;
    output.expect("an answer of curl").stdout
}

#[tokio::test]
#[ignore = "creates sandboxes in Azure"]
async fn a_limited_sandbox_reaches_only_its_hosts() {
    with_provider(QUARTER, |provider| async move {
        let spec = SandboxSpec {
            network: NetworkPolicy::Limited {
                hosts: ["*.wikipedia.org", "api.github.com", "example.com"]
                    .map(str::to_owned)
                    .to_vec(),
            },
            hook: Some(hook(&["example.com", "example.org"])),
            ..support::spec("sesn_limited")
        };
        let id = provider.create(&spec).await.expect("a sandbox");
        for (url, reachable) in [
            ("https://api.github.com", true),
            ("https://en.wikipedia.org/wiki/Main_Page", true),
            ("https://en.m.wikipedia.org/wiki/Main_Page", true),
            // `*.` means below the domain, not the domain
            ("https://wikipedia.org", false),
            ("https://www.iana.org", false),
            ("http://en.wikipedia.org", false),
            // The hook does not answer
            ("https://example.com", false),
            // A credential does not open its host
            ("https://example.org", false),
        ] {
            let status = status(&provider, &id, url).await;
            assert_eq!(status != "403", reachable, "{url}: {status}");
        }
        let tcp = "timeout 10 bash -c 'echo >/dev/tcp/1.1.1.1/443' 2>/dev/null";
        let output = provider.exec(&id, tcp, Duration::from_secs(20)).await;
        assert_eq!(
            output.expect("an answer").exit_code,
            0,
            "connections end at the proxy"
        );
        assert_eq!(status(&provider, &id, "-k https://1.1.1.1").await, "403");
    })
    .await;
}

#[tokio::test]
#[ignore = "creates sandboxes in Azure"]
async fn an_unrestricted_sandbox_is_hooked_for_its_credentials() {
    with_provider(QUARTER, |provider| async move {
        let spec = SandboxSpec {
            hook: Some(hook(&["example.com"])),
            ..support::spec("sesn_unrestricted")
        };
        let id = provider.create(&spec).await.expect("a sandbox");
        assert_eq!(status(&provider, &id, "https://example.com").await, "403");
        assert_eq!(status(&provider, &id, "https://www.iana.org").await, "200");
    })
    .await;
}

#[tokio::test]
#[ignore = "needs a sandbox group in Azure"]
async fn an_unknown_sandbox_is_gone() {
    with_provider(QUARTER, |provider| async move {
        let id = "00000000-0000-0000-0000-000000000000";
        assert_eq!(provider.ensure_running(id).await, Err(SandboxError::Gone));
        assert_eq!(provider.delete(id).await, Ok(()));
    })
    .await;
}

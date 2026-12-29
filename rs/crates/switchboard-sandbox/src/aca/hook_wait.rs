//! The wait for the egress hook of a new sandbox.
//!
//! Azure calls a sandbox running before its network carries anything: for some seconds after the start, up to half a
//! minute, what the sandbox sends through the virtual network gets no answer. A request to a plain host waits for
//! that long and passes. A request to a credential's host needs the hook first; the proxy gives the hook up after
//! its timeout and refuses the request. So a new sandbox asks one of these hosts until the proxy lets a request
//! through, before anybody works in it.

use std::time::Duration;

use switchboard_core::sandbox::{EgressHook, NetworkPolicy};

use super::policy::hooked_hosts;
use crate::command::quote;

/// The command ends with this when the hook answered.
pub(super) const ANSWERED: i32 = 0;
/// The command ends with this when the sandbox has no `curl`: nothing can ask, and nothing waits.
pub(super) const NO_CURL: i32 = 2;

/// How long one request may take. Shorter than the proxy waits for the hook, so that a request which is stuck
/// behind a hook that does not answer makes room for the next one.
const ATTEMPT_SECONDS: u64 = 4;

/// A host whose requests pass the hook, by its name: a request cannot go to a pattern.
pub(super) fn hooked_host<'a>(
    network: &'a NetworkPolicy,
    hook: Option<&'a EgressHook>,
) -> Option<&'a str> {
    hooked_hosts(network, hook)
        .into_iter()
        .find(|host| !host.starts_with("*."))
}

/// Asks the host for its headers until an answer comes that is not the proxy's refusal, for `wait` at most. The
/// request carries no credential and no placeholder. The proxy marks its refusals with `x-deny-reason`; without the
/// hook it has nothing else to say, so every other answer is the host's.
pub(super) fn wait_command(host: &str, wait: Duration) -> String {
    let url = quote(&format!("https://{host}/"));
    format!(
        r#"command -v curl >/dev/null || exit {NO_CURL}
end=$((SECONDS + {wait}))
while [ "$SECONDS" -lt "$end" ]; do
  answer=$(curl -s -I -m {ATTEMPT_SECONDS} {url} 2>/dev/null)
  if [ -n "$answer" ] && ! grep -qi '^x-deny-reason:' <<<"$answer"; then exit {ANSWERED}; fi
  sleep 1
done
exit 1"#,
        wait = wait.as_secs()
    )
}

#[cfg(test)]
mod tests {
    use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf, process::Command};

    use switchboard_core::id::random_token;

    use super::*;

    fn hook(hosts: &[&str]) -> EgressHook {
        EgressHook {
            url: "https://switchboard.example.com/hooks/egress".into(),
            token: "token".into(),
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        }
    }

    fn limited(hosts: &[&str]) -> NetworkPolicy {
        NetworkPolicy::Limited {
            hosts: hosts.iter().map(|host| (*host).to_owned()).collect(),
        }
    }

    #[test]
    fn the_host_is_one_the_hook_stands_before() {
        let credentials = hook(&["*.example.org", "api.example.com", "example.net"]);
        for (network, expected) in [
            (NetworkPolicy::Unrestricted, Some("api.example.com")),
            (limited(&["*.example.com"]), Some("api.example.com")),
            (
                limited(&["example.net", "other.example"]),
                Some("example.net"),
            ),
            // a pattern covers the host, and the narrower of both is asked
            (limited(&["a.example.org"]), Some("a.example.org")),
            // a credential does not open its host
            (limited(&["other.example"]), None),
        ] {
            let host = hooked_host(&network, Some(&credentials));
            assert_eq!(host, expected, "{network:?}");
        }
    }

    #[test]
    fn nothing_is_asked_without_a_host_by_name() {
        let patterns = hook(&["*.example.org"]);
        for (network, hook) in [
            (NetworkPolicy::Unrestricted, None),
            (limited(&["api.example.com"]), None),
            (NetworkPolicy::Unrestricted, Some(&patterns)),
            (limited(&["*.example.org"]), Some(&patterns)),
        ] {
            assert_eq!(hooked_host(&network, hook), None, "{network:?}");
        }
    }

    /// A directory with a `curl` that gives one prepared answer after the other, then nothing.
    struct Stand {
        directory: PathBuf,
    }

    impl Stand {
        fn new(answers: &[&str]) -> Self {
            let directory = std::env::temp_dir().join(format!("hook-wait-{}", random_token(12)));
            fs::create_dir(&directory).expect("a new directory");
            for (index, answer) in answers.iter().enumerate() {
                fs::write(directory.join(format!("answer-{}", index + 1)), answer)
                    .expect("an answer");
            }
            let curl = directory.join("curl");
            let script = "#!/bin/sh\nhere=$(dirname \"$0\")\necho \"$*\" >>\"$here/calls\"\n\
                          cat \"$here/answer-$(wc -l <\"$here/calls\" | tr -d ' ')\" 2>/dev/null\n";
            fs::write(&curl, script).expect("the stand-in for curl");
            fs::set_permissions(&curl, fs::Permissions::from_mode(0o755)).expect("a program");
            Self { directory }
        }

        /// How the command ended, and what `curl` was called with.
        fn run(&self, command: &str, path: &str) -> (Option<i32>, Vec<String>) {
            let status = Command::new("/bin/bash")
                .args(["-c", command])
                .env("PATH", path)
                .status()
                .expect("bash runs");
            let calls = fs::read_to_string(self.directory.join("calls")).unwrap_or_default();
            (status.code(), calls.lines().map(str::to_owned).collect())
        }

        fn path(&self) -> String {
            format!("{}:/usr/bin:/bin", self.directory.display())
        }
    }

    impl Drop for Stand {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    const REFUSED: &str =
        "HTTP/2 403 \r\nserver: Kestrel\r\nX-Deny-Reason: api.example.com:HEAD\r\n\r\n";

    #[test]
    fn the_wait_ends_with_the_first_answer_of_the_host() {
        // the first request gets no answer, the second one the proxy's refusal, the third one the host's
        let stand = Stand::new(&["", REFUSED, "HTTP/2 403 \r\nserver: example\r\n\r\n"]);
        let command = wait_command("api.example.com", Duration::from_secs(30));
        let (exit_code, calls) = stand.run(&command, &stand.path());
        assert_eq!(exit_code, Some(ANSWERED));
        assert_eq!(calls, ["-s -I -m 4 https://api.example.com/"; 3]);
    }

    #[test]
    fn the_wait_ends_when_its_time_is_over() {
        let stand = Stand::new(&[REFUSED, REFUSED, REFUSED, REFUSED]);
        let command = wait_command("api.example.com", Duration::from_secs(2));
        let (exit_code, calls) = stand.run(&command, &stand.path());
        assert_eq!(exit_code, Some(1));
        assert!((1..=3).contains(&calls.len()), "{calls:?}");
    }

    #[test]
    fn nothing_waits_without_curl() {
        let stand = Stand::new(&[]);
        let command = wait_command("api.example.com", Duration::from_secs(30));
        let nowhere = stand.directory.join("empty");
        let (exit_code, calls) = stand.run(&command, &nowhere.display().to_string());
        assert_eq!(exit_code, Some(NO_CURL));
        assert!(calls.is_empty());
    }
}

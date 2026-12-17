//! The hosts the bot's token may go to. Their addresses come with activities, so they are never just trusted.

use url::Url;

const SERVICE_HOSTS: [&str; 4] = [
    "botframework.com",
    "smba.trafficmanager.net",
    "teams.microsoft.com",
    "teams.microsoft.us",
];
const ATTACHMENT_HOSTS: [&str; 3] = [
    "smba.trafficmanager.net",
    "botframework.com",
    "asm.skype.com",
];

#[derive(Debug, Clone, Default)]
pub struct Hosts {
    /// A stand-in for Teams in tests, over plain HTTP.
    test_host: Option<String>,
}

impl Hosts {
    #[cfg(test)]
    pub fn with_test_host(host: &str) -> Self {
        Self {
            test_host: Some(host.to_owned()),
        }
    }

    /// Where messages are posted.
    pub fn services(&self, url: &Url) -> bool {
        self.allowed(url, &SERVICE_HOSTS)
    }

    /// Where attachments of messages are read.
    pub fn attachments(&self, url: &Url) -> bool {
        self.allowed(url, &ATTACHMENT_HOSTS)
    }

    fn allowed(&self, url: &Url, hosts: &[&str]) -> bool {
        let Some(host) = url.host_str() else {
            return false;
        };
        if self.test_host.as_deref() == Some(host) {
            return true;
        }
        let known = hosts.iter().any(|known| {
            host.strip_suffix(known)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        });
        known && url.scheme() == "https" && url.username().is_empty() && url.password().is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_microsofts_hosts_get_the_bots_token() {
        let hosts = Hosts::default();
        let service = |url: &str| hosts.services(&Url::parse(url).expect("a URL"));
        assert!(service("https://smba.trafficmanager.net/emea/"));
        assert!(service("https://europe.botframework.com"));
        assert!(!service("http://smba.trafficmanager.net/emea/"));
        assert!(!service("https://smba.trafficmanager.net.example.com/"));
        assert!(!service("https://evilbotframework.com/"));
        assert!(!service("https://user@smba.trafficmanager.net/"));
        assert!(!service("https://localhost/"));
        assert!(!hosts.attachments(&Url::parse("https://teams.microsoft.com/x").expect("a URL")));
    }
}

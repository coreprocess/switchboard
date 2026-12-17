//! The programs people sign in for. They run on the person's computer and have no secret.

use serde::{Deserialize, Serialize};
use switchboard_core::text::clip;
use url::{Host, Url};

use super::{OauthError, OauthResult};

/// What a client's ID is sealed as.
pub const KIND: &str = "client";
const MAX_REDIRECT_URIS: usize = 10;
const MAX_URI_BYTES: usize = 500;
const MAX_NAME_CHARS: usize = 100;

/// What a client says of itself (RFC 7591); what it leaves out or asks for beyond this is answered with what it gets.
#[derive(Debug, Deserialize)]
pub struct Registration {
    redirect_uris: Vec<String>,
    client_name: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Client {
    pub redirect_uris: Vec<String>,
    pub name: Option<String>,
}

impl Client {
    pub fn register(registration: Registration) -> OauthResult<Self> {
        let uris = registration.redirect_uris;
        let is_valid = (1..=MAX_REDIRECT_URIS).contains(&uris.len())
            && uris
                .iter()
                .all(|uri| uri.len() <= MAX_URI_BYTES && local(uri).is_some());
        if !is_valid {
            return Err(OauthError::new(
                "invalid_redirect_uri",
                "redirect_uris: 1 to 10 addresses of this computer, such as http://localhost:4000/callback",
            ));
        }
        Ok(Self {
            redirect_uris: uris,
            name: registration
                .client_name
                .map(|name| clip(name.trim(), MAX_NAME_CHARS))
                .filter(|name| !name.is_empty()),
        })
    }

    /// Any port fits: a program learns its port only when it starts to listen (RFC 8252, 7.3).
    pub fn may_return_to(&self, uri: &str) -> bool {
        let Some(wanted) = local(uri) else {
            return false;
        };
        self.redirect_uris.iter().any(|known| {
            local(known).is_some_and(|known| {
                known.host() == wanted.host()
                    && known.path() == wanted.path()
                    && known.query() == wanted.query()
            })
        })
    }
}

/// An address on the person's own computer, where nobody else receives the code.
fn local(uri: &str) -> Option<Url> {
    let url = Url::parse(uri).ok()?;
    let is_local = match url.host()? {
        Host::Domain(name) => name == "localhost",
        Host::Ipv4(address) => address.is_loopback(),
        Host::Ipv6(address) => address.is_loopback(),
    };
    let is_plain = url.scheme() == "http"
        && url.username().is_empty()
        && url.password().is_none()
        && url.fragment().is_none();
    (is_local && is_plain).then_some(url)
}

/// Host and port, for the person to see.
pub fn host(uri: &str) -> String {
    local(uri).map_or_else(String::new, |url| {
        url[url::Position::BeforeHost..url::Position::AfterPort].to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn register(uris: &[&str]) -> OauthResult<Client> {
        Client::register(Registration {
            redirect_uris: uris.iter().map(|&uri| uri.to_owned()).collect(),
            client_name: Some(" Claude Code ".to_owned()),
        })
    }

    #[test]
    fn codes_go_only_to_this_computer() {
        for bad in [
            "https://example.com/callback",
            "http://example.com/callback",
            "http://localhost.example.com/callback",
            "http://localhost@example.com/callback",
            "http://someone@localhost/callback",
            "http://localhost/callback#part",
            "https://localhost/callback",
            "app://callback",
            "javascript:alert(1)",
            "callback",
        ] {
            assert!(register(&[bad]).is_err(), "{bad}");
            assert!(
                register(&["http://localhost/callback", bad]).is_err(),
                "{bad}"
            );
        }
        assert!(register(&[]).is_err());
        assert!(register(&["http://localhost/callback"; 11]).is_err());
        let client = register(&["http://[::1]:80/x", "http://127.0.0.1/x"]).expect("registered");
        assert_eq!(client.name.as_deref(), Some("Claude Code"));
    }

    #[test]
    fn only_the_port_may_differ() {
        let client = register(&["http://localhost:4000/callback"]).expect("registered");
        for good in [
            "http://localhost:4000/callback",
            "http://localhost:5555/callback",
        ] {
            assert!(client.may_return_to(good), "{good}");
        }
        for bad in [
            "http://127.0.0.1:4000/callback",
            "http://localhost:4000/other",
            "http://localhost:4000/callback?x=1",
            "http://localhost:4000/callback#x",
            "https://example.com/callback",
        ] {
            assert!(!client.may_return_to(bad), "{bad}");
        }
        assert_eq!(host("http://localhost:4000/callback"), "localhost:4000");
        assert_eq!(host("http://[::1]:4000/callback"), "[::1]:4000");
    }
}

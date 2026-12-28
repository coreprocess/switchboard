//! What stays of a failure of an MCP server from one try to the next.

use std::fmt;

use super::ConfigurationGap;

/// Why a server is not available, as far as that stays the same from one try to the next: by it a failure is told
/// from another one. It is made of Switchboard's own words and of numbers of the protocols only. What a server, an
/// authorization server, GitHub or Azure write about a failure is theirs and changes from try to try (trace IDs,
/// times, values): their text is shown with the failure and never decides whether it is shown.
///
/// Written out (`Display`) it is a short word that is kept with agents, so a word here is not changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Unauthorized(Denial),
    Failed(Breakdown),
    /// The server answered with an error of its own. Its code and its message are the server's to choose.
    Refused,
    Unconfigured(ConfigurationGap),
    Cancelled,
}

/// Why a server gets no sign-in that it accepts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Denial {
    /// The server wants a sign-in, and the environment holds no credential for it.
    NoCredential,
    /// The server refuses the credential, also with a fresh token.
    CredentialRefused,
    /// The server denies access (HTTP 403).
    Forbidden,
    /// Nobody has signed in for the credential yet.
    NotSignedIn,
    /// The sign-in is over and brought nothing to renew it with.
    SignInExpired,
    /// The authorization server does not renew the sign-in, and will not do so later either.
    RenewalRefused(TokenRefusal),
    /// The server refuses the token somebody entered.
    TokenRefused,
    /// The configuration of Switchboard does not let the server have tokens of Switchboard's identity.
    IdentityNotAllowed,
    /// Azure gives no token of Switchboard's identity.
    IdentityWithoutToken,
    /// The server refuses Switchboard's identity.
    IdentityRefused,
    Github(GithubFailure),
}

/// Why a GitHub App gives no token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GithubFailure {
    /// Azure gives no token for the Key Vault that signs for the app.
    KeyVaultWithoutToken,
    Signing,
    NotInstalled,
    /// GitHub gives no token for the installation.
    Refused,
    /// GitHub does not say which accounts the app is installed for.
    Unlisted,
    NoAccount,
}

/// Why a server did not do what it was asked, apart from access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Breakdown {
    /// No answer came from the server.
    Transport(Transport),
    /// The server answered with an HTTP status that is neither a success nor about access.
    Status(u16),
    /// The connection ended before the answer.
    NoAnswer,
    AnswerTooLarge,
    /// The answer is not what the protocol says, or the list of tools in it is not.
    AnswerUnreadable,
    /// The server forgot its session again and again.
    SessionLost,
    /// The configuration Switchboard keeps for the server is not JSON.
    StoredConfiguration,
    /// The sign-in could not be renewed for now.
    Renewal(Renewal),
    /// Switchboard itself failed: its database or one of its tasks.
    Internal,
}

/// How a request ended that brought no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Unreachable,
    TooSlow,
    Broke,
}

impl Transport {
    /// The same in words for people.
    pub(super) fn words(self) -> &'static str {
        match self {
            Self::Unreachable => "the server cannot be reached",
            Self::TooSlow => "the server took too long to answer",
            Self::Broke => "the connection to the server broke",
        }
    }
}

/// Why an authorization server gave no fresh tokens, where another try may bring them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Renewal {
    Transport(Transport),
    /// It answered with a success that holds no tokens.
    NoTokens,
    Refused(TokenRefusal),
}

/// The error an authorization server answered with: the HTTP status and what `error` says. `error_description`
/// and whatever else the answer holds are free text and stay out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenRefusal {
    pub status: u16,
    pub error: OauthError,
}

/// The values of `error` that RFC 6749 (section 5.2) and RFC 8707 give a token endpoint. Anything else is the
/// authorization server's own word, and counts as one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OauthError {
    InvalidRequest,
    InvalidClient,
    InvalidGrant,
    UnauthorizedClient,
    UnsupportedGrantType,
    InvalidScope,
    InvalidTarget,
    Other,
}

impl OauthError {
    pub(super) fn of(error: &str) -> Self {
        match error {
            "invalid_request" => Self::InvalidRequest,
            "invalid_client" => Self::InvalidClient,
            "invalid_grant" => Self::InvalidGrant,
            "unauthorized_client" => Self::UnauthorizedClient,
            "unsupported_grant_type" => Self::UnsupportedGrantType,
            "invalid_scope" => Self::InvalidScope,
            "invalid_target" => Self::InvalidTarget,
            _ => Self::Other,
        }
    }

    /// Whether another try with the same sign-in cannot help.
    pub(super) fn is_final(self) -> bool {
        matches!(
            self,
            Self::InvalidGrant | Self::InvalidClient | Self::UnauthorizedClient
        )
    }

    fn word(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::InvalidClient => "invalid_client",
            Self::InvalidGrant => "invalid_grant",
            Self::UnauthorizedClient => "unauthorized_client",
            Self::UnsupportedGrantType => "unsupported_grant_type",
            Self::InvalidScope => "invalid_scope",
            Self::InvalidTarget => "invalid_target",
            Self::Other => "other",
        }
    }
}

impl fmt::Display for Cause {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized(denial) => denial.fmt(formatter),
            Self::Failed(breakdown) => breakdown.fmt(formatter),
            Self::Refused => formatter.write_str("refused"),
            Self::Unconfigured(ConfigurationGap::Invalid) => {
                formatter.write_str("configuration-invalid")
            }
            Self::Unconfigured(ConfigurationGap::Required) => {
                formatter.write_str("configuration-required")
            }
            Self::Cancelled => formatter.write_str("cancelled"),
        }
    }
}

impl fmt::Display for Denial {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::NoCredential => "no-credential",
            Self::CredentialRefused => "credential-refused",
            Self::Forbidden => "forbidden",
            Self::NotSignedIn => "not-signed-in",
            Self::SignInExpired => "sign-in-expired",
            Self::RenewalRefused(refusal) => return write!(formatter, "renewal-refused-{refusal}"),
            Self::TokenRefused => "token-refused",
            Self::IdentityNotAllowed => "identity-not-allowed",
            Self::IdentityWithoutToken => "identity-without-token",
            Self::IdentityRefused => "identity-refused",
            Self::Github(GithubFailure::KeyVaultWithoutToken) => "github-key-vault-without-token",
            Self::Github(GithubFailure::Signing) => "github-signing",
            Self::Github(GithubFailure::NotInstalled) => "github-not-installed",
            Self::Github(GithubFailure::Refused) => "github-refused",
            Self::Github(GithubFailure::Unlisted) => "github-unlisted",
            Self::Github(GithubFailure::NoAccount) => "github-no-account",
        })
    }
}

impl fmt::Display for Breakdown {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Transport(transport) => return transport.fmt(formatter),
            Self::Status(status) => return write!(formatter, "status-{status}"),
            Self::NoAnswer => "no-answer",
            Self::AnswerTooLarge => "answer-too-large",
            Self::AnswerUnreadable => "answer-unreadable",
            Self::SessionLost => "session-lost",
            Self::StoredConfiguration => "stored-configuration",
            Self::Renewal(Renewal::Transport(transport)) => {
                return write!(formatter, "renewal-{transport}");
            }
            Self::Renewal(Renewal::NoTokens) => "renewal-no-tokens",
            Self::Renewal(Renewal::Refused(refusal)) => {
                return write!(formatter, "renewal-failed-{refusal}");
            }
            Self::Internal => "internal",
        })
    }
}

impl fmt::Display for Transport {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Unreachable => "unreachable",
            Self::TooSlow => "timeout",
            Self::Broke => "connection-broke",
        })
    }
}

impl fmt::Display for TokenRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}-{}", self.status, self.error.word())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    fn refusal(error: &str) -> TokenRefusal {
        TokenRefusal {
            status: 400,
            error: OauthError::of(error),
        }
    }

    fn each<T, U>(values: Vec<T>, wrap: fn(T) -> U) -> Vec<U> {
        values.into_iter().map(wrap).collect()
    }

    // Every value of each enum, with one example of those that carry a number. Each list goes through a `match`
    // without a wildcard: a value that is added to an enum does not compile until it is named there, right under the
    // list it has to stand in.

    impl Transport {
        fn all() -> Vec<Self> {
            let all = vec![Self::Unreachable, Self::TooSlow, Self::Broke];
            all.iter().for_each(|value| match value {
                Self::Unreachable | Self::TooSlow | Self::Broke => {}
            });
            all
        }
    }

    impl OauthError {
        fn all() -> Vec<Self> {
            let all = vec![
                Self::InvalidRequest,
                Self::InvalidClient,
                Self::InvalidGrant,
                Self::UnauthorizedClient,
                Self::UnsupportedGrantType,
                Self::InvalidScope,
                Self::InvalidTarget,
                Self::Other,
            ];
            all.iter().for_each(|value| match value {
                Self::InvalidRequest
                | Self::InvalidClient
                | Self::InvalidGrant
                | Self::UnauthorizedClient
                | Self::UnsupportedGrantType
                | Self::InvalidScope
                | Self::InvalidTarget
                | Self::Other => {}
            });
            all
        }
    }

    impl TokenRefusal {
        fn all() -> Vec<Self> {
            let with_status = |error| Self { status: 400, error };
            OauthError::all().into_iter().map(with_status).collect()
        }
    }

    impl GithubFailure {
        fn all() -> Vec<Self> {
            let all = vec![
                Self::KeyVaultWithoutToken,
                Self::Signing,
                Self::NotInstalled,
                Self::Refused,
                Self::Unlisted,
                Self::NoAccount,
            ];
            all.iter().for_each(|value| match value {
                Self::KeyVaultWithoutToken
                | Self::Signing
                | Self::NotInstalled
                | Self::Refused
                | Self::Unlisted
                | Self::NoAccount => {}
            });
            all
        }
    }

    impl ConfigurationGap {
        fn all() -> Vec<Self> {
            let all = vec![Self::Invalid, Self::Required];
            all.iter().for_each(|value| match value {
                Self::Invalid | Self::Required => {}
            });
            all
        }
    }

    impl Renewal {
        fn all() -> Vec<Self> {
            let kinds = [
                Self::Transport(Transport::Broke),
                Self::NoTokens,
                Self::Refused(refusal("")),
            ];
            let values = |kind| match kind {
                Self::Transport(_) => each(Transport::all(), Self::Transport),
                Self::Refused(_) => each(TokenRefusal::all(), Self::Refused),
                Self::NoTokens => vec![kind],
            };
            kinds.into_iter().flat_map(values).collect()
        }
    }

    impl Denial {
        fn all() -> Vec<Self> {
            let kinds = [
                Self::NoCredential,
                Self::CredentialRefused,
                Self::Forbidden,
                Self::NotSignedIn,
                Self::SignInExpired,
                Self::RenewalRefused(refusal("")),
                Self::TokenRefused,
                Self::IdentityNotAllowed,
                Self::IdentityWithoutToken,
                Self::IdentityRefused,
                Self::Github(GithubFailure::Signing),
            ];
            let values = |kind| match kind {
                Self::RenewalRefused(_) => each(TokenRefusal::all(), Self::RenewalRefused),
                Self::Github(_) => each(GithubFailure::all(), Self::Github),
                Self::NoCredential
                | Self::CredentialRefused
                | Self::Forbidden
                | Self::NotSignedIn
                | Self::SignInExpired
                | Self::TokenRefused
                | Self::IdentityNotAllowed
                | Self::IdentityWithoutToken
                | Self::IdentityRefused => vec![kind],
            };
            kinds.into_iter().flat_map(values).collect()
        }
    }

    impl Breakdown {
        fn all() -> Vec<Self> {
            let kinds = [
                Self::Transport(Transport::Broke),
                Self::Status(503),
                Self::NoAnswer,
                Self::AnswerTooLarge,
                Self::AnswerUnreadable,
                Self::SessionLost,
                Self::StoredConfiguration,
                Self::Renewal(Renewal::NoTokens),
                Self::Internal,
            ];
            let values = |kind| match kind {
                Self::Transport(_) => each(Transport::all(), Self::Transport),
                Self::Renewal(_) => each(Renewal::all(), Self::Renewal),
                Self::Status(_)
                | Self::NoAnswer
                | Self::AnswerTooLarge
                | Self::AnswerUnreadable
                | Self::SessionLost
                | Self::StoredConfiguration
                | Self::Internal => vec![kind],
            };
            kinds.into_iter().flat_map(values).collect()
        }
    }

    impl Cause {
        fn all() -> Vec<Self> {
            let kinds = [
                Self::Unauthorized(Denial::Forbidden),
                Self::Failed(Breakdown::Internal),
                Self::Refused,
                Self::Unconfigured(ConfigurationGap::Required),
                Self::Cancelled,
            ];
            let values = |kind| match kind {
                Self::Unauthorized(_) => each(Denial::all(), Self::Unauthorized),
                Self::Failed(_) => each(Breakdown::all(), Self::Failed),
                Self::Unconfigured(_) => each(ConfigurationGap::all(), Self::Unconfigured),
                Self::Refused | Self::Cancelled => vec![kind],
            };
            kinds.into_iter().flat_map(values).collect()
        }
    }

    #[test]
    fn every_cause_has_a_short_word_of_its_own() {
        let causes = Cause::all();
        let words: BTreeSet<String> = causes.iter().map(Cause::to_string).collect();
        assert_eq!(words.len(), causes.len(), "{words:?}");
        for word in &words {
            let is_plain = |letter: char| letter.is_ascii_alphanumeric() || "-_".contains(letter);
            assert!(word.len() <= 48 && word.chars().all(is_plain), "{word}");
        }
        // the words are kept with agents: these are what they are
        for (cause, word) in [
            (Cause::Refused, "refused"),
            (
                Cause::Unconfigured(ConfigurationGap::Required),
                "configuration-required",
            ),
            (Cause::Failed(Breakdown::Status(503)), "status-503"),
            (
                Cause::Failed(Breakdown::Transport(Transport::Unreachable)),
                "unreachable",
            ),
            (
                Cause::Failed(Breakdown::AnswerUnreadable),
                "answer-unreadable",
            ),
            (Cause::Unauthorized(Denial::Forbidden), "forbidden"),
            (
                Cause::Unauthorized(Denial::RenewalRefused(refusal("invalid_grant"))),
                "renewal-refused-400-invalid_grant",
            ),
        ] {
            assert_eq!(cause.to_string(), word);
        }
    }

    #[test]
    fn what_an_authorization_server_writes_is_no_part_of_a_cause() {
        // a known code is told from another one
        assert_ne!(refusal("invalid_grant"), refusal("invalid_client"));
        // a word of the server's own is one like any other, whatever it holds
        let own = refusal("AADSTS700082 Trace ID 0f6d Timestamp 2026-01-01 00:00:00Z");
        assert_eq!(own, refusal("something-else"));
        assert_eq!(own, refusal(""));
        assert_eq!(own.to_string(), "400-other");
        // nothing but the exact code counts
        assert_eq!(refusal("invalid_grant "), own);
        assert_eq!(refusal("INVALID_GRANT"), own);
    }
}

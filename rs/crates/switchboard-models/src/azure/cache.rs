//! Tokens are reused until shortly before they expire, and callers that need a new one at the same time share it.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, SystemTime},
};

use async_trait::async_trait;
use futures::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use switchboard_core::azure::{TokenError, TokenSource};

use super::{AccessToken, TokenIssuer};

/// Shorter than the remaining life the Azure CLI guarantees (5 minutes), so its tokens are not renewed at every call.
const RENEW_BEFORE_EXPIRY: Duration = Duration::from_secs(3 * 60);

type Issuing = Shared<BoxFuture<'static, Result<AccessToken, TokenError>>>;

#[derive(Default)]
struct Slot {
    token: Option<AccessToken>,
    issuing: Option<Issuing>,
}

pub(super) struct CachedTokens<I> {
    issuer: Arc<I>,
    slots: Arc<Mutex<HashMap<String, Slot>>>,
}

impl<I: TokenIssuer> CachedTokens<I> {
    pub(super) fn new(issuer: I) -> Self {
        Self {
            issuer: Arc::new(issuer),
            slots: Arc::default(),
        }
    }

    /// Starts issuing a token in a task of its own: it finishes and fills the cache even when the caller that
    /// started it is cancelled.
    fn issue(&self, scope: &str) -> Issuing {
        let issuer = Arc::clone(&self.issuer);
        let slots = Arc::clone(&self.slots);
        let scope = scope.to_owned();
        let task = tokio::spawn(async move {
            let result = issuer.issue(&scope).await;
            let mut slots = slots.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = slots.entry(scope).or_default();
            slot.issuing = None;
            if let Ok(token) = &result {
                slot.token = Some(token.clone());
            }
            result
        });
        async move {
            task.await
                .unwrap_or_else(|error| Err(TokenError(error.to_string())))
        }
        .boxed()
        .shared()
    }
}

fn is_valid_for(token: &AccessToken, time: Duration) -> bool {
    token.expires_at > SystemTime::now() + time
}

#[async_trait]
impl<I: TokenIssuer> TokenSource for CachedTokens<I> {
    async fn token(&self, scope: &str) -> Result<String, TokenError> {
        let (issuing, current) = {
            let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
            let slot = slots.entry(scope.to_owned()).or_default();
            if let Some(token) = &slot.token
                && is_valid_for(token, RENEW_BEFORE_EXPIRY)
            {
                return Ok(token.secret.clone());
            }
            // Only a task that panicked leaves its result here.
            slot.issuing.take_if(|issuing| issuing.peek().is_some());
            let issuing = slot
                .issuing
                .get_or_insert_with(|| self.issue(scope))
                .clone();
            (issuing, slot.token.clone())
        };
        match (issuing.await, current) {
            (Ok(token), _) => Ok(token.secret),
            (Err(error), Some(token)) if is_valid_for(&token, Duration::ZERO) => {
                tracing::warn!(scope, %error, "could not renew an Azure token; the current one still works");
                Ok(token.secret)
            }
            (Err(error), _) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    /// Issues tokens of the given lifetimes, then fails.
    struct Numbered {
        lifetimes: Vec<Duration>,
        issued: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl TokenIssuer for Numbered {
        async fn issue(&self, scope: &str) -> Result<AccessToken, TokenError> {
            let number = self.issued.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(10)).await;
            let lifetime = self
                .lifetimes
                .get(number)
                .ok_or_else(|| TokenError("no more".into()))?;
            Ok(AccessToken {
                secret: format!("{scope}#{number}"),
                expires_at: SystemTime::now() + *lifetime,
            })
        }
    }

    fn cache(lifetimes: &[u64]) -> (CachedTokens<Numbered>, Arc<AtomicUsize>) {
        let issued = Arc::new(AtomicUsize::new(0));
        let issuer = Numbered {
            lifetimes: lifetimes.iter().copied().map(Duration::from_secs).collect(),
            issued: Arc::clone(&issued),
        };
        (CachedTokens::new(issuer), issued)
    }

    #[tokio::test]
    async fn concurrent_callers_share_one_request_per_scope() {
        let (tokens, issued) = cache(&[3600, 3600]);
        let (first, second) = tokio::join!(tokens.token("a"), tokens.token("a"));
        assert_eq!(first.expect("a token"), "a#0");
        assert_eq!(second.expect("a token"), "a#0");
        assert_eq!(tokens.token("b").await.expect("a token"), "b#1");
        assert_eq!(tokens.token("a").await.expect("a token"), "a#0");
        assert_eq!(issued.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_token_is_renewed_before_it_expires() {
        let (tokens, _) = cache(&[60, 3600]);
        assert_eq!(tokens.token("a").await.expect("a token"), "a#0");
        assert_eq!(tokens.token("a").await.expect("a token"), "a#1");
    }

    #[tokio::test]
    async fn a_failed_renewal_keeps_the_valid_token() {
        let (tokens, issued) = cache(&[60]);
        assert_eq!(tokens.token("a").await.expect("a token"), "a#0");
        assert_eq!(tokens.token("a").await.expect("a token"), "a#0");
        assert_eq!(issued.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_failure_is_not_cached() {
        let (tokens, issued) = cache(&[]);
        assert!(tokens.token("a").await.is_err());
        assert!(tokens.token("a").await.is_err());
        assert_eq!(issued.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_cancelled_caller_does_not_spoil_the_token() {
        let (tokens, issued) = cache(&[3600]);
        let cancelled = tokio::time::timeout(Duration::from_millis(1), tokens.token("a")).await;
        assert!(cancelled.is_err());
        assert_eq!(tokens.token("a").await.expect("a token"), "a#0");
        assert_eq!(issued.load(Ordering::SeqCst), 1);
    }
}

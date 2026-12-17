//! What can go wrong inside the Teams part, and how much of it people and agents are told.

use switchboard_core::text::clip;

use crate::platform::PlatformError;

pub type Result<T> = std::result::Result<T, Error>;

const MAX_REASON_CHARS: usize = 300;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Something an agent or a person can act on; the text says what.
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Platform(#[from] PlatformError),
    #[error("session service: {0}")]
    Session(#[from] switchboard_core::Error),
    #[error("database: {0}")]
    Database(#[from] sqlx::Error),
}

impl Error {
    pub fn refused(text: impl Into<String>) -> Self {
        Self::Refused(text.into())
    }

    /// The cause as people and agents may read it: nothing about Switchboard's insides.
    pub fn reason(&self) -> String {
        let text = match self {
            Self::Refused(text) => text.clone(),
            Self::Platform(cause) => cause.to_string(),
            Self::Session(switchboard_core::Error::Internal(_)) | Self::Database(_) => {
                "an internal error".to_owned()
            }
            Self::Session(cause) => cause.to_string(),
        };
        clip(&text, MAX_REASON_CHARS)
    }

    /// The same step may work later: a service or the database did not answer.
    pub const fn is_passing(&self) -> bool {
        matches!(
            self,
            Self::Platform(PlatformError::Failed(_))
                | Self::Session(switchboard_core::Error::Internal(_))
                | Self::Database(_)
        )
    }

    /// The session took no events any more: archived, terminated or deleted.
    pub const fn session_took_nothing(&self) -> bool {
        matches!(
            self,
            Self::Session(
                switchboard_core::Error::Conflict(_) | switchboard_core::Error::NotFound(_)
            )
        )
    }
}

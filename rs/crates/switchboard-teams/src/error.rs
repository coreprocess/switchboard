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
    #[error(transparent)]
    Core(#[from] switchboard_core::Error),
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
            Self::Core(switchboard_core::Error::Internal(_)) | Self::Database(_) => {
                "an internal error".to_owned()
            }
            Self::Core(cause) => cause.to_string(),
        };
        clip(&text, MAX_REASON_CHARS)
    }

    /// The same step may work later: a service or the database did not answer.
    pub const fn is_passing(&self) -> bool {
        matches!(
            self,
            Self::Platform(PlatformError::Failed(_))
                | Self::Core(switchboard_core::Error::Internal(_))
                | Self::Database(_)
        )
    }
}

/// What callers of Switchboard's ports get: a refusal stays readable, everything else is internal.
impl From<Error> for switchboard_core::Error {
    fn from(error: Error) -> Self {
        match error {
            Error::Refused(text) => Self::Invalid(text),
            Error::Core(cause) => cause,
            other => Self::internal(other),
        }
    }
}

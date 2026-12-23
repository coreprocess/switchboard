//! Why the work on an agent or a crew stops although there is more to do.

use switchboard_core::Error;

#[derive(Debug)]
pub(crate) enum Halt {
    /// The pod shuts down; another one goes on.
    Draining,
    /// Another pod runs the crew now.
    LostLease,
    /// The agent was deleted.
    Gone,
    Error(Error),
}

impl From<Error> for Halt {
    fn from(error: Error) -> Self {
        Self::Error(error)
    }
}

impl Halt {
    /// The same for what the database says to a step of an agent: who runs its crew, and whether it is still there.
    pub fn of_step(error: Error) -> Self {
        match error {
            Error::Conflict(_) => Self::LostLease,
            Error::NotFound(_) => Self::Gone,
            error => Self::Error(error),
        }
    }
}

pub(crate) type Flow<T> = Result<T, Halt>;

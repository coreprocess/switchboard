//! What Teams does not know: who owns a thread, sessions, cards, jobs, … Teams threads are the truth for what was
//! said, so nothing here copies messages. Pods coordinate only through the conditional writes of these modules.

pub mod access;
pub mod bindings;
pub mod cards;
pub mod conversations;
pub mod files;
pub mod jobs;
pub mod posts;
pub mod seen;
pub mod sessions;
pub mod tool_calls;

use sqlx::PgPool;

/// Declares an enum that is stored as text.
macro_rules! text_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$note:meta])* $variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name { $($(#[$note])* $variant),+ }

        impl $name {
            #[allow(dead_code, reason = "some of the enums are only read")]
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl TryFrom<String> for $name {
            type Error = String;

            fn try_from(text: String) -> Result<Self, String> {
                match text.as_str() {
                    $($text => Ok(Self::$variant),)+
                    _ => Err(format!("'{text}' is no {}", stringify!($name))),
                }
            }
        }
    };
}
pub(crate) use text_enum;

#[derive(Debug, Clone)]
pub struct Store {
    pool: PgPool,
}

impl Store {
    pub const fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    #[cfg(test)]
    pub const fn pool(&self) -> &PgPool {
        &self.pool
    }
}

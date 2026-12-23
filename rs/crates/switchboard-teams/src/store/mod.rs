//! What Teams does not know: who works on a thread, cards, … Teams is the truth for what was said, so nothing here
//! copies messages; activities are only kept until they are handled. Pods coordinate only through the conditional writes
//! of these modules.
//!
//! Locks are taken in one order: rows of agents by ID, then the channel, then its threads.

pub mod activities;
pub mod cards;
pub mod channels;
pub mod files;
pub mod posts;
pub mod seen;
pub mod teams;
pub mod threads;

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
}

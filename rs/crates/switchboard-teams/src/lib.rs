//! Microsoft Teams: channels, threads, cards and the tools agents use there.
//!
//! A channel is assigned to at most one agent, and an agent registers for the threads it works on. `Teams` is what a
//! server mounts, starts, and hands to the engine as an integration. Behind it, `switchboard` and the modules it
//! consists of know only the port `platform`; everything about Teams itself is in `teams`.

mod attachments;
mod cards;
mod channels;
mod config;
mod error;
mod followers;
mod header;
mod integration;
mod moment;
mod platform;
mod store;
mod sweep;
mod switchboard;
mod teams;
#[cfg(test)]
mod tests;
mod text;
mod threads;
mod tools;

pub use config::{Admin, ConfigError, TeamsConfig};
pub use teams::Teams;

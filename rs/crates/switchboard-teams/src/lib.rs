//! Microsoft Teams: bot, conversations, cards, jobs and channel tools.
//!
//! A channel is bound to a deployment; every thread in it is a conversation with a session of its own. `Teams` is
//! what a server mounts and starts. Behind it, `switchboard` and the modules it consists of know only the port
//! `platform`; everything about Teams itself is in `teams`.

mod access;
mod attachments;
mod cards;
mod config;
mod conversations;
mod deployments;
mod error;
mod jobs;
mod lifecycle;
mod moment;
mod platform;
mod relay;
mod schedule;
mod sessions;
mod store;
mod switchboard;
mod teams;
#[cfg(test)]
mod tests;
mod text;
mod tools;

pub use attachments::AttachmentType;
pub use config::{Admin, ConfigError, TeamsConfig};
pub use teams::Teams;

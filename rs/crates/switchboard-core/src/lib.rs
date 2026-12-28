//! Domain types, ports and text rules of Switchboard. This crate does no I/O.

pub mod agent;
pub mod artifact;
pub mod azure;
pub mod card;
pub mod channel;
pub mod content;
pub mod credential;
pub mod crew;
pub mod environment;
pub mod error;
pub mod event;
pub mod id;
pub mod mcp_configuration;
pub mod memory;
pub mod message;
pub mod model;
pub mod money;
pub mod profession;
pub mod repeat;
pub mod sandbox;
pub mod service;
pub mod setup;
pub mod skill;
pub mod space;
pub mod sse;
pub mod text;
pub mod timestamp;
pub mod tool;
pub mod tool_input;
pub mod usage;

pub use error::{Error, Result};
pub use timestamp::Timestamp;

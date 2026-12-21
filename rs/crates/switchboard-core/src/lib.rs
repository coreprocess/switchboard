//! Domain types, ports and text rules of Switchboard. This crate does no I/O.

pub mod agent;
pub mod azure;
pub mod content;
pub mod deployment;
pub mod environment;
pub mod error;
pub mod event;
pub mod id;
pub mod memory;
pub mod model;
pub mod money;
pub mod sandbox;
pub mod service;
pub mod session;
pub mod skill;
pub mod space;
pub mod sse;
pub mod text;
pub mod timestamp;
pub mod tool_input;
pub mod vault;

pub use error::{Error, Result};
pub use timestamp::Timestamp;

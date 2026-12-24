//! Artifacts in Lighttable (`Artifacts` in `switchboard-core`), over its HTTP API and its links for programs.

mod address;
mod client;
#[cfg(feature = "testing")]
pub mod testing;

pub use client::{Config, Lighttable, Setup};

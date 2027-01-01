//! The engine as a whole. Needs the development database (`dev/compose.yaml`), Docker, and the sandbox image.

mod access;
mod artifacts;
mod budget;
mod calls;
mod common;
mod compaction;
mod crew;
mod disk;
mod github;
mod integration;
mod live;
mod mcp;
mod memory;
mod platform;
mod pods;
mod sandbox;
mod sharing;
mod turns;

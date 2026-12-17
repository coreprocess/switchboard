//! Switchboard as Teams sees it: activities come in over HTTP with signed tokens, and a local server stands for the
//! Bot Framework and Microsoft Graph.

mod bench;
mod commands;
mod messages;
mod server;
mod services;
mod signer;
mod verification;

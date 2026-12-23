//! Switchboard as Teams sees it: activities come in over HTTP with signed tokens, and a local server stands for the
//! Bot Framework and Microsoft Graph.

mod activities;
mod bench;
mod clicks;
mod integration;
mod messages;
mod news;
mod server;
mod services;
mod signer;
mod verification;

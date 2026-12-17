//! Claude and OpenAI models on Azure: access tokens, the catalogue of deployed models, and the two protocols.
//!
//! [`models::AzureModels`] is what the rest of Switchboard uses; everything is set up from environment variables
//! with [`azure::from_env`] and [`catalog::config::CatalogConfig::from_env`].

mod answer;
mod anthropic;
pub mod azure;
pub mod catalog;
mod failure;
mod http;
pub mod models;
mod openai;
#[cfg(test)]
mod testing;

//! `switchboard` runs a pod; `switchboard openapi` prints the description of the API.

use std::{io::IsTerminal, process::ExitCode};

use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("openapi") => {
            print!("{}", switchboard_server::openapi_json());
            return ExitCode::SUCCESS;
        }
        Some(other) => {
            eprintln!("'{other}' is not a command; there is only 'openapi'");
            return ExitCode::FAILURE;
        }
    }
    start_log();
    match switchboard_server::serve::run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "Switchboard stopped");
            ExitCode::FAILURE
        }
    }
}

/// `LOG_LEVEL` takes a tracing filter, for example `debug` or `info,switchboard_engine=debug`. A terminal gets
/// readable lines, a log collector JSON.
fn start_log() {
    let filter = std::env::var("LOG_LEVEL").unwrap_or_else(|_| "info".to_owned());
    let log = tracing_subscriber::fmt().with_env_filter(EnvFilter::new(filter));
    if std::io::stdout().is_terminal() {
        log.init();
    } else {
        log.json().flatten_event(true).init();
    }
}

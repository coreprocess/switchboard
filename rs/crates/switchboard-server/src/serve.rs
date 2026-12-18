//! One pod from start to end.

use std::{sync::Arc, time::Duration};

use switchboard_core::{azure::TokenSource, model::Models, sandbox::SandboxProvider};
use switchboard_db::{Cipher, Db, wake::Wake};
use switchboard_engine::{Engine, EngineConfig};
use switchboard_models::{azure, catalog::config::CatalogConfig, models::AzureModels};
use switchboard_sandbox::{aca::AcaSandboxes, docker::DockerSandboxes};
use switchboard_teams::{Teams, TeamsConfig};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::{
    AppState, app,
    config::{self, Config, SandboxConfig, SignIn},
    identity::Authenticator,
    mcp,
};

type Failure = Box<dyn std::error::Error + Send + Sync>;

/// Runs until the process is told to stop.
pub async fn run() -> Result<(), Failure> {
    let config = Config::from_env()?;
    let catalog = CatalogConfig::from_env()?;
    let teams = TeamsConfig::from_env()?;
    if config.sign_in == SignIn::Open {
        tracing::warn!("SIGN_IN=open: everyone who reaches this server is an admin");
    }

    let db = Db::connect(
        &config.database_url,
        Cipher::from_base64(&config.master_key)?,
    )
    .await?;
    db.migrate().await?;
    let wake = Wake::start(&db);
    let tokens = azure::from_env()?;
    let models: Arc<dyn Models> = Arc::new(AzureModels::new(catalog, Arc::clone(&tokens))?);
    let engine = Engine::new(
        db.clone(),
        wake.clone(),
        Arc::clone(&models),
        sandboxes(&config, &tokens)?,
        Arc::clone(&tokens),
        EngineConfig {
            egress_hook_url: Some(config.egress_hook_url.to_string()),
            mcp_identity_servers: config.mcp_identity_servers.clone(),
        },
    );
    let teams = teams
        .map(|teams| {
            Teams::new(
                teams,
                db.pool().clone(),
                Arc::new(engine.clone()),
                Arc::clone(&tokens),
            )
        })
        .transpose()?;

    let listener = TcpListener::bind(config.listen).await?;
    if !mcp::is_offered(&config) {
        tracing::info!("MCP is off: AZURE_FEDERATED_TOKEN_FILE is not set");
    }
    let version = config::version();
    tracing::info!(version, address = %config.listen, url = %config.public_url, "listening");
    let state = Arc::new(AppState {
        authenticator: Authenticator::new(&config.sign_in)?,
        config,
        db,
        wake,
        engine: engine.clone(),
        models,
    });
    let stop = CancellationToken::new();
    let worker = tokio::spawn(engine.run(stop.clone()));
    if let Some(teams) = &teams {
        teams.start();
    }
    let app = app(state, teams.as_ref().map(Teams::router));
    let mut server = Box::pin(axum::serve(listener, app).into_future());
    let farewell = tokio::select! {
        ended = &mut server => return Ok(ended?),
        farewell = told_to_stop() => farewell,
    };
    tracing::info!("stopping: sessions are handed over to other pods");
    stop.cancel();
    tokio::select! {
        ended = &mut server => ended?,
        () = tokio::time::sleep(farewell) => {}
    }
    // a connection that is refused goes to another pod, one that nobody accepts waits
    drop(server);
    if let Some(teams) = &teams {
        teams.stop().await;
    }
    worker.await?;
    Ok(())
}

fn sandboxes(
    config: &Config,
    tokens: &Arc<dyn TokenSource>,
) -> Result<Arc<dyn SandboxProvider>, Failure> {
    Ok(match &config.sandboxes {
        SandboxConfig::Aca(aca) => {
            Arc::new(AcaSandboxes::new((**aca).clone(), Arc::clone(tokens))?)
        }
        SandboxConfig::Docker(docker) => Arc::new(DockerSandboxes::new(docker.clone())),
    })
}

/// For this long after a cluster's signal to stop, its load balancer may still send requests.
const FAREWELL: Duration = Duration::from_secs(5);

/// Resolves on Ctrl-C and on the signal a cluster sends before it removes a pod. Returns for how long requests are
/// still to be answered.
async fn told_to_stop() -> Duration {
    let interrupted = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    let terminated = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    tokio::select! {
        () = interrupted => Duration::ZERO,
        () = terminated => FAREWELL,
    }
}

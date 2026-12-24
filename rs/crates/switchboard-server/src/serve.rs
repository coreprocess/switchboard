//! One pod from start to end.

use std::{sync::Arc, time::Duration};

use axum::Router;
use switchboard_artifacts::Lighttable;
use switchboard_core::{
    artifact::Artifacts,
    azure::TokenSource,
    model::Models,
    sandbox::SandboxProvider,
    service::{ChannelService, Integration},
};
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
    if config.sign_in == SignIn::Open {
        tracing::warn!("SIGN_IN=open: everyone who reaches this server is an admin");
    }

    let db = Db::connect(
        &config.database_url,
        Cipher::from_base64(&config.master_key)?,
    )
    .await?
    .with_timezone(&config.timezone);
    db.migrate().await?;
    let wake = Wake::start(&db);
    let tokens = azure::from_env()?;
    let models: Arc<dyn Models> = Arc::new(AzureModels::new(catalog, Arc::clone(&tokens))?);
    let artifacts = artifacts(&config, &tokens)?;
    let engine = Engine::new(
        db.clone(),
        wake.clone(),
        Arc::clone(&models),
        sandboxes(&config, &tokens)?,
        Arc::clone(&tokens),
        EngineConfig {
            public_url: config.public_url.to_string(),
            egress_hook_url: Some(config.egress_hook_url.to_string()),
            mcp_identity_servers: config.mcp_identity_servers.clone(),
            min_loop_minutes: config.min_loop_minutes,
            timezone: config.timezone.clone(),
            ..EngineConfig::default()
        },
    )
    .with_artifacts(artifacts.clone());
    let teams = teams(&db, &engine, &tokens, artifacts)?;

    let listener = TcpListener::bind(config.listen).await?;
    if !mcp::is_offered(&config) {
        tracing::info!("MCP is off: AZURE_FEDERATED_TOKEN_FILE is not set");
    }
    let version = config::version();
    tracing::info!(version, address = %config.listen, url = %config.public_url, "listening");
    let integrations: Vec<Arc<dyn Integration>> = teams
        .iter()
        .map(|teams| Arc::clone(teams) as Arc<dyn Integration>)
        .collect();
    let hooks = teams
        .as_ref()
        .map_or_else(Router::new, |teams| teams.router());
    let state = Arc::new(AppState {
        authenticator: Authenticator::new(&config.sign_in)?,
        config,
        db,
        wake,
        engine: engine.clone(),
        models,
        integrations: integrations.clone(),
        channels: teams.clone().map(|teams| teams as Arc<dyn ChannelService>),
    });
    let stop = CancellationToken::new();
    let worker = tokio::spawn(engine.run(integrations, stop.clone()));
    if let Some(teams) = &teams {
        teams.start();
    }
    let app = app(state, hooks);
    let mut server = Box::pin(axum::serve(listener, app).into_future());
    let farewell = tokio::select! {
        ended = &mut server => return Ok(ended?),
        farewell = told_to_stop() => farewell,
    };
    tracing::info!("stopping: crews are handed over to other pods");
    stop.cancel();
    tokio::select! {
        ended = &mut server => ended?,
        () = tokio::time::sleep(farewell) => {}
    }
    // a connection that is refused goes to another pod, one that nobody accepts waits
    drop(server);
    if let Some(teams) = teams {
        teams.stop().await;
    }
    worker.await?;
    Ok(())
}

/// The service that keeps artifacts, when it is configured.
fn artifacts(
    config: &Config,
    tokens: &Arc<dyn TokenSource>,
) -> Result<Option<Arc<dyn Artifacts>>, Failure> {
    let Some(config) = config.lighttable.clone() else {
        tracing::info!("agents have no artifacts: LIGHTTABLE_URL is not set");
        return Ok(None);
    };
    Ok(Some(Arc::new(Lighttable::new(config, Arc::clone(tokens))?)))
}

/// Microsoft Teams, when it is configured.
fn teams(
    db: &Db,
    engine: &Engine,
    tokens: &Arc<dyn TokenSource>,
    artifacts: Option<Arc<dyn Artifacts>>,
) -> Result<Option<Arc<Teams>>, Failure> {
    let Some(config) = TeamsConfig::from_env()? else {
        tracing::info!("Teams is off: TEAMS_APP_ID is not set");
        return Ok(None);
    };
    let teams = Teams::new(
        config,
        db.clone(),
        Arc::new(engine.clone()),
        Arc::clone(tokens),
        artifacts,
    )?;
    Ok(Some(Arc::new(teams)))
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

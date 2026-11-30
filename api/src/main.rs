//! `runway-api`: the Catalogue API. It reads the settings, waits for Postgres
//! and S3 as the Worker does, applies the migrations, and serves `/v1` until
//! SIGTERM.

use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, header};
use runway_storage::Storage;
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tracing_subscriber::EnvFilter;

mod app;
mod auth;
mod cursor;
mod error;
mod openapi;
mod routes;
mod settings;
mod shutdown;

use settings::Settings;

/// How long between attempts while Postgres or S3 is not ready.
const POLL: Duration = Duration::from_secs(1);

#[tokio::main]
async fn main() -> ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // fmt writes to stdout; the JSON formatter keeps one line per event.
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .init();

    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            tracing::error!(error = format!("{err:#}"), "runway-api failed");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<()> {
    let settings = Settings::from_env()?;
    let mut shutdown = shutdown::install();

    tracing::info!(step = "connect", "connecting to Postgres and S3");
    // Compose starts the API beside Postgres and RustFS, so wait for them here
    // instead of exiting into a restart loop.
    let storage = loop {
        let attempt = tokio::select! {
            attempt = open_storage(&settings) => attempt,
            _ = shutdown.wait() => return Ok(()),
        };
        match attempt {
            Ok(storage) => break storage,
            Err(err) => tracing::warn!(
                step = "storage",
                error = format!("{err:#}"),
                "the storage is not ready yet; waiting"
            ),
        }
        tokio::select! {
            _ = tokio::time::sleep(POLL) => {}
            _ = shutdown.wait() => return Ok(()),
        }
    };

    let listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("binding RUNWAY_API_LISTEN {}", settings.listen))?;
    let local = listener
        .local_addr()
        .context("reading the address RUNWAY_API_LISTEN bound")?;
    tracing::info!(
        step = "ready",
        listen = %local,
        public_url = settings.public_url,
        cors_origins = settings.cors_origins.len(),
        "runway-api is serving the Catalogue API"
    );

    let app = app::router(
        storage,
        openapi::document(),
        cors(&settings),
        settings.public_url.clone(),
    );
    let mut stop = shutdown.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move { stop.wait().await })
        .await
        .context("serving the Catalogue API")?;

    tracing::info!(step = "stopped", "runway-api stopped");
    Ok(())
}

/// Connect, apply the migrations and ensure the bucket, which all need the
/// services to answer.
async fn open_storage(settings: &Settings) -> Result<Storage> {
    let storage = Storage::connect(&settings.storage).await?;

    tracing::info!(step = "migrate", "applying the embedded migrations");
    storage.migrate().await?;

    tracing::info!(
        step = "bucket",
        bucket = settings.storage.s3_bucket,
        "ensuring the bucket"
    );
    storage.ensure_bucket().await?;
    Ok(storage)
}

/// The allowlisted origins, `GET` and the key header, and no credentials
/// because the key is not a cookie.
fn cors(settings: &Settings) -> CorsLayer {
    CorsLayer::new()
        .allow_origin(AllowOrigin::list(settings.cors_origins.clone()))
        .allow_methods([Method::GET])
        .allow_headers([header::AUTHORIZATION])
}

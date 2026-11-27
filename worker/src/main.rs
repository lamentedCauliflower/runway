use std::process::ExitCode;

use anyhow::{Context, Result};
use runway_storage::{Settings, Storage};
use tokio::signal::unix::{SignalKind, signal};
use tracing_subscriber::EnvFilter;

mod discovery;
mod download;
mod fetch;
mod firstview;
mod source;

use firstview::FirstView;
use source::Source;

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
            tracing::error!(error = format!("{err:#}"), "worker failed");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<()> {
    let settings = settings()?;

    tracing::info!(step = "connect", "connecting to Postgres and S3");
    let storage = Storage::connect(&settings).await?;

    tracing::info!(step = "migrate", "applying the embedded migrations");
    storage.migrate().await?;

    tracing::info!(
        step = "bucket",
        bucket = settings.s3_bucket,
        "ensuring the bucket"
    );
    storage.ensure_bucket().await?;

    let source = FirstView::new(&or_default(
        "RUNWAY_FIRSTVIEW_BASE_URL",
        "https://www.firstview.com",
    ));

    tracing::info!(
        step = "source",
        source = source.name(),
        "registering the Source"
    );
    let source_id = storage.register_source(source.name()).await?;
    tracing::info!(
        step = "source",
        source = source.name(),
        source_id,
        "Source registered"
    );

    let discovered = discovery::discover(&source, &storage, source_id).await?;
    tracing::info!(
        step = "discovery",
        discovered,
        "walked the Source's listings"
    );

    let fetched = fetch::fetch(&source, &storage, source_id).await?;
    let downloaded = download::download(&source, &storage, source_id).await?;
    tracing::info!(
        step = "fetch",
        fetched,
        downloaded,
        "fetched the Image Collections and stored their Images' Renditions"
    );

    wait_for_shutdown().await;
    Ok(())
}

fn settings() -> Result<Settings> {
    Ok(Settings {
        database_url: required("DATABASE_URL")?,
        s3_endpoint: required("RUNWAY_S3_ENDPOINT")?,
        s3_region: or_default("RUNWAY_S3_REGION", "us-east-1"),
        s3_bucket: or_default("RUNWAY_S3_BUCKET", "runway"),
        s3_access_key_id: required("RUNWAY_S3_ACCESS_KEY_ID")?,
        s3_secret_access_key: required("RUNWAY_S3_SECRET_ACCESS_KEY")?,
    })
}

fn required(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("missing required setting {name}"))
}

fn or_default(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

async fn wait_for_shutdown() {
    // Install the handlers before saying we are ready, so a SIGTERM that
    // follows the log line is never lost to the default action.
    let mut sigterm = signal(SignalKind::terminate()).expect("installing the SIGTERM handler");
    tracing::info!(step = "ready", "waiting for SIGTERM or SIGINT");
    tokio::select! {
        _ = sigterm.recv() => tracing::info!(step = "stop", signal = "SIGTERM", "shutting down"),
        _ = tokio::signal::ctrl_c() => tracing::info!(step = "stop", signal = "SIGINT", "shutting down"),
    }
}

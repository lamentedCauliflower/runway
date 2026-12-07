//! `runway-api`: the Catalogue API and the Admin Console. It reads the
//! settings, waits for Postgres and S3 as the Worker does, applies the
//! migrations, and serves both ports until SIGTERM. `create-admin` creates an
//! Admin from the command line, and `generate-key` prints a fresh API key.

use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::http::{Method, header};
use runway_storage::Storage;
use runway_storage::admin::CreateAdminError;
use secrecy::{ExposeSecret, SecretString};
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tracing_subscriber::EnvFilter;

mod admin;
mod admin_catalogue;
mod admin_clients;
mod admin_openapi;
mod admin_routes;
mod app;
mod auth;
mod cursor;
mod declared;
mod error;
mod failed_work;
mod find;
mod openapi;
mod routes;
mod settings;
mod shutdown;
mod templates;
mod workers;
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

    if std::env::args().nth(1).as_deref() == Some("generate-key") {
        return match generate_key() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("runway-api generate-key: {err:#}");
                ExitCode::FAILURE
            }
        };
    }

    if std::env::args().nth(1).as_deref() == Some("create-admin") {
        return match create_admin().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("runway-api create-admin: {err:#}");
                ExitCode::FAILURE
            }
        };
    }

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
    // A declaration the file cannot satisfy refuses the start before anything
    // is written to the catalogue.
    let declared = settings
        .declared_file
        .as_deref()
        .map(declared::load)
        .transpose()?;
    let mut shutdown = shutdown::install();

    tracing::info!(step = "connect", "connecting to Postgres and S3");
    // The stack starts the API beside Postgres and RustFS, so wait for them
    // here instead of exiting into a restart loop.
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

    // After the migrations and before either port is bound: the host never
    // serves on half-applied access.
    if let Some(declared) = &declared {
        let changes = storage
            .reconcile_declared(&declared.admins, &declared.clients)
            .await
            .context("RUNWAY_API_DECLARED_FILE: reconciling the Declared records")?;
        tracing::info!(
            step = "declared",
            admins_created = changes.admins_created,
            admins_declared = changes.admins_declared,
            passwords_replaced = changes.passwords_replaced,
            admins_undeclared = changes.admins_undeclared,
            clients_created = changes.clients_created,
            clients_declared = changes.clients_declared,
            clients_undeclared = changes.clients_undeclared,
            keys_created = changes.keys_created,
            keys_declared = changes.keys_declared,
            keys_undeclared = changes.keys_undeclared,
            "reconciled the Declared records"
        );
    }

    let api_listener = TcpListener::bind(settings.listen)
        .await
        .with_context(|| format!("binding RUNWAY_API_LISTEN {}", settings.listen))?;
    let admin_listener = TcpListener::bind(settings.admin_listen)
        .await
        .with_context(|| format!("binding RUNWAY_ADMIN_LISTEN {}", settings.admin_listen))?;
    let api_address = api_listener
        .local_addr()
        .context("reading the address RUNWAY_API_LISTEN bound")?;
    let admin_address = admin_listener
        .local_addr()
        .context("reading the address RUNWAY_ADMIN_LISTEN bound")?;
    tracing::info!(
        step = "ready",
        listen = %api_address,
        admin_listen = %admin_address,
        public_url = settings.public_url,
        cors_origins = settings.cors_origins.len(),
        "runway-api is serving the Catalogue API and the Admin Console"
    );

    let api = app::router(
        storage.clone(),
        openapi::document(),
        cors(&settings),
        settings.public_url.clone(),
    );
    let admin = app::admin_router(
        storage,
        admin_openapi::document(),
        settings.session_lifetime,
        settings.worker_down_after,
    );
    let mut api_stop = shutdown.clone();
    let mut admin_stop = shutdown.clone();
    let serving_api =
        axum::serve(api_listener, api).with_graceful_shutdown(async move { api_stop.wait().await });
    let serving_admin = axum::serve(admin_listener, admin)
        .with_graceful_shutdown(async move { admin_stop.wait().await });
    tokio::try_join!(serving_api, serving_admin)?;

    tracing::info!(step = "stopped", "runway-api stopped");
    Ok(())
}

/// `runway-api generate-key`: one fresh API key, in the Console's format, with
/// no settings and no storage.
fn generate_key() -> Result<()> {
    if std::env::args().nth(2).is_some() {
        bail!("usage: runway-api generate-key");
    }
    println!("{}", runway_storage::clients::generate_api_key()?);
    Ok(())
}

/// `runway-api create-admin <login>`: the password is read from stdin, hashed
/// with argon2id, and stored. There is no acting Admin, so no audit entry.
async fn create_admin() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    let login = args.next();
    if command.as_deref() != Some("create-admin") || args.next().is_some() {
        bail!("usage: runway-api create-admin <login>");
    }
    let Some(login) = login else {
        bail!("usage: runway-api create-admin <login>");
    };

    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)
        .context("reading the password from stdin")?;
    // The String is moved into the secret, so no copy of the password is left
    // behind for the runtime to hand out.
    let length = input.trim_end_matches(['\r', '\n']).len();
    input.truncate(length);
    let password = SecretString::from(input);
    if password.expose_secret().is_empty() {
        bail!("the password read from stdin is empty");
    }

    let settings = Settings::from_env()?;
    let storage = Storage::connect(&settings.storage).await?;
    storage.migrate().await?;
    let hash = admin::hash_password(password.expose_secret())?;
    let id = storage
        .create_admin(&login, &hash)
        .await
        .map_err(|error| match error {
            CreateAdminError::Other(error) => error,
            error => anyhow::Error::new(error),
        })?;
    println!("created Admin {login} (id {id})");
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

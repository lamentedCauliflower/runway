//! The Catalogue API and the Admin Console, the library `runway-api` runs. It
//! reads the settings, waits for Postgres and S3 as the Worker does, applies
//! the migrations, and serves both ports until SIGTERM. `create-admin` creates
//! an Admin from the command line, and `generate-key` prints a fresh API key.

use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result};
use axum::http::{Method, header};
use clap::{Parser, Subcommand};
use runway_storage::Storage;
use secrecy::{ExposeSecret, SecretString};
use tokio::net::TcpListener;
use tower_http::cors::{AllowOrigin, CorsLayer};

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
mod request;
mod routes;
pub use request::StatementLayer;
mod settings;
mod shutdown;
mod templates;
mod workers;
use settings::Settings;

/// How long between attempts while Postgres or S3 is not ready.
const POLL: Duration = Duration::from_secs(1);

/// The command line: no subcommand runs the server, as the service does.
#[derive(Debug, Parser)]
#[command(
    name = "runway-api",
    about = "The Catalogue API, the Admin Console, and the commands that set them up"
)]
pub struct Cli {
    #[command(subcommand)]
    /// The subcommand it names, or none to run the server.
    command: Option<Command>,
}

/// What the command line asks `runway-api` to do.
#[derive(Debug, Subcommand)]
enum Command {
    /// Print one fresh API key in the Console's format.
    GenerateKey,
    /// Create an Admin from its login and the password on stdin.
    CreateAdmin {
        /// The Admin's login.
        login: String,
    },
}

/// Runs what the command line asked for: the server, or the subcommand it
/// names, and after a failure prints it and reports the failure exit code.
///
/// # Errors
///
/// It never returns `Err`: a failure is printed to stderr, or logged for the
/// server, and comes back as [`ExitCode::FAILURE`].
pub async fn run(cli: Cli) -> ExitCode {
    match cli.command {
        Some(Command::GenerateKey) => match generate_key() {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("runway-api generate-key: {err:#}");
                ExitCode::FAILURE
            }
        },
        Some(Command::CreateAdmin { login }) => match create_admin(&login).await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("runway-api create-admin: {err:#}");
                ExitCode::FAILURE
            }
        },
        None => match serve().await {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                tracing::error!(error = format!("{err:#}"), "runway-api failed");
                ExitCode::FAILURE
            }
        },
    }
}

async fn serve() -> Result<()> {
    let settings = Settings::from_env()?;
    // A declaration the file cannot satisfy refuses the start before anything
    // is written to the catalogue.
    let declared = settings
        .declared_file
        .as_deref()
        .map(declared::load)
        .transpose()?;
    let mut shutdown = shutdown::install().context("installing the signal handlers")?;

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
    println!("{}", runway_storage::clients::generate_api_key()?);
    Ok(())
}

/// `runway-api create-admin <login>`: the password is read from stdin, hashed
/// with argon2id, and stored. There is no acting Admin, so no audit entry.
async fn create_admin(login: &str) -> Result<()> {
    // Stdin is blocking I/O, so it runs off the runtime's threads.
    let password = tokio::task::spawn_blocking(read_password)
        .await
        .context("reading the password from stdin")??;

    let settings = Settings::from_env()?;
    let storage = Storage::connect(&settings.storage).await?;
    storage.migrate().await?;
    let hash = admin::hash_password(password.expose_secret())?;
    let id = storage
        .create_admin(login, &hash)
        .await
        .map_err(anyhow::Error::new)?;
    println!("created Admin {login} (id {id})");
    Ok(())
}

fn read_password() -> Result<SecretString> {
    let mut input = String::new();
    std::io::Read::read_to_string(&mut std::io::stdin(), &mut input)
        .context("reading the password from stdin")?;
    // The String is moved into the secret, so no copy of the password is left
    // behind for the runtime to hand out.
    let length = input.trim_end_matches(['\r', '\n']).len();
    input.truncate(length);
    let password = SecretString::from(input);
    if password.expose_secret().is_empty() {
        anyhow::bail!("the password read from stdin is empty");
    }
    Ok(password)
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

//! `runway-api`: the Catalogue API and the Admin Console. The library holds the
//! start-up; here it is only the command line and the logging set-up.

use std::process::ExitCode;

use clap::Parser;
use runway_api::Cli;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // fmt writes to stdout; the JSON formatter keeps one line per event.
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .init();

    runway_api::run(cli).await
}

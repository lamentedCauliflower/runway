//! `runway-api`: the Catalogue API and the Admin Console. The library holds the
//! start-up; here it is only the command line and the logging set-up.

use std::process::ExitCode;

use clap::Parser;
use runway_api::{Cli, StatementLayer};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::filter_fn;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

// The release allocator: mimalloc allocates faster than glibc malloc on the
// request path.
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // fmt writes to stdout; the JSON formatter keeps one line per event.
    let fmt_layer = tracing_subscriber::fmt::layer().json().with_filter(filter);
    // The statement layer measures every sqlx::query event regardless of
    // RUST_LOG, without printing it: only the fmt layer decides what is shown.
    let statement_layer =
        StatementLayer.with_filter(filter_fn(|metadata| metadata.target() == "sqlx::query"));
    tracing_subscriber::registry()
        .with(fmt_layer)
        .with(statement_layer)
        .init();

    runway_api::run(cli).await
}

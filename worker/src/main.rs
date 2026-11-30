use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use runway_storage::{Settings, Storage, WorkerState};
use tracing_subscriber::EnvFilter;

mod budget;
mod discovery;
mod download;
mod fetch;
mod firstview;
mod heartbeat;
mod order;
mod politeness;
mod progress;
mod retry;
mod shutdown;
mod source;

use firstview::FirstView;
use order::CrawlOrder;
use politeness::Politeness;
use retry::Retry;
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
    let budget = budget::from_env()?;
    let lease = duration("RUNWAY_LEASE_DURATION", "5m")?;
    let retry = Retry {
        max_attempts: attempts("RUNWAY_MAX_ATTEMPTS", 5)?,
        base: duration("RUNWAY_BACKOFF_BASE", "1s")?,
        cap: duration("RUNWAY_BACKOFF_CAP", "5m")?,
    };
    let concurrency = count("RUNWAY_CONCURRENCY", 8)?;
    let progress_interval = duration("RUNWAY_PROGRESS_INTERVAL", "60s")?;
    let heartbeat_interval = duration("RUNWAY_HEARTBEAT_INTERVAL", "5s")?;
    let user_agent = or_default("RUNWAY_USER_AGENT", firstview::USER_AGENT);
    let request_timeout = duration("RUNWAY_REQUEST_TIMEOUT", "30s")?;
    tracing::info!(
        step = "politeness",
        concurrency,
        request_timeout_seconds = request_timeout.as_secs_f64(),
        user_agent = %user_agent,
        "the Source's concurrency limit, timeout and User-Agent"
    );
    let order = crawl_order()?;
    let refresh_interval = duration("RUNWAY_REFRESH_INTERVAL", "6h")?;
    let recheck_age = duration("RUNWAY_RECHECK_AGE", "7d")?;
    let mut shutdown = shutdown::install();

    tracing::info!(step = "connect", "connecting to Postgres and S3");
    // Compose starts the Worker alongside Postgres and RustFS, and gating on
    // their health needs systemd timers this engine has none of, so wait for
    // them here instead of exiting into a restart loop.
    let storage = loop {
        match shutdown.run(open_storage(&settings)).await {
            Some(Ok(storage)) => break storage,
            Some(Err(err)) => tracing::warn!(
                step = "storage",
                error = format!("{err:#}"),
                "the storage is not ready yet; waiting"
            ),
            None => return Ok(()),
        }
        shutdown.pause(shutdown::POLL).await;
    };

    let politeness = Politeness::new(concurrency, retry.clone());
    let source = FirstView::new(
        &or_default("RUNWAY_FIRSTVIEW_BASE_URL", "https://www.firstview.com"),
        &user_agent,
        request_timeout,
        politeness.clone(),
    );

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

    let (progress, reporter) = progress::Progress::start(
        storage.clone(),
        source_id,
        source.name(),
        politeness,
        budget,
        progress_interval,
    )
    .await?;
    let (heartbeat, heartbeats) = heartbeat::Heartbeat::start(
        storage.clone(),
        source_id,
        progress.clone(),
        heartbeat_interval,
    )
    .await;

    let lease_seconds = lease.as_secs_f64();
    let listing_keys = source
        .listings()
        .iter()
        .map(|listing| listing.key)
        .collect::<Vec<_>>();
    let mut first = true;
    loop {
        // A paused Source starts no walk and claims no page; deleting the pause
        // resumes it where it stopped.
        while progress.paused() {
            if shutdown.requested() {
                break;
            }
            shutdown.pause(shutdown::POLL).await;
        }
        if shutdown.requested() {
            break;
        }
        if first {
            tracing::info!(
                step = "discovery",
                source = source.name(),
                "walking the Source's listings"
            );
        } else {
            tracing::info!(
                step = "refresh",
                source = source.name(),
                "walking the Source's listings again"
            );
        }
        heartbeat.set_state(WorkerState::Discovering);
        let discovered = discovery::discover(
            source.clone(),
            storage.clone(),
            source_id,
            order,
            lease_seconds,
            refresh_interval,
            retry.clone(),
            shutdown.clone(),
            concurrency,
            progress.clone(),
        )
        .await?;
        tracing::info!(
            step = "discovery",
            discovered,
            "walked the Source's listings"
        );
        if shutdown.requested() {
            break;
        }

        let deadline = Instant::now() + refresh_interval;
        let mut fetching_again = true;
        while fetching_again {
            heartbeat.set_state(WorkerState::Fetching);
            // Taken before the phase, because the Fetch can outlive a budget
            // change and sampling it after try_join would miss that change.
            let changes = progress.budget_changes();
            let fetching = Arc::new(AtomicBool::new(true));
            let fetch_done = fetching.clone();
            let (fetched, downloaded) = tokio::try_join!(
                async {
                    let result = fetch::fetch(
                        source.clone(),
                        storage.clone(),
                        source_id,
                        order,
                        lease_seconds,
                        retry.clone(),
                        recheck_age,
                        deadline,
                        shutdown.clone(),
                        concurrency,
                        progress.clone(),
                    )
                    .await;
                    fetch_done.store(false, Ordering::SeqCst);
                    result
                },
                download::download(
                    source.clone(),
                    storage.clone(),
                    source_id,
                    lease_seconds,
                    retry.clone(),
                    deadline,
                    fetching,
                    shutdown.clone(),
                    progress.clone(),
                    concurrency,
                )
            )?;
            tracing::info!(
                step = "fetch",
                fetched,
                downloaded,
                "fetched the Image Collections and stored their Images' Renditions"
            );
            heartbeat.set_state(WorkerState::WaitingForRefresh);
            if first {
                tracing::info!(step = "ready", "waiting for the next Refresh or a stop");
                first = false;
            }
            fetching_again = false;
            if shutdown.requested() {
                break;
            }
            // Fetch and downloads stop at the Refresh deadline, so the next walk
            // starts on schedule. An Admin raising or clearing the Storage Budget
            // within the interval resumes the queued downloads at once.
            while Instant::now() < deadline && !shutdown.requested() {
                if progress.budget_changes() != changes && !progress.budget_blocked() {
                    fetching_again = true;
                    break;
                }
                shutdown.pause(shutdown::POLL).await;
            }
        }
        if shutdown.requested() {
            break;
        }

        // A queue that drained first waits for its due; a stale listing walks
        // again now.
        if storage
            .stale_listings(source_id, &listing_keys, refresh_interval.as_secs_f64())
            .await?
            .is_empty()
        {
            let wait = deadline.saturating_duration_since(Instant::now());
            shutdown.pause(wait).await;
        }
        if shutdown.requested() {
            break;
        }
    }

    reporter.finish().await?;
    heartbeats.finish().await;
    Ok(())
}

/// Connect, apply the migrations and ensure the bucket, which all need the
/// services to answer. Trade-off: retries until it connects, so a wrong setting
/// waits forever instead of failing; the log says which one.
async fn open_storage(settings: &Settings) -> Result<Storage> {
    let storage = Storage::connect(settings).await?;

    tracing::info!(step = "migrate", "applying the embedded migrations");
    storage.migrate().await?;

    tracing::info!(
        step = "bucket",
        bucket = settings.s3_bucket,
        "ensuring the bucket"
    );
    storage.ensure_bucket().await?;
    Ok(storage)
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

fn attempts(name: &str, default: i32) -> Result<i32> {
    let value = std::env::var(name).unwrap_or_else(|_| default.to_string());
    let attempts = value
        .parse::<i32>()
        .with_context(|| format!("{name} is not a whole number: {value}"))?;
    if attempts < 1 {
        bail!("{name} must be at least 1: {value}");
    }
    Ok(attempts)
}

/// `RUNWAY_CRAWL_ORDER` and `RUNWAY_CRAWL_SEED`, which order the work the
/// Worker enqueues from now on.
fn crawl_order() -> Result<CrawlOrder> {
    let seed = or_default("RUNWAY_CRAWL_SEED", "0");
    let seed = seed
        .parse::<u64>()
        .with_context(|| format!("RUNWAY_CRAWL_SEED is not a u64: {seed}"))?;
    let value = or_default("RUNWAY_CRAWL_ORDER", "oldest");
    let order = CrawlOrder::parse(&value, seed)?;
    tracing::info!(step = "order", order = value, seed, "the Crawl Order");
    Ok(order)
}

fn duration(name: &str, default: &str) -> Result<Duration> {
    let value = std::env::var(name).unwrap_or_else(|_| default.to_string());
    let duration = humantime::parse_duration(&value)
        .with_context(|| format!("{name} is not a duration: {value}"))?;
    if duration.is_zero() {
        bail!("{name} must be longer than zero: {value}");
    }
    Ok(duration)
}

/// A whole number of at least one, such as `RUNWAY_CONCURRENCY`.
fn count(name: &str, default: u32) -> Result<u32> {
    let value = std::env::var(name).unwrap_or_else(|_| default.to_string());
    let count = value
        .parse::<u32>()
        .with_context(|| format!("{name} is not a whole number: {value}"))?;
    if count < 1 {
        bail!("{name} must be at least 1: {value}");
    }
    Ok(count)
}

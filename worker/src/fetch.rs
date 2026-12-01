//! Fetch: read each discovered Image Collection's page and store its Images.

use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use runway_storage::Storage;
use tokio::task::JoinSet;

use crate::order::CrawlOrder;
use crate::progress::Progress;
use crate::retry::Retry;
use crate::shutdown::{POLL, Shutdown};
use crate::source::Source;

// The crawl's settings and the Shutdown handle, one over the lint's limit.
#[allow(clippy::too_many_arguments)]
pub async fn fetch<S: Source + Clone + Send + Sync + 'static>(
    source: S,
    storage: Storage,
    source_id: i16,
    order: CrawlOrder,
    lease_seconds: f64,
    retry: Retry,
    recheck_age: Duration,
    deadline: Instant,
    shutdown: Shutdown,
    concurrency: u32,
    progress: Progress,
) -> Result<usize> {
    if shutdown.requested() {
        return Ok(0);
    }
    let listings = source
        .listings()
        .iter()
        .map(|listing| listing.key)
        .collect::<Vec<_>>();
    if !storage.has_completed_walks(source_id, &listings).await? {
        tracing::info!("not fetching: Discovery has not walked every listing yet");
        return Ok(0);
    }

    let retried = storage
        .retry_failed_image_collection_fetches(source_id)
        .await?;
    if retried > 0 {
        tracing::info!(retries = retried, "enqueued the failed Fetches again");
    }

    let due = storage
        .due_image_collection_rechecks(source_id, recheck_age.as_secs_f64())
        .await?;
    let mut rechecks = 0;
    for recheck in due {
        let order_key = order.key(source.name(), &recheck.source_ref, recheck.season);
        if storage
            .enqueue_image_collection_recheck(source_id, &recheck.source_ref, order_key)
            .await?
        {
            rechecks += 1;
        }
    }
    if rechecks > 0 {
        tracing::info!(rechecks, "enqueued the stale Image Collection rechecks");
    }

    let mut tasks = JoinSet::new();
    for _ in 0..concurrency {
        tasks.spawn(fetch_collections(
            source.clone(),
            storage.clone(),
            source_id,
            lease_seconds,
            retry.clone(),
            deadline,
            shutdown.clone(),
            progress.clone(),
        ));
    }
    let mut fetched = 0;
    while let Some(task) = tasks.join_next().await {
        fetched += task.context("a Fetch task")??;
    }
    Ok(fetched)
}

#[allow(clippy::too_many_arguments)] // the crawl's settings and the shared deadline
async fn fetch_collections<S: Source>(
    source: S,
    storage: Storage,
    source_id: i16,
    lease_seconds: f64,
    retry: Retry,
    deadline: Instant,
    mut shutdown: Shutdown,
    progress: Progress,
) -> Result<usize> {
    let mut fetched = 0;
    loop {
        if shutdown.requested() || Instant::now() >= deadline {
            break;
        }
        // A pause lets the Fetch in flight finish and claims no new one.
        if progress.paused() {
            shutdown.pause(POLL).await;
            continue;
        }
        let Some(work) = storage
            .claim_image_collection_fetch(source_id, lease_seconds)
            .await?
        else {
            // Another task may still hold a lease on the last Fetch.
            if !storage.pending_image_collection_fetches(source_id).await? {
                break;
            }
            shutdown.pause(POLL).await;
            continue;
        };

        match shutdown
            .run(fetch_one(
                &source,
                &storage,
                source_id,
                &work.source_url,
                &work.source_ref,
                work.order_key,
                &progress,
            ))
            .await
        {
            None => {
                storage.release_image_collection_fetch(work.id).await?;
                break;
            }
            Some(Ok(())) => {
                storage.complete_image_collection_fetch(work.id).await?;
                fetched += 1;
            }
            Some(Err(err)) => {
                tracing::warn!(
                    image_collection = %work.source_ref,
                    error = format!("{err:#}"),
                    "Image Collection Fetch failed"
                );
                let failed = storage
                    .fail_image_collection_fetch(
                        work.id,
                        &format!("{err:#}"),
                        retry.max_attempts,
                        retry.delay(work.attempts).as_secs_f64(),
                    )
                    .await?;
                progress.fetch_failed(failed);
            }
        }
    }
    Ok(fetched)
}

async fn fetch_one<S: Source>(
    source: &S,
    storage: &Storage,
    source_id: i16,
    image_collection_url: &str,
    image_collection_ref: &str,
    order_key: i64,
    progress: &Progress,
) -> Result<()> {
    let url = source.image_collection_page_url(image_collection_url);
    let body = source.fetch(&url).await?;
    let page = source.parse_image_collection(&url, &body)?;
    let enqueued = storage
        .apply_image_collection_images(
            source_id,
            image_collection_ref,
            page.reported_count,
            order_key,
            &page.images,
        )
        .await?;
    progress.downloads_enqueued(enqueued);
    Ok(())
}

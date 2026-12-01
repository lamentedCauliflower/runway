//! Discovery: walk a Source's listings page by page and store every row.

use std::time::Duration;

use anyhow::{Context, Result};
use runway_storage::Storage;
use tokio::task::JoinSet;

use crate::order::CrawlOrder;
use crate::progress::Progress;
use crate::retry::Retry;
use crate::shutdown::{POLL, Shutdown};
use crate::source::Source;

/// Walk the Source's listings with `concurrency` pages in flight at once; the
/// Source's own Politeness decides how many of them may reach it.
#[allow(clippy::too_many_arguments)] // the crawl's settings, as the other pools take them
pub async fn discover<S: Source + Clone + Send + Sync + 'static>(
    source: S,
    storage: Storage,
    source_id: i16,
    order: CrawlOrder,
    lease_seconds: f64,
    refresh_interval: Duration,
    retry: Retry,
    shutdown: Shutdown,
    concurrency: u32,
    progress: Progress,
) -> Result<usize> {
    if shutdown.requested() {
        return Ok(0);
    }
    let listings = source.listings();
    let keys = listings
        .iter()
        .map(|listing| listing.key)
        .collect::<Vec<_>>();
    // A walk already pending is the one to resume, not a new one.
    let pending = storage.pending_listing_page_urls(source_id).await?;
    let mut walking = pending
        .iter()
        .filter_map(|url| source.listing_of(url))
        .collect::<Vec<_>>();
    let stale = storage
        .stale_listings(source_id, &keys, refresh_interval.as_secs_f64())
        .await?;
    for listing in &listings {
        if stale.iter().any(|key| key == listing.key) && !walking.contains(&listing.key) {
            storage
                .enqueue_listing_page(source_id, &listing.first_page_url)
                .await?;
            walking.push(listing.key);
        }
    }

    let mut tasks = JoinSet::new();
    for _ in 0..concurrency {
        tasks.spawn(discover_pages(
            source.clone(),
            storage.clone(),
            source_id,
            order,
            lease_seconds,
            retry.clone(),
            shutdown.clone(),
            progress.clone(),
        ));
    }
    let mut discovered = 0;
    while let Some(task) = tasks.join_next().await {
        discovered += task.context("a Discovery task")??;
    }

    record_completed_walks(&source, &storage, source_id, &walking).await?;
    Ok(discovered)
}

#[allow(clippy::too_many_arguments)] // the crawl's settings, as `discover` takes them
async fn discover_pages<S: Source>(
    source: S,
    storage: Storage,
    source_id: i16,
    order: CrawlOrder,
    lease_seconds: f64,
    retry: Retry,
    mut shutdown: Shutdown,
    progress: Progress,
) -> Result<usize> {
    let mut discovered = 0;
    loop {
        if shutdown.requested() {
            break;
        }
        // A pause lets the page in flight finish and claims no new one.
        if progress.paused() {
            shutdown.pause(POLL).await;
            continue;
        }
        let Some(page) = storage.claim_listing_page(source_id, lease_seconds).await? else {
            // Another task may still hold the lease on a page, or a backoff
            // may end; a stop request ends the wait at once.
            if !storage.pending_listing_pages(source_id).await? {
                break;
            }
            shutdown.pause(POLL).await;
            continue;
        };

        match shutdown
            .run(walk_page(
                &source,
                &storage,
                source_id,
                order,
                &page.url,
                &mut discovered,
            ))
            .await
        {
            None => {
                storage.release_listing_page(page.id).await?;
                break;
            }
            Some(Ok(())) => storage.complete_listing_page(page.id).await?,
            Some(Err(err)) => {
                tracing::warn!(
                    page = %page.url,
                    error = format!("{err:#}"),
                    "listing page failed"
                );
                let failed = storage
                    .fail_listing_page(
                        page.id,
                        &format!("{err:#}"),
                        retry.max_attempts,
                        retry.delay(page.attempts).as_secs_f64(),
                    )
                    .await?;
                progress.listing_page_failed(failed);
            }
        }
    }
    Ok(discovered)
}

async fn walk_page<S: Source>(
    source: &S,
    storage: &Storage,
    source_id: i16,
    order: CrawlOrder,
    url: &str,
    discovered: &mut usize,
) -> Result<()> {
    let body = source.fetch(url).await?;
    let page = source.parse_listing(url, &body)?;

    for descriptor in &page.image_collections {
        let order_key = order.key(source.name(), &descriptor.source_ref, descriptor.season);
        storage
            .discover_image_collection(source_id, descriptor, order_key)
            .await?;
        *discovered += 1;
    }

    // Enqueue the rest of the walk before the page is marked done, so a gap
    // cannot make the listing look finished in between.
    for further_page in &page.further_pages {
        storage
            .enqueue_listing_page(source_id, further_page)
            .await?;
    }
    Ok(())
}

/// A listing's walk is complete when none of its pages is pending any more.
async fn record_completed_walks<S: Source>(
    source: &S,
    storage: &Storage,
    source_id: i16,
    walking: &[&str],
) -> Result<()> {
    if walking.is_empty() {
        return Ok(());
    }
    let pending = storage.pending_listing_page_urls(source_id).await?;
    for listing in walking {
        let waiting = pending
            .iter()
            .any(|url| source.listing_of(url) == Some(*listing));
        if !waiting {
            storage.record_listing_walk(source_id, listing).await?;
            tracing::info!(
                step = "discovery",
                listing = *listing,
                "listing walk completed"
            );
        }
    }
    Ok(())
}

//! Discovery: walk a Source's listings page by page and store every row.

use anyhow::{Context, Result};
use runway_storage::Gender;
use tokio::task::JoinSet;

use crate::crawl::Crawl;
use crate::shutdown::POLL;
use crate::source::Source;

/// Walk the Source's listings with the crawl's `concurrency` pages in flight at
/// once; the Source's own Politeness decides how many of them may reach it.
pub async fn discover<S: Source + Clone + Send + Sync + 'static>(
    crawl: &Crawl<S>,
) -> Result<usize> {
    if crawl.shutdown.requested() {
        return Ok(0);
    }
    let listings = crawl.source.listings();
    let keys = listings
        .iter()
        .map(|listing| listing.key.as_str())
        .collect::<Vec<_>>();
    // A walk already pending is the one to resume, not a new one.
    let pending = crawl
        .storage
        .pending_listing_page_urls(crawl.source_id)
        .await?;
    let mut walking = pending
        .iter()
        .filter_map(|url| crawl.source.listing_of(url))
        .collect::<Vec<_>>();
    let stale = crawl
        .storage
        .stale_listings(crawl.source_id, &keys, crawl.refresh_interval.as_secs_f64())
        .await?;
    for listing in &listings {
        if stale.iter().any(|key| key == listing.key.as_str()) && !walking.contains(&listing.key) {
            crawl
                .storage
                .enqueue_listing_page(crawl.source_id, &listing.first_page_url)
                .await?;
            walking.push(listing.key);
        }
    }

    let mut tasks = JoinSet::new();
    for _ in 0..crawl.concurrency {
        tasks.spawn(discover_pages(crawl.clone()));
    }
    let mut discovered = 0;
    while let Some(task) = tasks.join_next().await {
        discovered += task.context("a Discovery task")??;
    }

    record_completed_walks(crawl, &walking).await?;
    Ok(discovered)
}

async fn discover_pages<S: Source>(crawl: Crawl<S>) -> Result<usize> {
    let mut shutdown = crawl.shutdown.clone();
    let mut discovered = 0;
    loop {
        if shutdown.requested() {
            break;
        }
        // A pause lets the page in flight finish and claims no new one.
        if crawl.progress.paused() {
            shutdown.pause(POLL).await;
            continue;
        }
        let Some(page) = crawl
            .storage
            .claim_listing_page(crawl.source_id, crawl.lease_seconds)
            .await?
        else {
            // Another task may still hold the lease on a page, or a backoff
            // may end; a stop request ends the wait at once.
            if !crawl.storage.pending_listing_pages(crawl.source_id).await? {
                break;
            }
            shutdown.pause(POLL).await;
            continue;
        };

        match shutdown
            .run(walk_page(&crawl, &page.url, &mut discovered))
            .await
        {
            None => {
                crawl.storage.release_listing_page(page.id).await?;
                break;
            }
            Some(Ok(())) => crawl.storage.complete_listing_page(page.id).await?,
            Some(Err(err)) => {
                tracing::warn!(
                    page = %page.url,
                    error = format!("{err:#}"),
                    "listing page failed"
                );
                let failed = crawl
                    .storage
                    .fail_listing_page(
                        page.id,
                        &format!("{err:#}"),
                        crawl.retry.max_attempts,
                        crawl.retry.delay(page.attempts).as_secs_f64(),
                    )
                    .await?;
                crawl.progress.listing_page_failed(failed);
            }
        }
    }
    Ok(discovered)
}

async fn walk_page<S: Source>(crawl: &Crawl<S>, url: &str, discovered: &mut usize) -> Result<()> {
    let body = crawl.source.fetch(url).await?;
    let page = crawl.source.parse_listing(url, &body)?;

    for descriptor in &page.image_collections {
        let order_key = crawl.order.key(
            crawl.source.name(),
            &descriptor.source_ref,
            descriptor.season,
        );
        crawl
            .storage
            .discover_image_collection(crawl.source_id, descriptor, order_key)
            .await?;
        *discovered += 1;
    }

    // Enqueue the rest of the walk before the page is marked done, so a gap
    // cannot make the listing look finished in between.
    for further_page in &page.further_pages {
        crawl
            .storage
            .enqueue_listing_page(crawl.source_id, further_page)
            .await?;
    }
    Ok(())
}

/// A listing's walk is complete when none of its pages is pending any more.
async fn record_completed_walks<S: Source>(crawl: &Crawl<S>, walking: &[Gender]) -> Result<()> {
    if walking.is_empty() {
        return Ok(());
    }
    let pending = crawl
        .storage
        .pending_listing_page_urls(crawl.source_id)
        .await?;
    for listing in walking {
        let waiting = pending
            .iter()
            .any(|url| crawl.source.listing_of(url) == Some(*listing));
        if !waiting {
            crawl
                .storage
                .record_listing_walk(crawl.source_id, listing.as_str())
                .await?;
            tracing::info!(
                step = "discovery",
                listing = listing.as_str(),
                "listing walk completed"
            );
        }
    }
    Ok(())
}

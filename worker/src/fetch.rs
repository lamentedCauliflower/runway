//! Fetch: read each discovered Image Collection's page and store its Images.

use std::time::Instant;

use anyhow::{Context, Result};
use runway_storage::ImageCollectionFetchWork;
use tokio::task::JoinSet;

use crate::crawl::Crawl;
use crate::shutdown::POLL;
use crate::source::Source;

pub async fn fetch<S: Source + Clone + Send + Sync + 'static>(
    crawl: &Crawl<S>,
    deadline: Instant,
) -> Result<usize> {
    if crawl.shutdown.requested() {
        return Ok(0);
    }
    let listings = crawl
        .source
        .listings()
        .iter()
        .map(|listing| listing.key.as_str())
        .collect::<Vec<_>>();
    if !crawl
        .storage
        .has_completed_walks(crawl.source_id, &listings)
        .await?
    {
        tracing::info!("not fetching: Discovery has not walked every listing yet");
        return Ok(0);
    }

    let retried = crawl
        .storage
        .retry_failed_image_collection_fetches(crawl.source_id)
        .await?;
    if retried > 0 {
        tracing::info!(retries = retried, "enqueued the failed Fetches again");
    }

    let due = crawl
        .storage
        .due_image_collection_rechecks(crawl.source_id, crawl.recheck_age.as_secs_f64())
        .await?;
    let mut rechecks = 0;
    for recheck in due {
        let order_key = crawl
            .order
            .key(crawl.source.name(), &recheck.source_ref, recheck.season);
        if crawl
            .storage
            .enqueue_image_collection_recheck(crawl.source_id, &recheck.source_ref, order_key)
            .await?
        {
            rechecks += 1;
        }
    }
    if rechecks > 0 {
        tracing::info!(rechecks, "enqueued the stale Image Collection rechecks");
    }

    let mut tasks = JoinSet::new();
    for _ in 0..crawl.concurrency {
        tasks.spawn(fetch_collections(crawl.clone(), deadline));
    }
    let mut fetched = 0;
    while let Some(task) = tasks.join_next().await {
        fetched += task.context("a Fetch task")??;
    }
    Ok(fetched)
}

async fn fetch_collections<S: Source>(crawl: Crawl<S>, deadline: Instant) -> Result<usize> {
    let mut shutdown = crawl.shutdown.clone();
    let mut fetched = 0;
    loop {
        if shutdown.requested() || Instant::now() >= deadline {
            break;
        }
        // A pause lets the Fetch in flight finish and claims no new one.
        if crawl.progress.paused() {
            shutdown.pause(POLL).await;
            continue;
        }
        let Some(work) = crawl
            .storage
            .claim_image_collection_fetch(crawl.source_id, crawl.lease_seconds)
            .await?
        else {
            // Another task may still hold a lease on the last Fetch.
            if !crawl
                .storage
                .pending_image_collection_fetches(crawl.source_id)
                .await?
            {
                break;
            }
            shutdown.pause(POLL).await;
            continue;
        };

        match shutdown.run(fetch_one(&crawl, &work)).await {
            None => {
                crawl
                    .storage
                    .release_image_collection_fetch(work.id)
                    .await?;
                break;
            }
            Some(Ok(())) => {
                crawl
                    .storage
                    .complete_image_collection_fetch(work.id)
                    .await?;
                fetched += 1;
            }
            Some(Err(err)) => {
                tracing::warn!(
                    image_collection = %work.source_ref,
                    error = format!("{err:#}"),
                    "Image Collection Fetch failed"
                );
                let failed = crawl
                    .storage
                    .fail_image_collection_fetch(
                        work.id,
                        &format!("{err:#}"),
                        crawl.retry.max_attempts,
                        crawl.retry.delay(work.attempts).as_secs_f64(),
                    )
                    .await?;
                crawl.progress.fetch_failed(failed);
            }
        }
    }
    Ok(fetched)
}

async fn fetch_one<S: Source>(crawl: &Crawl<S>, work: &ImageCollectionFetchWork) -> Result<()> {
    let url = crawl.source.image_collection_page_url(&work.source_url);
    let body = crawl.source.fetch(&url).await?;
    let page = crawl.source.parse_image_collection(&url, &body)?;
    let enqueued = crawl
        .storage
        .apply_image_collection_images(
            crawl.source_id,
            &work.source_ref,
            page.reported_count,
            work.order_key,
            &page.images,
        )
        .await?;
    crawl.progress.downloads_enqueued(enqueued);
    Ok(())
}

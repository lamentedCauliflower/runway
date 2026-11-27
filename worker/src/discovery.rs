//! Discovery: walk a Source's listings one page at a time and store every row.

use anyhow::Result;
use runway_storage::Storage;

use crate::source::Source;

/// Long enough that another task does not take a page this one is fetching.
/// The setting that makes this configurable comes with the retry ticket.
const LEASE_SECONDS: f64 = 300.0;

pub async fn discover<S: Source>(source: &S, storage: &Storage, source_id: i16) -> Result<usize> {
    for listing in source.listings() {
        storage
            .enqueue_listing_page(source_id, &listing.first_page_url)
            .await?;
    }

    let mut discovered = 0;
    loop {
        record_completed_walks(source, storage, source_id).await?;
        let Some(page) = storage.claim_listing_page(source_id, LEASE_SECONDS).await? else {
            break;
        };

        match walk_page(source, storage, source_id, &page.url, &mut discovered).await {
            Ok(()) => storage.complete_listing_page(page.id).await?,
            Err(err) => {
                tracing::warn!(
                    page = %page.url,
                    error = format!("{err:#}"),
                    "listing page failed"
                );
                storage
                    .fail_listing_page(page.id, &format!("{err:#}"))
                    .await?;
            }
        }
    }

    record_completed_walks(source, storage, source_id).await?;
    Ok(discovered)
}

async fn walk_page<S: Source>(
    source: &S,
    storage: &Storage,
    source_id: i16,
    url: &str,
    discovered: &mut usize,
) -> Result<()> {
    let body = source.fetch(url).await?;
    let page = source.parse_listing(url, &body)?;

    for descriptor in &page.image_collections {
        storage
            .discover_image_collection(source_id, descriptor)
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
) -> Result<()> {
    let pending = storage.pending_listing_page_urls(source_id).await?;
    for listing in source.listings() {
        let waiting = pending
            .iter()
            .any(|url| source.listing_of(url) == Some(listing.key));
        if !waiting {
            storage.record_listing_walk(source_id, listing.key).await?;
        }
    }
    Ok(())
}

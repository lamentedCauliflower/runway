//! Fetch: read each discovered Image Collection's page and store its Images.

use anyhow::Result;
use runway_storage::Storage;

use crate::source::Source;

/// Long enough that another task does not take a Fetch this one is reading.
/// The setting that makes this configurable comes with the retry ticket.
const LEASE_SECONDS: f64 = 300.0;

pub async fn fetch<S: Source>(source: &S, storage: &Storage, source_id: i16) -> Result<usize> {
    let listings = source
        .listings()
        .iter()
        .map(|listing| listing.key)
        .collect::<Vec<_>>();
    if !storage.has_completed_walks(source_id, &listings).await? {
        tracing::info!("not fetching: Discovery has not walked every listing yet");
        return Ok(0);
    }

    let mut fetched = 0;
    loop {
        let Some(work) = storage
            .claim_image_collection_fetch(source_id, LEASE_SECONDS)
            .await?
        else {
            break;
        };

        match fetch_one(
            source,
            storage,
            source_id,
            &work.source_url,
            &work.source_ref,
        )
        .await
        {
            Ok(()) => {
                storage.complete_image_collection_fetch(work.id).await?;
                fetched += 1;
            }
            Err(err) => {
                tracing::warn!(
                    image_collection = %work.source_ref,
                    error = format!("{err:#}"),
                    "Image Collection Fetch failed"
                );
                storage
                    .fail_image_collection_fetch(work.id, &format!("{err:#}"))
                    .await?;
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
) -> Result<()> {
    let url = source.image_collection_page_url(image_collection_url);
    let body = source.fetch(&url).await?;
    let page = source.parse_image_collection(&url, &body)?;
    storage
        .apply_image_collection_images(
            source_id,
            image_collection_ref,
            page.reported_count,
            &page.images,
        )
        .await
}

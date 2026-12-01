//! Download: store each queued Image's full Rendition and the thumbnail we
//! make from it.

use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::{Context, Result};
use image::{DynamicImage, GenericImageView, ImageFormat, imageops::FilterType};
use runway_storage::{ImageDownloadWork, RenditionKind, Storage};
use tokio::task::JoinSet;

use crate::progress::Progress;
use crate::retry::Retry;
use crate::shutdown::{POLL, Shutdown};
use crate::source::Source;

const THUMBNAIL_LONGEST_SIDE: u32 = 512;

struct DecodedImage {
    image: DynamicImage,
    content_type: String,
}

struct Thumbnail {
    bytes: Vec<u8>,
    width: i32,
    height: i32,
}

#[allow(clippy::too_many_arguments)]
pub async fn download<S: Source + Clone + Send + Sync + 'static>(
    source: S,
    storage: Storage,
    source_id: i16,
    lease_seconds: f64,
    retry: Retry,
    deadline: Instant,
    fetching: Arc<AtomicBool>,
    shutdown: Shutdown,
    progress: Progress,
    concurrency: u32,
) -> Result<usize> {
    let retried = storage.retry_failed_image_downloads(source_id).await?;
    if retried > 0 {
        tracing::info!(
            retries = retried,
            "enqueued the failed Image downloads again"
        );
        progress.downloads_enqueued(retried);
    }
    let mut tasks = JoinSet::new();
    for _ in 0..concurrency {
        tasks.spawn(download_images(
            source.clone(),
            storage.clone(),
            source_id,
            lease_seconds,
            retry.clone(),
            deadline,
            fetching.clone(),
            shutdown.clone(),
            progress.clone(),
        ));
    }
    let mut downloaded = 0;
    while let Some(task) = tasks.join_next().await {
        downloaded += task.context("a Download task")??;
    }
    Ok(downloaded)
}

#[allow(clippy::too_many_arguments)]
async fn download_images<S: Source>(
    source: S,
    storage: Storage,
    source_id: i16,
    lease_seconds: f64,
    retry: Retry,
    deadline: Instant,
    fetching: Arc<AtomicBool>,
    mut shutdown: Shutdown,
    progress: Progress,
) -> Result<usize> {
    let mut downloaded = 0;
    loop {
        if shutdown.requested() || Instant::now() >= deadline {
            break;
        }
        // A pause lets the download in flight finish and claims no new one.
        if progress.paused() {
            shutdown.pause(POLL).await;
            continue;
        }
        // Checked before every claim, so no download starts past the budget.
        if progress.budget_blocked() {
            break;
        }
        let Some(work) = storage
            .claim_image_download(source_id, lease_seconds)
            .await?
        else {
            // Another task may still hold a lease on the last download, or the
            // Fetch running beside this pool may enqueue the first one.
            if !storage.pending_image_downloads(source_id).await?
                && !fetching.load(Ordering::SeqCst)
            {
                break;
            }
            shutdown.pause(POLL).await;
            continue;
        };
        progress.download_claimed(work.was_queued);

        match shutdown
            .run(download_one(&source, &storage, &work, &progress))
            .await
        {
            None => {
                storage.release_image_download(work.id).await?;
                progress.download_released();
                break;
            }
            Some(Ok(())) => {
                storage.complete_image_download(work.id).await?;
                downloaded += 1;
            }
            Some(Err(err)) => {
                tracing::warn!(
                    image = %work.source_ref,
                    error = format!("{err:#}"),
                    "Image download failed"
                );
                let failed = storage
                    .fail_image_download(
                        work.id,
                        &format!("{err:#}"),
                        retry.max_attempts,
                        retry.delay(work.attempts).as_secs_f64(),
                    )
                    .await?;
                progress.download_try_failed(failed);
            }
        }
    }
    Ok(downloaded)
}

/// Stores the Image's two Renditions. Each new object's bytes are counted where
/// it is stored, so a download that fails after storing one still counts it.
async fn download_one<S: Source>(
    source: &S,
    storage: &Storage,
    work: &ImageDownloadWork,
    progress: &Progress,
) -> Result<()> {
    let bytes = source.fetch_bytes(&work.source_url).await?;
    let full = decode(&bytes)?;
    let stored = storage
        .store_rendition(
            work.image_id,
            RenditionKind::Full,
            &bytes,
            full.image.width() as i32,
            full.image.height() as i32,
            &full.content_type,
        )
        .await?;
    if stored.created {
        progress.image_stored();
    }
    progress.add_stored_bytes(stored.added_bytes);

    let thumbnail = thumbnail(&full.image)?;
    let stored = storage
        .store_rendition(
            work.image_id,
            RenditionKind::Thumbnail,
            &thumbnail.bytes,
            thumbnail.width,
            thumbnail.height,
            "image/jpeg",
        )
        .await?;
    progress.add_stored_bytes(stored.added_bytes);
    Ok(())
}

fn decode(bytes: &[u8]) -> Result<DecodedImage> {
    let format = image::guess_format(bytes).context("recognising the image's format")?;
    let image = image::load_from_memory_with_format(bytes, format)
        .context("decoding the image's pixels")?;
    Ok(DecodedImage {
        image,
        content_type: format.to_mime_type().to_string(),
    })
}

/// A JPEG no larger than 512 px on its longest side, with the aspect kept and
/// no upscaling.
fn thumbnail(image: &DynamicImage) -> Result<Thumbnail> {
    let (width, height) = image.dimensions();
    let (width, height) = if width.max(height) <= THUMBNAIL_LONGEST_SIDE {
        (width, height)
    } else {
        let scale = f64::from(THUMBNAIL_LONGEST_SIDE) / f64::from(width.max(height));
        (
            ((f64::from(width) * scale).round() as u32).max(1),
            ((f64::from(height) * scale).round() as u32).max(1),
        )
    };
    let thumbnail = image.resize_exact(width, height, FilterType::Lanczos3);

    let mut bytes = Vec::new();
    thumbnail
        .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Jpeg)
        .context("encoding the thumbnail as JPEG")?;
    Ok(Thumbnail {
        bytes,
        width: width as i32,
        height: height as i32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(image::RgbImage::new(width, height))
    }

    #[test]
    fn a_thumbnail_scales_the_longest_side_to_512() {
        let thumbnail = thumbnail(&jpeg(1200, 800)).expect("the thumbnail is made");
        assert_eq!((thumbnail.width, thumbnail.height), (512, 341));
        assert_eq!(
            image::load_from_memory(&thumbnail.bytes)
                .expect("the thumbnail is a decodable JPEG")
                .dimensions(),
            (512, 341)
        );
    }

    #[test]
    fn a_thumbnail_is_never_upscaled() {
        let thumbnail = thumbnail(&jpeg(300, 200)).expect("the thumbnail is made");
        assert_eq!((thumbnail.width, thumbnail.height), (300, 200));
    }
}

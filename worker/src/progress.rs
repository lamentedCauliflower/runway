//! Progress logs: one JSON line per `RUNWAY_PROGRESS_INTERVAL`.
//!
//! The counts that would scan a large table are running figures, seeded once
//! at startup: the bytes stored, the Images with a full Rendition, and the
//! Image download queue. The small tables are counted on each progress line,
//! and the Heartbeat reuses those counts instead of counting again.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use runway_storage::{Bytes, ProgressCounts, SourceId, Storage};
use tokio::task::JoinHandle;

use crate::politeness::Politeness;

/// The figures the progress line logs, and the Heartbeat reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Figures {
    pub concurrency: i64,
    pub image_collections_discovered: i64,
    pub image_collections_fetched: i64,
    pub images_stored: i64,
    pub stored_bytes: Bytes,
    pub listing_pages_queued: i64,
    pub listing_pages_failed: i64,
    pub image_collection_fetches_queued: i64,
    pub image_collection_fetches_failed: i64,
    pub image_downloads_queued: i64,
    pub image_downloads_failed: i64,
}

/// The crawl's running figures, shared by every task pool.
#[derive(Debug, Clone)]
pub struct Progress {
    inner: Arc<Inner>,
}

/// What `Progress::start` needs besides the Storage.
#[derive(Debug)]
pub struct Start {
    pub source_id: SourceId,
    pub source: &'static str,
    pub politeness: Politeness,
    pub budget: Option<Bytes>,
    pub interval: Duration,
}

struct Inner {
    storage: Storage,
    source_id: SourceId,
    source: &'static str,
    politeness: Politeness,
    /// `RUNWAY_STORAGE_BUDGET`, read once at startup.
    env_budget: Option<Bytes>,
    /// The Admin's override; a negative value means none is set.
    budget_override: AtomicI64,
    /// Counts the changes to the effective Storage Budget.
    budget_changes: AtomicU64,
    /// An Admin paused this Source's crawl (migration 0011).
    paused: AtomicBool,
    images_stored: AtomicI64,
    stored_bytes: AtomicI64,
    listing_pages_failed: AtomicI64,
    image_collection_fetches_failed: AtomicI64,
    image_downloads_queued: AtomicI64,
    image_downloads_failed: AtomicI64,
    budget_reached: AtomicBool,
    /// The counts of the small tables, as of the last progress line.
    counts: Mutex<ProgressCounts>,
}

impl fmt::Debug for Inner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Progress")
            .field("source", &self.source)
            .field("source_id", &self.source_id)
            .field("politeness", &self.politeness)
            .field("budget", &self.env_budget)
            .field("counts", &self.counts)
            .finish_non_exhaustive()
    }
}

impl Progress {
    /// Seed the running figures and start the reporter. Its final line is
    /// logged by `Reporter::finish`.
    pub async fn start(storage: Storage, settings: Start) -> Result<(Self, Reporter)> {
        let Start {
            source_id,
            source,
            politeness,
            budget,
            interval,
        } = settings;
        let catalogue = storage
            .catalogue_counts(source_id)
            .await
            .with_context(|| format!("seeding the progress counts for {source}"))?;
        let counts = storage
            .progress_counts(source_id)
            .await
            .with_context(|| format!("seeding the progress counts for {source}"))?;
        let stored_bytes = storage.stored_bytes().await?;
        // The Worker cannot see the budget a previous run was given. It logs
        // the state it knows: queued downloads it will run because the stored
        // bytes are below the budget. A fresh crawl has nothing queued yet and
        // logs nothing.
        if let Some(budget) = budget
            && stored_bytes < budget
            && catalogue.image_downloads_queued > 0
        {
            tracing::info!(
                step = "budget",
                stored_bytes = stored_bytes.get(),
                budget = budget.get(),
                "the stored bytes are below the budget; queued downloads run"
            );
        }
        let progress = Self {
            inner: Arc::new(Inner {
                storage,
                source_id,
                source,
                politeness,
                env_budget: budget,
                budget_override: AtomicI64::new(-1),
                budget_changes: AtomicU64::new(0),
                paused: AtomicBool::new(false),
                images_stored: AtomicI64::new(catalogue.images_stored),
                stored_bytes: AtomicI64::new(stored_bytes.get()),
                listing_pages_failed: AtomicI64::new(catalogue.listing_pages_failed),
                image_collection_fetches_failed: AtomicI64::new(
                    catalogue.image_collection_fetches_failed,
                ),
                image_downloads_queued: AtomicI64::new(catalogue.image_downloads_queued),
                image_downloads_failed: AtomicI64::new(catalogue.image_downloads_failed),
                budget_reached: AtomicBool::new(false),
                counts: Mutex::new(counts),
            }),
        };
        let ticking = progress.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                if let Err(err) = ticking.log().await {
                    tracing::warn!(error = format!("{err:#}"), "reading progress failed");
                }
            }
        });
        Ok((progress.clone(), Reporter::new(progress, task)))
    }

    /// The running total of stored bytes, seeded from the catalogue at startup.
    pub fn stored_bytes(&self) -> Bytes {
        Bytes::new(self.inner.stored_bytes.load(Ordering::SeqCst))
            .expect("the running total of stored bytes is non-negative")
    }

    pub fn add_stored_bytes(&self, bytes: Bytes) {
        self.inner
            .stored_bytes
            .fetch_add(bytes.get(), Ordering::SeqCst);
    }

    /// One more Image has its full Rendition for the first time.
    pub fn image_stored(&self) {
        self.inner.images_stored.fetch_add(1, Ordering::SeqCst);
    }

    /// Downloads a Fetch enqueued.
    pub fn downloads_enqueued(&self, count: usize) {
        self.inner
            .image_downloads_queued
            .fetch_add(count as i64, Ordering::SeqCst);
    }

    /// A listing page has finally failed after its attempts.
    pub fn listing_page_failed(&self, failed: bool) {
        if failed {
            self.inner
                .listing_pages_failed
                .fetch_add(1, Ordering::SeqCst);
        }
    }

    /// An Image Collection Fetch has finally failed after its attempts.
    pub fn fetch_failed(&self, failed: bool) {
        if failed {
            self.inner
                .image_collection_fetches_failed
                .fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A claim took a queued unit; a reclaimed lease was not queued.
    pub fn download_claimed(&self, was_queued: bool) {
        if was_queued {
            self.inner
                .image_downloads_queued
                .fetch_sub(1, Ordering::SeqCst);
        }
    }

    /// A failed try: the unit is queued again, or it has finally failed.
    pub fn download_try_failed(&self, failed: bool) {
        if failed {
            self.inner
                .image_downloads_failed
                .fetch_add(1, Ordering::SeqCst);
        } else {
            self.inner
                .image_downloads_queued
                .fetch_add(1, Ordering::SeqCst);
        }
    }

    /// A clean stop returned a running download to its queue.
    pub fn download_released(&self) {
        self.inner
            .image_downloads_queued
            .fetch_add(1, Ordering::SeqCst);
    }

    /// The effective Storage Budget: the Admin's override when one is set,
    /// otherwise `RUNWAY_STORAGE_BUDGET`, which is `None` when unset.
    pub fn budget(&self) -> Option<Bytes> {
        match self.inner.budget_override.load(Ordering::SeqCst) {
            override_budget if override_budget >= 0 => Bytes::new(override_budget).ok(),
            _ => self.inner.env_budget,
        }
    }

    /// Apply the Admin's override: `Some` sets it, `None` clears it.
    pub fn set_budget_override(&self, budget: Option<Bytes>) {
        let value = budget.map_or(-1, Bytes::get);
        if self.inner.budget_override.swap(value, Ordering::SeqCst) != value {
            self.inner.budget_changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Changes whenever the effective Storage Budget does, so a crawl can
    /// resume downloads when an Admin raises or clears the override.
    pub fn budget_changes(&self) -> u64 {
        self.inner.budget_changes.load(Ordering::SeqCst)
    }

    /// Whether an Admin paused this Source's crawl.
    pub fn paused(&self) -> bool {
        self.inner.paused.load(Ordering::SeqCst)
    }

    pub fn set_paused(&self, paused: bool) {
        self.inner.paused.store(paused, Ordering::SeqCst);
    }

    /// Whether the budget blocks another download. The warning is logged once
    /// per time the budget is reached.
    pub fn budget_blocked(&self) -> bool {
        let Some(budget) = self.budget() else {
            self.inner.budget_reached.store(false, Ordering::SeqCst);
            return false;
        };
        let stored = self.stored_bytes();
        if stored < budget {
            self.inner.budget_reached.store(false, Ordering::SeqCst);
            return false;
        }
        if !self.inner.budget_reached.swap(true, Ordering::SeqCst) {
            tracing::warn!(
                stored_bytes = stored.get(),
                budget = budget.get(),
                "Storage Budget reached; downloads stay queued"
            );
        }
        true
    }

    /// The figures as of the last progress line. The Heartbeat reports them
    /// without counting a table.
    pub fn figures(&self) -> Figures {
        let counts = self
            .inner
            .counts
            .lock()
            .expect("the cached progress counts")
            .clone();
        Figures {
            concurrency: i64::from(self.inner.politeness.limit()),
            image_collections_discovered: counts.image_collections_discovered,
            image_collections_fetched: counts.image_collections_fetched,
            images_stored: self.inner.images_stored.load(Ordering::SeqCst),
            stored_bytes: self.stored_bytes(),
            listing_pages_queued: counts.listing_pages_queued,
            listing_pages_failed: self.inner.listing_pages_failed.load(Ordering::SeqCst),
            image_collection_fetches_queued: counts.image_collection_fetches_queued,
            image_collection_fetches_failed: self
                .inner
                .image_collection_fetches_failed
                .load(Ordering::SeqCst),
            image_downloads_queued: self.inner.image_downloads_queued.load(Ordering::SeqCst),
            image_downloads_failed: self.inner.image_downloads_failed.load(Ordering::SeqCst),
        }
    }

    /// One structured progress line, with each figure in its own field.
    pub async fn log(&self) -> Result<()> {
        let counts = self
            .inner
            .storage
            .progress_counts(self.inner.source_id)
            .await?;
        *self
            .inner
            .counts
            .lock()
            .expect("the cached progress counts") = counts.clone();
        tracing::info!(
            step = "progress",
            source = self.inner.source,
            image_collections_discovered = counts.image_collections_discovered,
            image_collections_fetched = counts.image_collections_fetched,
            images_stored = self.inner.images_stored.load(Ordering::SeqCst),
            stored_bytes = self.stored_bytes().get(),
            budget = self.budget().map(Bytes::get),
            concurrency = self.inner.politeness.limit(),
            listing_pages_queued = counts.listing_pages_queued,
            listing_pages_failed = self.inner.listing_pages_failed.load(Ordering::SeqCst),
            image_collection_fetches_queued = counts.image_collection_fetches_queued,
            image_collection_fetches_failed = self
                .inner
                .image_collection_fetches_failed
                .load(Ordering::SeqCst),
            image_downloads_queued = self.inner.image_downloads_queued.load(Ordering::SeqCst),
            image_downloads_failed = self.inner.image_downloads_failed.load(Ordering::SeqCst),
            "crawl progress"
        );
        Ok(())
    }
}

/// Owns the reporter task. Dropping it stops the reporter; `finish` also logs
/// the crawl's last progress line.
#[derive(Debug)]
pub struct Reporter {
    progress: Progress,
    task: Option<JoinHandle<()>>,
}

impl Reporter {
    fn new(progress: Progress, task: JoinHandle<()>) -> Self {
        Self {
            progress,
            task: Some(task),
        }
    }

    pub async fn finish(mut self) -> Result<()> {
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.progress.log().await
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

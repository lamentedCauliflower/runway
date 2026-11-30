//! The Heartbeat: a Postgres row each Worker instance refreshes, so the Admin
//! Console can tell whether it is alive and what it is doing (migration 0010).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use runway_storage::{Heartbeat as Report, Storage, WorkerState};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::progress::Progress;

#[derive(Clone)]
pub struct Heartbeat {
    inner: Arc<Inner>,
}

struct Inner {
    storage: Storage,
    instance_id: Uuid,
    source_id: i16,
    started_at: DateTime<Utc>,
    state: Mutex<WorkerState>,
    progress: Progress,
    budget: Option<i64>,
}

impl Heartbeat {
    /// Write the first Heartbeat now, then once per interval. A failed write is
    /// logged and the crawl goes on.
    pub async fn start(
        storage: Storage,
        source_id: i16,
        progress: Progress,
        budget: Option<i64>,
        interval: Duration,
    ) -> (Self, Reporter) {
        let heartbeat = Self {
            inner: Arc::new(Inner {
                storage,
                instance_id: Uuid::new_v4(),
                source_id,
                started_at: Utc::now(),
                state: Mutex::new(WorkerState::Starting),
                progress,
                budget,
            }),
        };
        heartbeat.report().await;
        let ticking = heartbeat.clone();
        let task = tokio::spawn(async move {
            loop {
                tokio::time::sleep(interval).await;
                ticking.report().await;
            }
        });
        let reporter = Reporter {
            heartbeat: heartbeat.clone(),
            task: Some(task),
        };
        (heartbeat, reporter)
    }

    pub fn set_state(&self, state: WorkerState) {
        *self.inner.state.lock().expect("the Heartbeat's state") = state;
    }

    async fn report(&self) {
        let figures = self.inner.progress.figures();
        let report = Report {
            instance_id: self.inner.instance_id,
            source_id: self.inner.source_id,
            started_at: self.inner.started_at,
            reported_at: Utc::now(),
            state: *self.inner.state.lock().expect("the Heartbeat's state"),
            concurrency: figures.concurrency,
            image_collections_discovered: figures.image_collections_discovered,
            image_collections_fetched: figures.image_collections_fetched,
            images_stored: figures.images_stored,
            stored_bytes: figures.stored_bytes,
            listing_pages_queued: figures.listing_pages_queued,
            listing_pages_failed: figures.listing_pages_failed,
            image_collection_fetches_queued: figures.image_collection_fetches_queued,
            image_collection_fetches_failed: figures.image_collection_fetches_failed,
            image_downloads_queued: figures.image_downloads_queued,
            image_downloads_failed: figures.image_downloads_failed,
        };
        if let Err(err) = self
            .inner
            .storage
            .report_heartbeat(&report, self.inner.budget)
            .await
        {
            tracing::warn!(error = format!("{err:#}"), "writing the Heartbeat failed");
        }
    }
}

/// Owns the reporter task. Dropping it stops the reporter; `finish` also
/// writes the final, `stopping` Heartbeat.
pub struct Reporter {
    heartbeat: Heartbeat,
    task: Option<JoinHandle<()>>,
}

impl Reporter {
    pub async fn finish(mut self) {
        self.heartbeat.set_state(WorkerState::Stopping);
        if let Some(task) = self.task.take() {
            task.abort();
            let _ = task.await;
        }
        self.heartbeat.report().await;
    }
}

impl Drop for Reporter {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

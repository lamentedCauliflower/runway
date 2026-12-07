//! The Heartbeat: a Postgres row each Worker instance refreshes, so the Admin
//! Console can tell whether it is alive and what it is doing (migration 0010).

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use runway_storage::{Heartbeat as Report, SourceId, Storage, WorkerState};
use tokio::task::JoinHandle;
use uuid::Uuid;

use crate::progress::Progress;

#[derive(Debug, Clone)]
pub struct Heartbeat {
    inner: Arc<Inner>,
}

struct Inner {
    storage: Storage,
    instance_id: Uuid,
    source_id: SourceId,
    started_at: DateTime<Utc>,
    state: Mutex<WorkerState>,
    progress: Progress,
}

impl fmt::Debug for Inner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Heartbeat")
            .field("instance_id", &self.instance_id)
            .field("source_id", &self.source_id)
            .field("started_at", &self.started_at)
            .field("state", &self.state)
            .field("progress", &self.progress)
            .finish_non_exhaustive()
    }
}

impl Heartbeat {
    /// Write the first Heartbeat now, then once per interval. Each write also
    /// reads the Source's pause and the Storage Budget override, so an Admin's
    /// change applies within one interval (ADR 0009). A failed read or write is
    /// logged and the crawl goes on.
    pub async fn start(
        storage: Storage,
        source_id: SourceId,
        progress: Progress,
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
        let paused = match self.inner.storage.source_paused(self.inner.source_id).await {
            Ok(paused) => paused,
            Err(err) => {
                tracing::warn!(
                    error = format!("{err:#}"),
                    "reading the Source's pause failed"
                );
                self.inner.progress.paused()
            }
        };
        match self.inner.storage.storage_budget_override().await {
            Ok(budget) => self.inner.progress.set_budget_override(budget),
            Err(err) => tracing::warn!(
                error = format!("{err:#}"),
                "reading the Storage Budget override failed"
            ),
        };
        self.inner.progress.set_paused(paused);

        let mut state = *self.inner.state.lock().expect("the Heartbeat's state");
        // A stop is final: the State an Admin's change would name no longer
        // describes what the instance is doing.
        if state != WorkerState::Stopping {
            if paused {
                state = WorkerState::Paused;
            } else if self.inner.progress.budget_blocked() {
                state = WorkerState::AtStorageBudget;
            }
        }
        let figures = self.inner.progress.figures();
        let report = Report {
            instance_id: self.inner.instance_id,
            source_id: self.inner.source_id,
            started_at: self.inner.started_at,
            reported_at: Utc::now(),
            state,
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
            .report_heartbeat(&report, self.inner.progress.budget())
            .await
        {
            tracing::warn!(error = format!("{err:#}"), "writing the Heartbeat failed");
        }
    }
}

/// Owns the reporter task. Dropping it stops the reporter; `finish` also
/// writes the final, `stopping` Heartbeat.
#[derive(Debug)]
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

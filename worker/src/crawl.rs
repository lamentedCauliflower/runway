//! The crawl's settings, taken by every pool: Discovery, Fetch and Download.

use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;

use runway_storage::{SourceId, Storage};

use crate::order::CrawlOrder;
use crate::progress::Progress;
use crate::retry::Retry;
use crate::shutdown::Shutdown;

/// The settings one pool needs to run a phase of the crawl. Passed by value,
/// with named fields, so a call site cannot swap two settings by position.
#[derive(Clone)]
pub struct Crawl<S> {
    pub source: S,
    pub storage: Storage,
    pub source_id: SourceId,
    pub order: CrawlOrder,
    pub lease: Duration,
    pub refresh_interval: Duration,
    pub retry: Retry,
    pub recheck_age: Duration,
    pub concurrency: NonZeroU32,
    pub progress: Progress,
    pub shutdown: Shutdown,
}

impl<S> fmt::Debug for Crawl<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Crawl")
            .field("source_id", &self.source_id)
            .field("order", &self.order)
            .field("lease", &self.lease)
            .field("refresh_interval", &self.refresh_interval)
            .field("retry", &self.retry)
            .field("recheck_age", &self.recheck_age)
            .field("concurrency", &self.concurrency)
            .field("progress", &self.progress)
            .field("shutdown", &self.shutdown)
            .finish_non_exhaustive()
    }
}

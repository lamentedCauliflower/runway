//! The Workers dashboard: one row per Heartbeat, each Source's queues, its
//! pause and the Storage Budget override. The HTML table refreshes itself with
//! htmx, and `/api/workers` answers the same data as JSON.

use std::time::Duration;

use axum::Json;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use runway_storage::{Bytes, Storage};
use serde::Serialize;
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::admin_routes::render;
use crate::app::AdminState;
use crate::error::{ApiError, ErrorBody};
use crate::templates::WorkersTemplate;

/// The dashboard as JSON and as the template's data.
#[derive(Debug, Serialize, ToSchema)]
pub struct Dashboard {
    /// The catalogue-wide Storage Budget an Admin set, if one is set.
    pub storage_budget_override: Option<i64>,
    pub workers: Vec<WorkerView>,
    pub sources: Vec<SourceView>,
}

/// One Worker Heartbeat row.
#[derive(Debug, Serialize, ToSchema)]
pub struct WorkerView {
    pub instance_id: String,
    pub source: String,
    pub state: String,
    pub started_at: String,
    pub last_seen_at: String,
    /// The last report is older than `RUNWAY_WORKER_DOWN_AFTER`.
    pub down: bool,
    pub concurrency: i64,
    pub images_stored: i64,
    pub stored_bytes: i64,
    pub storage_budget: Option<i64>,
    pub queues: HeartbeatQueues,
}

/// The queued and failed units the Heartbeat reports for each queue.
#[derive(Debug, Serialize, ToSchema)]
pub struct HeartbeatQueues {
    pub listing_pages: HeartbeatQueue,
    pub image_collection_fetches: HeartbeatQueue,
    pub image_downloads: HeartbeatQueue,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct HeartbeatQueue {
    pub queued: i64,
    pub failed: i64,
}

/// One Source's read-only state and the current work in its queues.
#[derive(Debug, Serialize, ToSchema)]
pub struct SourceView {
    pub source: String,
    pub paused: bool,
    pub queues: SourceQueues,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct SourceQueues {
    pub listing_pages: WorkQueue,
    pub image_collection_fetches: WorkQueue,
    pub image_downloads: WorkQueue,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct WorkQueue {
    pub queued: i64,
    pub running: i64,
    pub failed: i64,
}

/// Read the dashboard, marking a Worker down when its last report is older
/// than `down_after`.
pub(crate) async fn load(storage: &Storage, down_after: Duration) -> anyhow::Result<Dashboard> {
    let dashboard = storage.workers_dashboard().await?;
    let down_after = chrono::Duration::from_std(down_after)?;
    let cutoff = Utc::now() - down_after;
    Ok(Dashboard {
        storage_budget_override: dashboard.storage_budget_override.map(Bytes::get),
        workers: dashboard
            .workers
            .into_iter()
            .map(|worker| WorkerView {
                instance_id: worker.instance_id,
                source: worker.source,
                state: worker.state,
                started_at: worker.started_at.to_rfc3339(),
                last_seen_at: worker.last_seen_at.to_rfc3339(),
                down: worker.last_seen_at < cutoff,
                concurrency: worker.concurrency,
                images_stored: worker.images_stored,
                stored_bytes: worker.stored_bytes.get(),
                storage_budget: worker.storage_budget.map(Bytes::get),
                queues: HeartbeatQueues {
                    listing_pages: HeartbeatQueue {
                        queued: worker.listing_pages.queued,
                        failed: worker.listing_pages.failed,
                    },
                    image_collection_fetches: HeartbeatQueue {
                        queued: worker.image_collection_fetches.queued,
                        failed: worker.image_collection_fetches.failed,
                    },
                    image_downloads: HeartbeatQueue {
                        queued: worker.image_downloads.queued,
                        failed: worker.image_downloads.failed,
                    },
                },
            })
            .collect(),
        sources: dashboard
            .sources
            .into_iter()
            .map(|source| SourceView {
                source: source.source,
                paused: source.paused,
                queues: SourceQueues {
                    listing_pages: WorkQueue {
                        queued: source.listing_pages.queued,
                        running: source.listing_pages.running,
                        failed: source.listing_pages.failed,
                    },
                    image_collection_fetches: WorkQueue {
                        queued: source.image_collection_fetches.queued,
                        running: source.image_collection_fetches.running,
                        failed: source.image_collection_fetches.failed,
                    },
                    image_downloads: WorkQueue {
                        queued: source.image_downloads.queued,
                        running: source.image_downloads.running,
                        failed: source.image_downloads.failed,
                    },
                },
            })
            .collect(),
    })
}

/// `GET /workers`: the refreshing table alone, for htmx to swap in.
pub async fn partial(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    match load(&state.storage, state.worker_down_after).await {
        Ok(dashboard) => render(
            &WorkersTemplate {
                csrf_token: &admin::csrf_token(&session.token),
                dashboard: &dashboard,
                error: "",
            },
            StatusCode::OK,
        ),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

/// `GET /api/workers`: the dashboard as JSON.
#[utoipa::path(
    get,
    path = "/api/workers",
    responses(
        (status = 200, body = Dashboard),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn json(State(state): State<AdminState>) -> Response {
    match load(&state.storage, state.worker_down_after).await {
        Ok(dashboard) => Json(dashboard).into_response(),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

//! The Admin Console's failed-work pages: one queue's failed units for a
//! Source, newest first, and the retry actions that enqueue them again.

use askama::Template;
use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::http::header;
use axum::response::{IntoResponse, Response};
use runway_storage::admin::{FailedWorkPage, FailedWorkUnit, RetryFailedWorkError};
use runway_storage::{SourceId, WorkQueue, WorkUnitId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::app::AdminState;
use crate::cursor;
use crate::error::{ApiError, ErrorBody};
use crate::templates::{FailedWorkTemplate, FailedWorkView};

/// One failed unit in the JSON admin API.
#[derive(Debug, Serialize, ToSchema)]
pub struct FailedWorkItem {
    #[schema(value_type = i64)]
    pub id: WorkUnitId,
    /// The listing's URL, the Image Collection's ref or the Image's ref.
    pub reference: String,
    pub attempts: i32,
    pub last_error: String,
}

/// A page of a queue's failed units for a Source, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct FailedWorkList {
    pub items: Vec<FailedWorkItem>,
    /// The opaque cursor of the next page, or `null` on the last page.
    pub next_cursor: Option<String>,
}

/// What a retry action did.
#[derive(Debug, Serialize, ToSchema)]
pub struct RetryResult {
    pub queue: String,
    /// How many units became pending.
    pub enqueued: i64,
}

#[derive(Debug, Deserialize)]
pub struct FailedWorkQuery {
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

fn queue_label(queue: WorkQueue) -> &'static str {
    match queue {
        WorkQueue::ListingPage => "listing pages",
        WorkQueue::ImageCollectionFetch => "Image Collection Fetches",
        WorkQueue::ImageDownload => "Image downloads",
    }
}

fn parse_queue(queue: &str) -> Result<WorkQueue, ApiError> {
    WorkQueue::parse(queue).ok_or_else(ApiError::not_found)
}

async fn source_id(state: &AdminState, source: &str) -> Result<SourceId, ApiError> {
    state
        .storage
        .source_id(source)
        .await
        .map_err(|err| ApiError::internal(err.into()))?
        .ok_or_else(ApiError::not_found)
}

fn item(unit: FailedWorkUnit) -> FailedWorkItem {
    FailedWorkItem {
        id: unit.id,
        reference: unit.reference,
        attempts: unit.attempts,
        last_error: unit.last_error,
    }
}

async fn read_page(
    state: &AdminState,
    source: &str,
    queue: WorkQueue,
    query: &FailedWorkQuery,
) -> Result<(Vec<FailedWorkItem>, Option<String>), ApiError> {
    let source_id = source_id(state, source).await?;
    let page_size = crate::routes::page_size(query.page_size.as_deref())?;
    let before = query
        .cursor
        .as_deref()
        .map(cursor::decode_id)
        .transpose()?
        .map(|id| WorkUnitId::new(queue, id));
    let page: FailedWorkPage = state
        .storage
        .failed_work(source_id, queue, before, page_size)
        .await
        .map_err(|err| ApiError::internal(err.into()))?;
    let next_cursor = page.next.map(|next| cursor::encode_id(next.get()));
    Ok((page.units.into_iter().map(item).collect(), next_cursor))
}

fn page_url(source: &str, queue: WorkQueue, page_size: Option<&str>, cursor: &str) -> String {
    let mut query = Vec::new();
    if let Some(page_size) = page_size {
        query.push(("page_size", page_size));
    }
    query.push(("cursor", cursor));
    format!(
        "/sources/{source}/failed/{}?{}",
        queue.as_str(),
        serde_urlencoded::to_string(query).expect("a page URL encodes")
    )
}

fn redirect(path: String) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, path)]).into_response()
}

fn retry_error(error: RetryFailedWorkError) -> ApiError {
    match error {
        RetryFailedWorkError::NotFound => ApiError::not_found(),
        error @ RetryFailedWorkError::Database { .. } => ApiError::internal(error.into()),
    }
}

/// `GET /api/sources/{source}/failed/{queue}`: one queue's failed units.
#[utoipa::path(
    get,
    path = "/api/sources/{source}/failed/{queue}",
    params(
        ("source" = String, Path, description = "The Source's name, such as firstview."),
        ("queue" = String, Path, description = "listing_page, image_collection_fetch or image_download."),
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
    ),
    responses(
        (status = 200, body = FailedWorkList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn list_json(
    State(state): State<AdminState>,
    Path((source, queue)): Path<(String, String)>,
    Query(query): Query<FailedWorkQuery>,
) -> Result<Json<FailedWorkList>, ApiError> {
    let queue = parse_queue(&queue)?;
    let (items, next_cursor) = read_page(&state, &source, queue, &query).await?;
    Ok(Json(FailedWorkList { items, next_cursor }))
}

/// One queue's failed units, as the HTML page.
pub async fn page(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path((source, queue)): Path<(String, String)>,
    Query(query): Query<FailedWorkQuery>,
) -> Result<Response, ApiError> {
    let queue = parse_queue(&queue)?;
    let (items, next_cursor) = read_page(&state, &source, queue, &query).await?;
    let views: Vec<FailedWorkView> = items
        .into_iter()
        .map(|item| FailedWorkView {
            id: item.id,
            reference: item.reference,
            attempts: item.attempts,
            last_error: item.last_error,
        })
        .collect();
    let next_url = next_cursor
        .as_deref()
        .map(|next| page_url(&source, queue, query.page_size.as_deref(), next))
        .unwrap_or_default();
    let csrf = admin::csrf_token(&session.token);
    let template = FailedWorkTemplate {
        source: &source,
        queue: queue.as_str(),
        queue_label: queue_label(queue),
        csrf_token: &csrf,
        units: &views,
        next_url: &next_url,
    }
    .render()
    .map_err(|error| ApiError::internal(anyhow::Error::new(error)))?;
    Ok((StatusCode::OK, axum::response::Html(template)).into_response())
}

/// `POST /api/sources/{source}/failed/{queue}/retry`: retry every failed unit
/// of a queue.
#[utoipa::path(
    post,
    path = "/api/sources/{source}/failed/{queue}/retry",
    params(
        ("source" = String, Path, description = "The Source's name, such as firstview."),
        ("queue" = String, Path, description = "listing_page, image_collection_fetch or image_download."),
    ),
    responses(
        (status = 200, body = RetryResult),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn retry_all_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path((source, queue)): Path<(String, String)>,
) -> Result<Json<RetryResult>, ApiError> {
    let queue = parse_queue(&queue)?;
    let source_id = source_id(&state, &source).await?;
    let enqueued = state
        .storage
        .retry_failed_work(session.id, source_id, queue)
        .await
        .map_err(|err| ApiError::internal(err.into()))?;
    Ok(Json(RetryResult {
        queue: queue.as_str().to_string(),
        enqueued: enqueued as i64,
    }))
}

/// Retry every failed unit of a queue from the HTML form.
pub async fn retry_all_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path((source, queue)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let queue = parse_queue(&queue)?;
    let source_id = source_id(&state, &source).await?;
    state
        .storage
        .retry_failed_work(session.id, source_id, queue)
        .await
        .map_err(|err| ApiError::internal(err.into()))?;
    Ok(redirect(format!(
        "/sources/{source}/failed/{}",
        queue.as_str()
    )))
}

/// `POST /api/sources/{source}/failed/{queue}/{id}/retry`: retry one failed
/// unit.
#[utoipa::path(
    post,
    path = "/api/sources/{source}/failed/{queue}/{id}/retry",
    params(
        ("source" = String, Path, description = "The Source's name, such as firstview."),
        ("queue" = String, Path, description = "listing_page, image_collection_fetch or image_download."),
        ("id" = i64, Path, description = "The failed unit's id."),
    ),
    responses(
        (status = 200, body = RetryResult),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn retry_one_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path((source, queue, id)): Path<(String, String, String)>,
) -> Result<Json<RetryResult>, ApiError> {
    let queue = parse_queue(&queue)?;
    let source_id = source_id(&state, &source).await?;
    let id = id.parse().map_err(|_| ApiError::not_found())?;
    let enqueued = state
        .storage
        .retry_failed_work_unit(session.id, source_id, WorkUnitId::new(queue, id))
        .await
        .map_err(retry_error)?;
    Ok(Json(RetryResult {
        queue: queue.as_str().to_string(),
        enqueued: enqueued as i64,
    }))
}

/// Retry one failed unit from the HTML form.
pub async fn retry_one_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path((source, queue, id)): Path<(String, String, String)>,
) -> Result<Response, ApiError> {
    let queue = parse_queue(&queue)?;
    let source_id = source_id(&state, &source).await?;
    let id = id.parse().map_err(|_| ApiError::not_found())?;
    state
        .storage
        .retry_failed_work_unit(session.id, source_id, WorkUnitId::new(queue, id))
        .await
        .map_err(retry_error)?;
    Ok(redirect(format!(
        "/sources/{source}/failed/{}",
        queue.as_str()
    )))
}

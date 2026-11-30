//! The Catalogue API's routes.

use axum::Json;
use axum::extract::{Query, State};
use utoipa::ToSchema;

use crate::app::AppState;
use crate::cursor;
use crate::error::{ApiError, ErrorBody};

/// The default page size when `page_size` is absent.
const DEFAULT_PAGE_SIZE: i64 = 25;
/// The largest page a Client may ask for.
const MAX_PAGE_SIZE: i64 = 100;

/// One Designer in a list.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct DesignerItem {
    /// The database id, which a merged Designer's id resolves to.
    pub id: i64,
    /// The Designer's name as the catalogue stores it.
    pub name: String,
}

/// A page of Designers and where to continue.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct DesignerList {
    pub items: Vec<DesignerItem>,
    /// The opaque cursor of the next page, or `null` on the last page.
    pub next_cursor: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct PageQuery {
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

/// List the surviving, visible Designers in normalised name order, paged by an
/// opaque keyset cursor.
#[utoipa::path(
    get,
    path = "/v1/designers",
    params(
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The opaque cursor of the previous page's next_cursor; absent for the first page."),
    ),
    responses(
        (status = 200, body = DesignerList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn designers(
    State(state): State<AppState>,
    Query(query): Query<PageQuery>,
) -> Result<Json<DesignerList>, ApiError> {
    let page_size = page_size(query.page_size.as_deref())?;
    let after = match query.cursor.as_deref() {
        Some(cursor) => Some(cursor::decode_designer(cursor)?),
        None => None,
    };
    let page = state
        .storage
        .catalogue_designers(after.as_ref(), page_size)
        .await
        .map_err(ApiError::internal)?;
    let next_cursor = page.next.as_ref().map(cursor::encode_designer);
    Ok(Json(DesignerList {
        items: page
            .designers
            .into_iter()
            .map(|designer| DesignerItem {
                id: designer.id,
                name: designer.name,
            })
            .collect(),
        next_cursor,
    }))
}

fn page_size(value: Option<&str>) -> Result<i64, ApiError> {
    let Some(value) = value else {
        return Ok(DEFAULT_PAGE_SIZE);
    };
    let Ok(size) = value.parse::<i64>() else {
        return Err(invalid_page_size(value));
    };
    if !(1..=MAX_PAGE_SIZE).contains(&size) {
        return Err(invalid_page_size(value));
    }
    Ok(size)
}

fn invalid_page_size(value: &str) -> ApiError {
    ApiError::bad_request(
        "invalid_page_size",
        format!("page_size must be a whole number from 1 to {MAX_PAGE_SIZE}: {value:?}"),
    )
}

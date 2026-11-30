//! The Catalogue API's routes.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use utoipa::ToSchema;

use crate::app::AppState;
use crate::cursor;
use crate::error::{ApiError, ErrorBody};

/// The default page size when `page_size` is absent.
const DEFAULT_PAGE_SIZE: i64 = 25;
/// The largest page a Client may ask for.
const MAX_PAGE_SIZE: i64 = 100;
/// The bytes behind a sha256 never change, so a Client may cache them for a year.
const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";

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

/// One Designer with its visible Collections.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct DesignerDetail {
    /// The surviving Designer's id, which a merged Designer's id resolves to.
    pub id: i64,
    pub name: String,
    pub collections: Vec<CollectionItem>,
}

/// One Collection of a Designer.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct CollectionItem {
    pub id: i64,
    pub season: SeasonItem,
    pub category: String,
    pub gender: String,
    /// `null` when the Source gave no City.
    pub city: Option<CityItem>,
}

#[derive(Debug, serde::Serialize, ToSchema)]
pub struct SeasonItem {
    pub year: i16,
    /// One of `year_only`, `cruise`, `spring_summer`, `prefall`, `fall_winter`.
    pub term: String,
}

#[derive(Debug, serde::Serialize, ToSchema)]
pub struct CityItem {
    pub country: String,
    pub name: String,
}

#[derive(Debug, serde::Deserialize)]
pub struct PageQuery {
    /// Search text; when present, Designers are ranked by trigram distance.
    pub q: Option<String>,
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

/// List the surviving, visible Designers in normalised name order, paged by an
/// opaque keyset cursor. With `q`, rank them by trigram distance of their
/// normalised name to the normalised query, closest first.
#[utoipa::path(
    get,
    path = "/v1/designers",
    params(
        ("q" = Option<String>, Query, description = "Search text; when present, Designers are ranked by trigram distance of their normalised name to the normalised query, closest first."),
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
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let (items, next_cursor) = match search {
        Some(text) => {
            let after = query
                .cursor
                .as_deref()
                .map(cursor::decode_designer_search)
                .transpose()?;
            let page = state
                .storage
                .catalogue_designers_search(text, after.as_ref(), page_size)
                .await
                .map_err(ApiError::internal)?;
            let next_cursor = page.next.as_ref().map(cursor::encode_designer_search);
            let items = page.designers.into_iter().map(designer_item).collect();
            (items, next_cursor)
        }
        None => {
            let after = query
                .cursor
                .as_deref()
                .map(cursor::decode_designer)
                .transpose()?;
            let page = state
                .storage
                .catalogue_designers(after.as_ref(), page_size)
                .await
                .map_err(ApiError::internal)?;
            let next_cursor = page.next.as_ref().map(cursor::encode_designer);
            let items = page.designers.into_iter().map(designer_item).collect();
            (items, next_cursor)
        }
    };
    Ok(Json(DesignerList { items, next_cursor }))
}

/// One Designer with its visible Collections, newest Season first. A merged
/// Designer's id answers with its survivor; an unknown or Hidden one is 404.
#[utoipa::path(
    get,
    path = "/v1/designers/{id}",
    params(
        ("id" = i64, Path, description = "The Designer's id; a merged id answers with its survivor."),
    ),
    responses(
        (status = 200, body = DesignerDetail),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn designer(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<DesignerDetail>, ApiError> {
    let Ok(id) = id.parse::<i64>() else {
        return Err(not_found());
    };
    let Some(found) = state
        .storage
        .catalogue_designer(id)
        .await
        .map_err(ApiError::internal)?
    else {
        return Err(not_found());
    };
    Ok(Json(DesignerDetail {
        id: found.designer.id,
        name: found.designer.name,
        collections: found.collections.into_iter().map(collection_item).collect(),
    }))
}

fn designer_item(designer: runway_storage::Designer) -> DesignerItem {
    DesignerItem {
        id: designer.id,
        name: designer.name,
    }
}

fn collection_item(collection: runway_storage::Collection) -> CollectionItem {
    CollectionItem {
        id: collection.id,
        season: SeasonItem {
            year: collection.season.year,
            term: collection.season.term.as_str().to_string(),
        },
        category: collection.category.as_str().to_string(),
        gender: collection.gender.as_str().to_string(),
        city: collection.city.map(|city| CityItem {
            country: city.country,
            name: city.name,
        }),
    }
}

fn not_found() -> ApiError {
    ApiError::new(StatusCode::NOT_FOUND, "not_found", "no such Designer")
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

/// Serve one stored object's bytes at the URL derived from its sha256, with no
/// API key. A digest no visible Image uses, and a malformed one, are alike 404.
#[utoipa::path(
    get,
    path = "/v1/renditions/{sha256}",
    params(
        ("sha256" = String, Path, description = "The stored object's sha256, as 64 hex characters."),
    ),
    security(()),
    responses(
        (status = 200, description = "The stored bytes, with their Content-Type, a year of immutable caching and a strong ETag."),
        (status = 304, description = "The request's If-None-Match matches the ETag."),
        (status = 404, body = ErrorBody, description = "No visible Image uses the object, or the sha256 is malformed."),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn rendition(
    State(state): State<AppState>,
    Path(sha256): Path<String>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    // A malformed digest cannot name an object, so it is the same 404.
    let Some(digest) = parse_sha256(&sha256) else {
        return Ok(rendition_not_found());
    };
    let Some(content_type) = state
        .storage
        .catalogue_rendition(&digest)
        .await
        .map_err(ApiError::internal)?
    else {
        return Ok(rendition_not_found());
    };

    let etag = format!("\"{}\"", hex(&digest));
    if if_none_match(&headers, &etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        set_caching(response.headers_mut(), &etag)?;
        return Ok(response);
    }

    let bytes = state
        .storage
        .rendition_bytes(&digest)
        .await
        .map_err(ApiError::internal)?;
    let mut response = Response::new(Body::from(bytes));
    set_caching(response.headers_mut(), &etag)?;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .map_err(|err| ApiError::internal(anyhow::Error::new(err)))?,
    );
    Ok(response)
}

fn set_caching(headers: &mut HeaderMap, etag: &str) -> Result<(), ApiError> {
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_IMMUTABLE),
    );
    headers.insert(
        header::ETAG,
        HeaderValue::from_str(etag).map_err(|err| ApiError::internal(anyhow::Error::new(err)))?,
    );
    Ok(())
}

fn if_none_match(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get_all(header::IF_NONE_MATCH)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| {
            value.split(',').any(|candidate| {
                let candidate = candidate.trim();
                // If-None-Match uses the weak comparison.
                candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == etag
            })
        })
}

fn rendition_not_found() -> Response {
    let mut response = ApiError::new(
        StatusCode::NOT_FOUND,
        "not_found",
        "no visible Rendition has that sha256",
    )
    .into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Exactly 64 hex characters, as 32 bytes.
fn parse_sha256(text: &str) -> Option<Vec<u8>> {
    if text.len() != 64 {
        return None;
    }
    text.as_bytes()
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| Some(hex_digit(pair[0])? << 4 | hex_digit(pair[1])?))
        .collect()
}

fn hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

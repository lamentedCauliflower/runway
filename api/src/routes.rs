//! The Catalogue API's routes.

use axum::Json;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use runway_storage::catalogue::{
    CatalogueCity, CatalogueCollection, CatalogueCollectionDetail, CatalogueDesigner,
    CatalogueImage, CatalogueRendition, CollectionFilter, CollectionImageCollection,
    ImageFeedFilter,
};
use runway_storage::{CityId, CollectionId, DesignerId, ImageCollectionId, ImageId};
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use utoipa::ToSchema;

use crate::app::CatalogueState;
use crate::cursor;
use crate::error::{ApiError, ErrorBody};

/// The default page size when `page_size` is absent.
const DEFAULT_PAGE_SIZE: i64 = 25;
/// The largest page a Client may ask for.
const MAX_PAGE_SIZE: i64 = 100;
/// The bytes behind a sha256 never change, so a Client may cache them for a year.
const CACHE_IMMUTABLE: &str = "public, max-age=31536000, immutable";

/// One Designer in a list.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct DesignerItem {
    /// The database id, which a merged Designer's id resolves to.
    #[schema(value_type = i64)]
    pub id: DesignerId,
    /// The Designer's name as the catalogue stores it.
    pub name: String,
}

/// One Designer in a list, with its Cover.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct DesignerWithCover {
    /// The database id, which a merged Designer's id resolves to.
    #[schema(value_type = i64)]
    pub id: DesignerId,
    /// The Designer's name as the catalogue stores it.
    pub name: String,
    /// The Image that stands for the Designer, or `null` when it has no visible
    /// Collection with one.
    #[schema(required = true)]
    pub cover: Option<ImageItem>,
}

/// A page of Designers and where to continue.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct DesignerList {
    pub items: Vec<DesignerWithCover>,
    /// The opaque cursor of the next page, or `null` on the last page.
    pub next_cursor: Option<String>,
}

/// One Designer with its visible Collections.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct DesignerDetail {
    /// The surviving Designer's id, which a merged Designer's id resolves to.
    #[schema(value_type = i64)]
    pub id: DesignerId,
    pub name: String,
    /// The Image that stands for the Designer, or `null` when it has no visible
    /// Collection with one.
    #[schema(required = true)]
    pub cover: Option<ImageItem>,
    pub collections: Vec<CollectionWithCover>,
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
    State(state): State<CatalogueState>,
    Query(query): Query<PageQuery>,
) -> Result<Response, ApiError> {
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
                .map_err(|error| ApiError::internal(error.into()))?;
            let next_cursor = page.next.as_ref().map(cursor::encode_designer_search);
            let covers = cover_images(
                &state,
                page.designers.iter().filter_map(|designer| designer.cover),
            )
            .await?;
            let items: Vec<DesignerWithCover> = page
                .designers
                .into_iter()
                .map(|designer| designer_with_cover(designer, &covers))
                .collect();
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
                .map_err(|error| ApiError::internal(error.into()))?;
            let next_cursor = page.next.as_ref().map(cursor::encode_designer);
            let covers = cover_images(
                &state,
                page.designers.iter().filter_map(|designer| designer.cover),
            )
            .await?;
            let items: Vec<DesignerWithCover> = page
                .designers
                .into_iter()
                .map(|designer| designer_with_cover(designer, &covers))
                .collect();
            (items, next_cursor)
        }
    };
    let capacity = 128 + items.len() * 768;
    json_response(&DesignerList { items, next_cursor }, capacity)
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
    State(state): State<CatalogueState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Ok(id) = id.parse::<DesignerId>() else {
        return Err(ApiError::not_found());
    };
    let Some(found) = state
        .storage
        .catalogue_designer(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let covers: HashMap<ImageId, ImageItem> = found
        .cover_images
        .into_iter()
        .map(|image| {
            let id = image.id;
            (id, image_item(image, &state.rendition_prefix))
        })
        .collect();
    let collections: Vec<CollectionWithCover> = found
        .collections
        .into_iter()
        .map(|collection| CollectionWithCover::from_collection(collection, &covers))
        .collect();
    let capacity = 1024 + collections.len() * 1024;
    json_response(
        &DesignerDetail {
            id: found.designer.id,
            name: found.designer.name,
            cover: cover_item(found.cover, &covers),
            collections,
        },
        capacity,
    )
}

/// List the surviving, visible Collections, newest Season first (year, then
/// term, then id, descending), paged by an opaque keyset cursor.
#[utoipa::path(
    get,
    path = "/v1/collections",
    params(
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The opaque cursor of the previous page's next_cursor; absent for the first page."),
        ("designer" = Option<i64>, Query, description = "A Designer's id; the Collections of Designers merged into it count too."),
        ("season_year" = Option<i16>, Query, description = "The Season's year."),
        ("season_term" = Option<String>, Query, description = "The Season's term, such as `spring_summer`."),
        ("category" = Option<String>, Query, description = "The Category, such as `ready_to_wear`."),
        ("gender" = Option<String>, Query, description = "The Gender: `women` or `men`."),
        ("city" = Option<i32>, Query, description = "A City's id, as `/v1/cities` lists it."),
    ),
    responses(
        (status = 200, body = CollectionList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn collections(
    State(state): State<CatalogueState>,
    Query(query): Query<CollectionQuery>,
) -> Result<Response, ApiError> {
    let page_size = page_size(query.page_size.as_deref())?;
    let filter = query.filter()?;
    let after = match query.cursor.as_deref() {
        Some(cursor) => Some(cursor::decode_collection(cursor)?),
        None => None,
    };
    let page = state
        .storage
        .catalogue_collections(&filter, after.as_ref(), page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let next_cursor = page.next.as_ref().map(cursor::encode_collection);
    let covers = cover_images(
        &state,
        page.collections
            .iter()
            .filter_map(|collection| collection.cover),
    )
    .await?;
    let items: Vec<CollectionWithCover> = page
        .collections
        .into_iter()
        .map(|collection| CollectionWithCover::from_collection(collection, &covers))
        .collect();
    let capacity = 128 + items.len() * 1024;
    json_response(&CollectionList { items, next_cursor }, capacity)
}

/// List the Image feed: newest Season first by default, or 0014's fixed order
/// walked from the seed's start key. Filters and the Image Collection kind
/// narrow it; Hidden and incomplete Images are absent.
#[utoipa::path(
    get,
    path = "/v1/images",
    params(
        ("order" = Option<String>, Query, description = "`newest` (the default) or `shuffle`."),
        ("seed" = Option<String>, Query, description = "The shuffle seed, a whole number from 0 to 2^64 - 1; required with `order=shuffle`."),
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The opaque cursor of the previous page's next_cursor; absent for the first page."),
        ("designer" = Option<i64>, Query, description = "A Designer's id; the Images of Designers merged into it count too."),
        ("season_year" = Option<i16>, Query, description = "The Season's year."),
        ("season_term" = Option<String>, Query, description = "The Season's term, such as `spring_summer`."),
        ("category" = Option<String>, Query, description = "The Category, such as `ready_to_wear`."),
        ("gender" = Option<String>, Query, description = "The Gender: `women` or `men`."),
        ("city" = Option<i32>, Query, description = "A City's id, as `/v1/cities` lists it."),
        ("kind" = Option<String>, Query, description = "The Image Collection's kind, such as `runway`."),
    ),
    responses(
        (status = 200, body = ImageList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn images(
    State(state): State<CatalogueState>,
    Query(query): Query<ImageFeedQuery>,
) -> Result<Response, ApiError> {
    let page_size = page_size(query.page_size.as_deref())?;
    let filter = query.filter()?;
    let (items, next_cursor) = match query.order.as_deref().unwrap_or("newest") {
        "newest" => {
            let after = query
                .cursor
                .as_deref()
                .map(cursor::decode_newest_image)
                .transpose()?;
            let page = state
                .storage
                .catalogue_images_newest(&filter, after.as_ref(), page_size)
                .await
                .map_err(|error| ApiError::internal(error.into()))?;
            let next_cursor = page.next.as_ref().map(cursor::encode_newest_image);
            let items: Vec<ImageItem> = page
                .images
                .into_iter()
                .map(|image| image_item(image, &state.rendition_prefix))
                .collect();
            (items, next_cursor)
        }
        "shuffle" => {
            let seed = shuffle_seed(query.seed.as_deref())?;
            let after = query
                .cursor
                .as_deref()
                .map(cursor::decode_shuffle_image)
                .transpose()?;
            let page = state
                .storage
                .catalogue_images_shuffled(&filter, seed, after.as_ref(), page_size)
                .await
                .map_err(|error| ApiError::internal(error.into()))?;
            let next_cursor = page.next.as_ref().map(cursor::encode_shuffle_image);
            let items: Vec<ImageItem> = page
                .images
                .into_iter()
                .map(|image| image_item(image, &state.rendition_prefix))
                .collect();
            (items, next_cursor)
        }
        other => {
            return Err(ApiError::bad_request(
                "invalid_order",
                format!("order must be newest or shuffle: {other:?}"),
            ));
        }
    };
    let capacity = 128 + items.len() * 768;
    json_response(&ImageList { items, next_cursor }, capacity)
}

/// List a visible Image Collection's visible Images that have both Renditions,
/// in position order, paged by an opaque keyset cursor. An Image its Source no
/// longer lists is still returned; an unknown or Hidden Image Collection is
/// 404.
#[utoipa::path(
    get,
    path = "/v1/image-collections/{id}/images",
    params(
        ("id" = i64, Path, description = "The Image Collection's id."),
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The opaque cursor of the previous page's next_cursor; absent for the first page."),
    ),
    responses(
        (status = 200, body = ImageList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn image_collection_images(
    State(state): State<CatalogueState>,
    Path(id): Path<String>,
    Query(query): Query<ImageQuery>,
) -> Result<Response, ApiError> {
    let Ok(id) = id.parse::<ImageCollectionId>() else {
        return Err(ApiError::not_found());
    };
    let page_size = page_size(query.page_size.as_deref())?;
    let after = query
        .cursor
        .as_deref()
        .map(cursor::decode_image)
        .transpose()?;
    let Some(page) = state
        .storage
        .catalogue_image_collection_images(id, after.as_ref(), page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let capacity = 128 + page.images.len() * 768;
    let items: Vec<ImageItem> = page
        .images
        .into_iter()
        .map(|image| image_item(image, &state.rendition_prefix))
        .collect();
    json_response(
        &ImageList {
            items,
            next_cursor: page.next.as_ref().map(cursor::encode_image),
        },
        capacity,
    )
}

/// One visible Image with both Renditions. An unknown, Hidden or incomplete
/// Image is 404.
#[utoipa::path(
    get,
    path = "/v1/images/{id}",
    params(
        ("id" = i64, Path, description = "The Image's id."),
    ),
    responses(
        (status = 200, body = ImageItem),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn image(
    State(state): State<CatalogueState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Ok(id) = id.parse::<ImageId>() else {
        return Err(ApiError::not_found());
    };
    let found = state
        .storage
        .catalogue_image(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
        .ok_or_else(ApiError::not_found)?;
    json_response(&image_item(found, &state.rendition_prefix), 1024)
}

/// Up to 100 visible Images by id, in the order asked, with the requested ids
/// that came back empty in `missing`.
#[utoipa::path(
    get,
    path = "/v1/images/batch",
    params(
        ("ids" = String, Query, description = "1 to 100 Image ids, comma separated."),
    ),
    responses(
        (status = 200, body = ImageBatch),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn images_batch(
    State(state): State<CatalogueState>,
    Query(query): Query<BatchQuery>,
) -> Result<Response, ApiError> {
    let ids = batch_ids(query.ids.as_deref())?;
    let found = state
        .storage
        .catalogue_images_batch(&ids)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let mut found: HashMap<ImageId, CatalogueImage> =
        found.into_iter().map(|image| (image.id, image)).collect();
    let mut items = Vec::with_capacity(ids.len());
    let mut missing = Vec::new();
    for id in ids {
        match found.remove(&id) {
            Some(image) => items.push(image_item(image, &state.rendition_prefix)),
            None => missing.push(id),
        }
    }
    let capacity = 128 + (items.len() + missing.len()) * 768;
    json_response(&ImageBatch { items, missing }, capacity)
}

/// Every City, in name order, so a UI can offer the filter.
#[utoipa::path(
    get,
    path = "/v1/cities",
    responses(
        (status = 200, body = CityList),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn cities(State(state): State<CatalogueState>) -> Result<Json<CityList>, ApiError> {
    let cities = state
        .storage
        .catalogue_cities()
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    Ok(Json(CityList {
        items: cities.into_iter().map(CityItem::from).collect(),
        next_cursor: None,
    }))
}

/// Every Season that has a visible Collection, newest first, so a UI can
/// offer the filter. The list is unpaged: the schema bounds it to at most
/// 1,005 Seasons.
#[utoipa::path(
    get,
    path = "/v1/seasons",
    responses(
        (status = 200, body = SeasonList),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn seasons(State(state): State<CatalogueState>) -> Result<Json<SeasonList>, ApiError> {
    let seasons = state
        .storage
        .catalogue_seasons()
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    Ok(Json(SeasonList {
        items: seasons
            .into_iter()
            .map(|season| SeasonItem {
                year: season.year,
                term: season.term.into(),
            })
            .collect(),
        next_cursor: None,
    }))
}

/// One Collection with its visible Image Collections. A merged id answers
/// with the survivor; an unknown or Hidden id answers 404.
#[utoipa::path(
    get,
    path = "/v1/collections/{id}",
    params(
        ("id" = i64, Path, description = "The Collection's id, or the id of one merged into it."),
    ),
    responses(
        (status = 200, body = CollectionDetail),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn collection(
    State(state): State<CatalogueState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let Ok(id) = id.parse::<CollectionId>() else {
        return Err(ApiError::not_found());
    };
    let detail = state
        .storage
        .catalogue_collection(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
        .ok_or_else(ApiError::not_found)?;
    let covers = cover_images(&state, detail.collection.cover).await?;
    let capacity = 1024 + detail.image_collections.len() * 32;
    json_response(&CollectionDetail::from_detail(detail, &covers), capacity)
}

#[derive(Debug, serde::Deserialize)]
pub struct ImageQuery {
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct ImageFeedQuery {
    pub order: Option<String>,
    pub seed: Option<String>,
    pub page_size: Option<String>,
    pub cursor: Option<String>,
    pub designer: Option<String>,
    pub season_year: Option<String>,
    pub season_term: Option<String>,
    pub category: Option<String>,
    pub gender: Option<String>,
    pub city: Option<String>,
    pub kind: Option<String>,
}

impl ImageFeedQuery {
    fn filter(&self) -> Result<ImageFeedFilter, ApiError> {
        Ok(ImageFeedFilter {
            collection: CollectionFilter {
                designer: number("designer", self.designer.as_deref())?,
                season_year: number("season_year", self.season_year.as_deref())?,
                season_term: value(
                    "season_term",
                    self.season_term.as_deref(),
                    SeasonTerm::parse,
                )?
                .map(Into::into),
                category: value("category", self.category.as_deref(), Category::parse)?
                    .map(Into::into),
                gender: value("gender", self.gender.as_deref(), Gender::parse)?.map(Into::into),
                city: number("city", self.city.as_deref())?,
            },
            kind: value("kind", self.kind.as_deref(), ImageCollectionKind::parse)?.map(Into::into),
        })
    }
}

fn shuffle_seed(value: Option<&str>) -> Result<i64, ApiError> {
    let Some(value) = value else {
        return Err(ApiError::bad_request(
            "invalid_seed",
            "order=shuffle needs a seed from 0 to 18446744073709551615",
        ));
    };
    value.parse::<u64>().map(|seed| seed as i64).map_err(|_| {
        ApiError::bad_request(
            "invalid_seed",
            format!("seed must be a whole number from 0 to 18446744073709551615: {value:?}"),
        )
    })
}

#[derive(Debug, serde::Deserialize)]
pub struct BatchQuery {
    pub ids: Option<String>,
}

/// The ids `GET /v1/images/batch` asked for: 1 to 100 whole numbers, each once
/// and in the order asked.
fn batch_ids(value: Option<&str>) -> Result<Vec<ImageId>, ApiError> {
    let Some(value) = value else {
        return Err(invalid_ids("ids is required"));
    };
    let mut asked = Vec::new();
    for part in value.split(',') {
        let Ok(id) = part.trim().parse::<ImageId>() else {
            return Err(invalid_ids(format!("ids must be whole numbers: {part:?}")));
        };
        asked.push(id);
        if asked.len() > MAX_PAGE_SIZE as usize {
            return Err(invalid_ids(format!(
                "ids must name 1 to {MAX_PAGE_SIZE} Images"
            )));
        }
    }
    let mut ids = Vec::with_capacity(asked.len());
    for id in asked {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

fn invalid_ids(message: impl Into<String>) -> ApiError {
    ApiError::bad_request("invalid_ids", message)
}

/// Serialise `value` into one sized buffer, with no growth and no copy.
fn json_response<T: serde::Serialize>(value: &T, capacity: usize) -> Result<Response, ApiError> {
    let mut bytes = Vec::with_capacity(capacity);
    serde_json::to_writer(&mut bytes, value)
        .map_err(|error| ApiError::internal(anyhow::Error::new(error)))?;
    let mut response = Response::new(Body::from(bytes));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    Ok(response)
}

fn image_item(image: CatalogueImage, prefix: &Arc<str>) -> ImageItem {
    ImageItem {
        id: image.id,
        position: image.position,
        image_collection: ImageCollectionItem::from(image.image_collection),
        collection: CollectionItem::from(image.collection),
        renditions: ImageRenditions {
            thumbnail: ImageRendition::from_catalogue(image.thumbnail, prefix),
            full: ImageRendition::from_catalogue(image.full, prefix),
        },
    }
}

fn designer_with_cover(
    designer: CatalogueDesigner,
    covers: &HashMap<ImageId, ImageItem>,
) -> DesignerWithCover {
    DesignerWithCover {
        id: designer.designer.id,
        name: designer.designer.name,
        cover: cover_item(designer.cover, covers),
    }
}

/// The Cover Images of `ids`, read by id in one batch and keyed by id.
/// An id the batch no longer returns, because the Image was hidden between the
/// reads, is simply absent, so its Cover is `null`.
async fn cover_images(
    state: &CatalogueState,
    ids: impl IntoIterator<Item = ImageId>,
) -> Result<HashMap<ImageId, ImageItem>, ApiError> {
    let ids: Vec<ImageId> = ids.into_iter().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    Ok(state
        .storage
        .catalogue_images(&ids)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
        .into_iter()
        .map(|image| {
            let id = image.id;
            (id, image_item(image, &state.rendition_prefix))
        })
        .collect())
}

fn cover_item(cover: Option<ImageId>, covers: &HashMap<ImageId, ImageItem>) -> Option<ImageItem> {
    let id = cover?;
    covers.get(&id).cloned()
}

pub(crate) fn page_size(value: Option<&str>) -> Result<i64, ApiError> {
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

/// A Season's term, as 0003's `season_term` declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SeasonTerm {
    YearOnly,
    Cruise,
    SpringSummer,
    Prefall,
    FallWinter,
}

impl SeasonTerm {
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "year_only" => Self::YearOnly,
            "cruise" => Self::Cruise,
            "spring_summer" => Self::SpringSummer,
            "prefall" => Self::Prefall,
            "fall_winter" => Self::FallWinter,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::YearOnly => "year_only",
            Self::Cruise => "cruise",
            Self::SpringSummer => "spring_summer",
            Self::Prefall => "prefall",
            Self::FallWinter => "fall_winter",
        }
    }
}

impl From<runway_storage::SeasonTerm> for SeasonTerm {
    fn from(term: runway_storage::SeasonTerm) -> Self {
        match term {
            runway_storage::SeasonTerm::YearOnly => Self::YearOnly,
            runway_storage::SeasonTerm::Cruise => Self::Cruise,
            runway_storage::SeasonTerm::SpringSummer => Self::SpringSummer,
            runway_storage::SeasonTerm::Prefall => Self::Prefall,
            runway_storage::SeasonTerm::FallWinter => Self::FallWinter,
        }
    }
}

impl From<SeasonTerm> for runway_storage::SeasonTerm {
    fn from(term: SeasonTerm) -> Self {
        match term {
            SeasonTerm::YearOnly => Self::YearOnly,
            SeasonTerm::Cruise => Self::Cruise,
            SeasonTerm::SpringSummer => Self::SpringSummer,
            SeasonTerm::Prefall => Self::Prefall,
            SeasonTerm::FallWinter => Self::FallWinter,
        }
    }
}

/// A Collection's category, as 0003's `category` declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    ReadyToWear,
    HauteCouture,
    Swim,
    Bridal,
}

impl Category {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "ready_to_wear" => Self::ReadyToWear,
            "haute_couture" => Self::HauteCouture,
            "swim" => Self::Swim,
            "bridal" => Self::Bridal,
            _ => return None,
        })
    }
}

impl From<runway_storage::Category> for Category {
    fn from(category: runway_storage::Category) -> Self {
        match category {
            runway_storage::Category::ReadyToWear => Self::ReadyToWear,
            runway_storage::Category::HauteCouture => Self::HauteCouture,
            runway_storage::Category::Swim => Self::Swim,
            runway_storage::Category::Bridal => Self::Bridal,
        }
    }
}

impl From<Category> for runway_storage::Category {
    fn from(category: Category) -> Self {
        match category {
            Category::ReadyToWear => Self::ReadyToWear,
            Category::HauteCouture => Self::HauteCouture,
            Category::Swim => Self::Swim,
            Category::Bridal => Self::Bridal,
        }
    }
}

/// A Collection's gender, as 0003's `gender` declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Gender {
    Women,
    Men,
}

impl Gender {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "women" => Self::Women,
            "men" => Self::Men,
            _ => return None,
        })
    }
}

impl From<runway_storage::Gender> for Gender {
    fn from(gender: runway_storage::Gender) -> Self {
        match gender {
            runway_storage::Gender::Women => Self::Women,
            runway_storage::Gender::Men => Self::Men,
        }
    }
}

impl From<Gender> for runway_storage::Gender {
    fn from(gender: Gender) -> Self {
        match gender {
            Gender::Women => Self::Women,
            Gender::Men => Self::Men,
        }
    }
}

/// An Image Collection's kind, as 0004's `image_collection_kind` declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageCollectionKind {
    Runway,
    Details,
    Atmosphere,
    Backstage,
    Lookbook,
}

impl ImageCollectionKind {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "runway" => Self::Runway,
            "details" => Self::Details,
            "atmosphere" => Self::Atmosphere,
            "backstage" => Self::Backstage,
            "lookbook" => Self::Lookbook,
            _ => return None,
        })
    }
}

impl From<ImageCollectionKind> for runway_storage::ImageCollectionKind {
    fn from(kind: ImageCollectionKind) -> Self {
        match kind {
            ImageCollectionKind::Runway => Self::Runway,
            ImageCollectionKind::Details => Self::Details,
            ImageCollectionKind::Atmosphere => Self::Atmosphere,
            ImageCollectionKind::Backstage => Self::Backstage,
            ImageCollectionKind::Lookbook => Self::Lookbook,
        }
    }
}

impl From<runway_storage::ImageCollectionKind> for ImageCollectionKind {
    fn from(kind: runway_storage::ImageCollectionKind) -> Self {
        match kind {
            runway_storage::ImageCollectionKind::Runway => Self::Runway,
            runway_storage::ImageCollectionKind::Details => Self::Details,
            runway_storage::ImageCollectionKind::Atmosphere => Self::Atmosphere,
            runway_storage::ImageCollectionKind::Backstage => Self::Backstage,
            runway_storage::ImageCollectionKind::Lookbook => Self::Lookbook,
        }
    }
}

/// A Collection's Season: the year and its term.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct SeasonItem {
    /// The year, from 1900 to 2100.
    pub year: i16,
    /// The term, as 0003's `season_term` declares it.
    pub term: SeasonTerm,
}

/// A City a Collection was shown in.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct CityItem {
    #[schema(value_type = i32)]
    pub id: CityId,
    pub name: String,
    pub country: String,
}

/// A Collection inside an Image item, which carries no Cover.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct CollectionItem {
    /// The database id, which a merged Collection's id resolves to.
    #[schema(value_type = i64)]
    pub id: CollectionId,
    pub designer: DesignerItem,
    pub season: SeasonItem,
    pub category: Category,
    pub gender: Gender,
    /// The City it was shown in, or `null` when the catalogue does not know.
    pub city: Option<CityItem>,
}

/// One Collection in a list, with its Cover.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct CollectionWithCover {
    /// The database id, which a merged Collection's id resolves to.
    #[schema(value_type = i64)]
    pub id: CollectionId,
    pub designer: DesignerItem,
    pub season: SeasonItem,
    pub category: Category,
    pub gender: Gender,
    /// The City it was shown in, or `null` when the catalogue does not know.
    pub city: Option<CityItem>,
    /// The Image that stands for the Collection, or `null` when it has no
    /// visible Image.
    #[schema(required = true)]
    pub cover: Option<ImageItem>,
}

/// A page of Collections, newest Season first, and where to continue.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct CollectionList {
    pub items: Vec<CollectionWithCover>,
    /// The opaque cursor of the next page, or `null` on the last page.
    pub next_cursor: Option<String>,
}

/// One of a Collection's Image Collections.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct ImageCollectionItem {
    #[schema(value_type = i64)]
    pub id: ImageCollectionId,
    pub kind: ImageCollectionKind,
}

/// One Collection with its visible Image Collections.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct CollectionDetail {
    /// The survivor's id, which a merged id resolves to.
    #[schema(value_type = i64)]
    pub id: CollectionId,
    pub designer: DesignerItem,
    pub season: SeasonItem,
    pub category: Category,
    pub gender: Gender,
    pub city: Option<CityItem>,
    /// The Image that stands for the Collection, or `null` when it has no
    /// visible Image.
    #[schema(required = true)]
    pub cover: Option<ImageItem>,
    /// The Image Collections of it and of the Collections merged into it.
    pub image_collections: Vec<ImageCollectionItem>,
}

/// The Cities, so a UI can offer the filter.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct CityList {
    pub items: Vec<CityItem>,
    /// Always `null`: the Cities are never paged.
    pub next_cursor: Option<String>,
}

/// Every Season that has a visible Collection, and where to continue.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct SeasonList {
    pub items: Vec<SeasonItem>,
    /// Always `null`: the Seasons are never paged.
    pub next_cursor: Option<String>,
}

/// A Rendition's URL, written from the precomputed prefix and digest without
/// building an intermediate String.
#[derive(Clone)]
pub struct RenditionUrl {
    prefix: Arc<str>,
    sha256: [u8; 32],
}

impl RenditionUrl {
    fn new(prefix: &Arc<str>, sha256: [u8; 32]) -> Self {
        Self {
            prefix: Arc::clone(prefix),
            sha256,
        }
    }
}

impl std::fmt::Debug for RenditionUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl fmt::Display for RenditionUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.prefix)?;
        let mut hex = [0_u8; 64];
        hex_digits(&self.sha256, &mut hex);
        f.write_str(std::str::from_utf8(&hex).expect("hex digits are ASCII"))
    }
}

impl serde::Serialize for RenditionUrl {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// One stored size of an Image.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct ImageRendition {
    /// `RUNWAY_API_PUBLIC_URL` and the sha256 of the stored bytes.
    #[schema(value_type = String)]
    pub url: RenditionUrl,
    pub width: i32,
    pub height: i32,
    pub byte_size: i64,
    pub content_type: String,
}

impl ImageRendition {
    fn from_catalogue(rendition: CatalogueRendition, prefix: &Arc<str>) -> Self {
        Self {
            url: RenditionUrl::new(prefix, rendition.sha256),
            width: rendition.width,
            height: rendition.height,
            byte_size: rendition.byte_size.get(),
            content_type: rendition.content_type,
        }
    }
}

/// An Image's two Renditions, which a masonry layout needs before it loads.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct ImageRenditions {
    pub thumbnail: ImageRendition,
    pub full: ImageRendition,
}

/// One Image, with its position, its Image Collection and its Collection.
#[derive(Debug, Clone, serde::Serialize, ToSchema)]
pub struct ImageItem {
    #[schema(value_type = i64)]
    pub id: ImageId,
    /// The 0-based position in the Image Collection.
    pub position: i32,
    pub image_collection: ImageCollectionItem,
    pub collection: CollectionItem,
    pub renditions: ImageRenditions,
}

/// A page of an Image Collection's Images, in position order.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct ImageList {
    pub items: Vec<ImageItem>,
    /// The opaque cursor of the next page, or `null` on the last page.
    pub next_cursor: Option<String>,
}

/// Images by id, in the order asked, and the requested ids that came back
/// empty.
#[derive(Debug, serde::Serialize, ToSchema)]
pub struct ImageBatch {
    pub items: Vec<ImageItem>,
    /// The requested ids that are unknown, Hidden or short of a Rendition, in
    /// the order asked.
    #[schema(value_type = Vec<i64>)]
    pub missing: Vec<ImageId>,
}

impl From<CatalogueCollection> for CollectionItem {
    fn from(collection: CatalogueCollection) -> Self {
        Self {
            id: collection.id,
            designer: DesignerItem {
                id: collection.designer.id,
                name: collection.designer.name,
            },
            season: SeasonItem {
                year: collection.season.year,
                term: collection.season.term.into(),
            },
            category: collection.category.into(),
            gender: collection.gender.into(),
            city: collection.city.map(CityItem::from),
        }
    }
}

impl CollectionWithCover {
    fn from_collection(
        collection: CatalogueCollection,
        covers: &HashMap<ImageId, ImageItem>,
    ) -> Self {
        let cover = cover_item(collection.cover, covers);
        let item = CollectionItem::from(collection);
        Self {
            id: item.id,
            designer: item.designer,
            season: item.season,
            category: item.category,
            gender: item.gender,
            city: item.city,
            cover,
        }
    }
}

impl From<CatalogueCity> for CityItem {
    fn from(city: CatalogueCity) -> Self {
        Self {
            id: city.id,
            name: city.name,
            country: city.country,
        }
    }
}

impl From<CollectionImageCollection> for ImageCollectionItem {
    fn from(image_collection: CollectionImageCollection) -> Self {
        Self {
            id: image_collection.id,
            kind: image_collection.kind.into(),
        }
    }
}

impl CollectionDetail {
    fn from_detail(
        detail: CatalogueCollectionDetail,
        covers: &HashMap<ImageId, ImageItem>,
    ) -> Self {
        let cover = cover_item(detail.collection.cover, covers);
        let item = CollectionItem::from(detail.collection);
        Self {
            id: item.id,
            designer: item.designer,
            season: item.season,
            category: item.category,
            gender: item.gender,
            city: item.city,
            cover,
            image_collections: detail
                .image_collections
                .into_iter()
                .map(ImageCollectionItem::from)
                .collect(),
        }
    }
}

#[derive(Debug, serde::Deserialize)]
pub struct CollectionQuery {
    pub page_size: Option<String>,
    pub cursor: Option<String>,
    pub designer: Option<String>,
    pub season_year: Option<String>,
    pub season_term: Option<String>,
    pub category: Option<String>,
    pub gender: Option<String>,
    pub city: Option<String>,
}

impl CollectionQuery {
    pub(crate) fn filter(&self) -> Result<CollectionFilter, ApiError> {
        Ok(CollectionFilter {
            designer: number("designer", asked(self.designer.as_deref()))?,
            season_year: number("season_year", asked(self.season_year.as_deref()))?,
            season_term: value(
                "season_term",
                asked(self.season_term.as_deref()),
                SeasonTerm::parse,
            )?
            .map(Into::into),
            category: value("category", asked(self.category.as_deref()), Category::parse)?
                .map(Into::into),
            gender: value("gender", asked(self.gender.as_deref()), Gender::parse)?.map(Into::into),
            city: number("city", asked(self.city.as_deref()))?,
        })
    }
}

/// One filter's value, or `None` when it is empty or whitespace: a GET filter
/// form submits every control, the ones left unset as `""`, so an empty value
/// is a filter left unset rather than a malformed one.
fn asked(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

/// One filter's whole number, or `None` when absent.
fn number<T: std::str::FromStr>(
    name: &'static str,
    value: Option<&str>,
) -> Result<Option<T>, ApiError> {
    match value {
        None => Ok(None),
        Some(value) => value.parse().map(Some).map_err(|_| {
            ApiError::bad_request(
                "invalid_filter",
                format!("{name} must be a whole number: {value:?}"),
            )
        }),
    }
}

/// One filter's value, parsed as the schema declares it, or `None` when
/// absent.
fn value<T>(
    name: &'static str,
    value: Option<&str>,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Result<Option<T>, ApiError> {
    match value {
        None => Ok(None),
        Some(value) => parse(value).map(Some).ok_or_else(|| {
            ApiError::bad_request(
                "invalid_filter",
                format!("{name} is not a value the schema declares: {value:?}"),
            )
        }),
    }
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
    State(state): State<CatalogueState>,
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
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Ok(rendition_not_found());
    };
    runway_storage::release_request_connection();

    let mut etag_bytes = [b'"'; 66];
    hex_digits(&digest, &mut etag_bytes[1..65]);
    let etag = std::str::from_utf8(&etag_bytes).expect("an ETag is ASCII");
    if if_none_match(&headers, etag) {
        let mut response = StatusCode::NOT_MODIFIED.into_response();
        set_caching(response.headers_mut(), etag)?;
        return Ok(response);
    }

    let stream = state
        .storage
        .rendition_stream(&digest)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let content_length = stream.content_length();
    let mut response = Response::new(Body::new(stream));
    set_caching(response.headers_mut(), etag)?;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type)
            .map_err(|err| ApiError::internal(anyhow::Error::new(err)))?,
    );
    if let Some(content_length) = content_length {
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(content_length));
    }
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
fn parse_sha256(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut digest = [0_u8; 32];
    for (slot, pair) in digest.iter_mut().zip(text.as_bytes().as_chunks::<2>().0) {
        *slot = hex_digit(pair[0])? << 4 | hex_digit(pair[1])?;
    }
    Some(digest)
}

fn hex_digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        b'A'..=b'F' => Some(digit - b'A' + 10),
        _ => None,
    }
}

fn hex_digits(bytes: &[u8; 32], out: &mut [u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    debug_assert_eq!(out.len(), 64);
    for (index, &byte) in bytes.iter().enumerate() {
        out[index * 2] = HEX[usize::from(byte >> 4)];
        out[index * 2 + 1] = HEX[usize::from(byte & 0x0f)];
    }
}

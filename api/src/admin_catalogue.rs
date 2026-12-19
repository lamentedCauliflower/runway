//! The Admin Console's catalogue browse: HTML pages and the JSON admin API.
//! Both read the same storage and show Hidden and merged records too.

use askama::Template;
use axum::Json;
use axum::body::Body;
use axum::extract::{Extension, Form, Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderValue};
use axum::response::{Html, IntoResponse, Response};
use runway_storage::admin::{
    AdminCollection, AdminDesigner, AdminImage, AdminImageCollection, CollectionMergeError,
    DesignerMergeError, HideRecordError, MergeCandidate, RecordId, RejectMergeCandidateError,
};
use runway_storage::catalogue::CatalogueCity;
use runway_storage::{
    CityId, CollectionId, DesignerId, ImageCollectionId, ImageId, Season, SeasonTerm,
};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::app::AdminState;
use crate::cursor;
use crate::error::{ApiError, ErrorBody};
use crate::routes::CollectionQuery;
use crate::templates::{
    CityOption, CollectionFilterView, CollectionTemplate, CollectionsTemplate, DesignerTemplate,
    DesignersTemplate, ImageCollectionTemplate, ImageTemplate, MergeCandidatesTemplate,
};

/// The default page size when `page_size` is absent.
const DEFAULT_PAGE_SIZE: i64 = 25;

/// The Hide that applies to a record, itself or through what is above it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HideState {
    pub hidden: bool,
    pub hidden_by: String,
    pub reason: String,
    /// The record itself has the Hidden row, not one above it.
    pub direct: bool,
}

/// A Hide's optional reason, from the HTML form or the JSON API.
#[derive(Debug, Deserialize, ToSchema)]
pub struct HideRequest {
    pub reason: Option<String>,
}

/// One Designer in a list, marked when merged or Hidden.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct DesignerItem {
    #[schema(value_type = i64)]
    pub id: DesignerId,
    pub name: String,
    #[schema(value_type = Option<i64>)]
    pub merged_into: Option<DesignerId>,
    pub hidden: HideState,
}

/// A page of Designers and where to continue.
#[derive(Debug, Serialize, ToSchema)]
pub struct DesignerList {
    pub items: Vec<DesignerItem>,
    pub next_cursor: Option<String>,
}

/// A page of Collections and where to continue.
#[derive(Debug, Serialize, ToSchema)]
pub struct CollectionList {
    pub items: Vec<CollectionItem>,
    pub next_cursor: Option<String>,
}

/// One Source Link's name for a Designer.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct SourceLinkItem {
    pub source: String,
    pub name: String,
}

/// A City as the Console shows it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CityItem {
    #[schema(value_type = i32)]
    pub id: CityId,
    pub name: String,
    pub country: String,
}

/// One Collection, marked when merged or Hidden.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CollectionItem {
    #[schema(value_type = i64)]
    pub id: CollectionId,
    #[schema(value_type = i64)]
    pub designer_id: DesignerId,
    pub designer_name: String,
    pub season_year: i16,
    pub season_term: String,
    /// The Season for a reader, such as `Spring / Summer 2026`.
    pub season: String,
    pub category: String,
    pub gender: String,
    pub city: Option<CityItem>,
    #[schema(value_type = Option<i64>)]
    pub merged_into: Option<CollectionId>,
    pub hidden: HideState,
}

/// One Designer with its Source Links and its Collections.
#[derive(Debug, Serialize, ToSchema)]
pub struct DesignerDetail {
    pub designer: DesignerItem,
    pub source_links: Vec<SourceLinkItem>,
    pub collections: Vec<CollectionItem>,
    pub next_cursor: Option<String>,
}

/// The default similarity threshold for Merge Candidates.
const DEFAULT_SIMILARITY_THRESHOLD: f32 = 0.5;

/// The two Designers a manual Merge chooses between.
#[derive(Debug, Deserialize, ToSchema)]
pub struct DesignerMergeRequest {
    /// The Designer that survives the Merge.
    #[schema(value_type = i64)]
    pub survivor_id: DesignerId,
    /// The Designer folded into the survivor.
    #[schema(value_type = i64)]
    pub merged_id: DesignerId,
}

/// The Designer page's Merge form, with the current Designer as one side.
#[derive(Debug, Deserialize)]
pub struct DesignerMergeForm {
    pub other_designer_id: DesignerId,
    /// `current` when this page's Designer survives, `other` when it is merged.
    pub survivor: String,
}

/// One Designer of a Merge Candidate, as the Console shows it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CandidateSideItem {
    #[schema(value_type = i64)]
    pub id: DesignerId,
    pub name: String,
    /// The names the Designer's Sources give it.
    pub source_names: Vec<String>,
    pub collection_count: i64,
    /// Sample thumbnail sha256 digests, for the Console's Rendition route.
    pub thumbnails: Vec<String>,
}

/// Two Designers whose names may be one house.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MergeCandidateItem {
    pub similarity: f32,
    pub designer: CandidateSideItem,
    pub other: CandidateSideItem,
}

/// A page of Merge Candidates and where to continue.
#[derive(Debug, Serialize, ToSchema)]
pub struct MergeCandidateList {
    pub items: Vec<MergeCandidateItem>,
    pub next_cursor: Option<String>,
}

/// The survivor an Admin keeps when approving a Merge Candidate.
#[derive(Debug, Deserialize, ToSchema)]
pub struct ApproveMergeCandidateRequest {
    /// The Designer that survives the Merge.
    #[schema(value_type = i64)]
    pub survivor_id: DesignerId,
    /// The Designer folded into the survivor.
    #[schema(value_type = i64)]
    pub merged_id: DesignerId,
}

/// The unordered pair an Admin rejects.
#[derive(Debug, Deserialize, ToSchema)]
pub struct RejectMergeCandidateRequest {
    #[schema(value_type = i64)]
    pub designer_id: DesignerId,
    #[schema(value_type = i64)]
    pub other_designer_id: DesignerId,
}

/// A Merge Candidate's Approve form.
#[derive(Debug, Deserialize)]
pub struct ApproveMergeCandidateForm {
    pub designer_id: DesignerId,
    pub other_designer_id: DesignerId,
    pub survivor_id: DesignerId,
}

/// A Merge Candidate's Reject form.
#[derive(Debug, Deserialize)]
pub struct RejectMergeCandidateForm {
    pub designer_id: DesignerId,
    pub other_designer_id: DesignerId,
}

#[derive(Debug, Deserialize)]
pub struct MergeCandidatesQuery {
    pub threshold: Option<String>,
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

/// The Collection page's Merge form, with the current Collection as one side.
#[derive(Debug, Deserialize)]
pub struct CollectionMergeForm {
    pub other_collection_id: CollectionId,
    /// `current` when this page's Collection survives, `other` when it is merged.
    pub survivor: String,
}

/// The two Collections a manual Merge chooses between.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CollectionMergeRequest {
    /// The Collection that survives the Merge.
    #[schema(value_type = i64)]
    pub survivor_id: CollectionId,
    /// The Collection folded into the survivor.
    #[schema(value_type = i64)]
    pub merged_id: CollectionId,
}

/// One Image Collection in a list, marked when Hidden.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ImageCollectionItem {
    #[schema(value_type = i64)]
    pub id: ImageCollectionId,
    pub kind: String,
    pub source_ref: String,
    pub hidden: HideState,
}

/// One Collection with its Image Collections.
#[derive(Debug, Serialize, ToSchema)]
pub struct CollectionDetail {
    pub collection: CollectionItem,
    pub image_collections: Vec<ImageCollectionItem>,
    pub next_cursor: Option<String>,
}

/// One stored size of an Image.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RenditionItem {
    /// The sha256 as lowercase hex, as the Console's Rendition route takes it.
    pub sha256: String,
    pub width: i32,
    pub height: i32,
    pub byte_size: i64,
    pub content_type: String,
}

/// One Image with whatever Renditions are stored.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ImageItem {
    #[schema(value_type = i64)]
    pub id: ImageId,
    pub position: i32,
    pub listed: bool,
    pub last_seen_at: String,
    pub source_ref: String,
    pub source_url: String,
    pub hidden: HideState,
    pub thumbnail: Option<RenditionItem>,
    pub full: Option<RenditionItem>,
}

/// One Image Collection with its Images.
#[derive(Debug, Serialize, ToSchema)]
pub struct ImageCollectionDetail {
    pub image_collection: ImageCollectionItem,
    pub collection: CollectionItem,
    pub images: Vec<ImageItem>,
    pub next_cursor: Option<String>,
}

/// One Image with the Image Collection and Collection above it.
#[derive(Debug, Serialize, ToSchema)]
pub struct ImageDetail {
    pub image: ImageItem,
    pub image_collection: ImageCollectionItem,
    pub collection: CollectionItem,
}

#[derive(Debug, Deserialize)]
pub struct DesignersQuery {
    pub q: Option<String>,
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

impl From<runway_storage::admin::AdminHide> for HideState {
    fn from(hide: runway_storage::admin::AdminHide) -> Self {
        Self {
            hidden: hide.hidden,
            hidden_by: hide.hidden_by,
            reason: hide.reason,
            direct: hide.direct,
        }
    }
}

fn designer_item(designer: AdminDesigner) -> DesignerItem {
    DesignerItem {
        id: designer.id,
        name: designer.name,
        merged_into: designer.merged_into,
        hidden: designer.hide.into(),
    }
}

fn collection_item(collection: AdminCollection) -> CollectionItem {
    CollectionItem {
        id: collection.id,
        designer_id: collection.designer.id,
        designer_name: collection.designer.name,
        season_year: collection.season.year,
        season_term: collection.season.term.as_str().to_string(),
        season: season_label(collection.season),
        category: collection.category.as_str().to_string(),
        gender: collection.gender.as_str().to_string(),
        city: collection.city.map(city_item),
        merged_into: collection.merged_into,
        hidden: collection.hide.into(),
    }
}

fn city_item(city: CatalogueCity) -> CityItem {
    CityItem {
        id: city.id,
        name: city.name,
        country: city.country,
    }
}

fn image_collection_item(image_collection: AdminImageCollection) -> ImageCollectionItem {
    ImageCollectionItem {
        id: image_collection.id,
        kind: image_collection.kind.as_str().to_string(),
        source_ref: image_collection.source_ref,
        hidden: image_collection.hide.into(),
    }
}

pub(crate) fn image_item(image: AdminImage) -> ImageItem {
    ImageItem {
        id: image.id,
        position: image.position,
        listed: image.listed,
        last_seen_at: image.last_seen_at.to_rfc3339(),
        source_ref: image.source_ref,
        source_url: image.source_url,
        hidden: image.hide.into(),
        thumbnail: image.thumbnail.map(rendition_item),
        full: image.full.map(rendition_item),
    }
}

fn rendition_item(rendition: runway_storage::admin::AdminRendition) -> RenditionItem {
    RenditionItem {
        sha256: rendition.sha256,
        width: rendition.width,
        height: rendition.height,
        byte_size: rendition.byte_size.get(),
        content_type: rendition.content_type,
    }
}

pub(crate) fn record_path(id: RecordId) -> String {
    match id {
        RecordId::Designer(id) => format!("/designers/{id}"),
        RecordId::Collection(id) => format!("/collections/{id}"),
        RecordId::ImageCollection(id) => format!("/image-collections/{id}"),
        RecordId::Image(id) => format!("/images/{id}"),
    }
}

fn see_other(path: &str) -> Response {
    let location = HeaderValue::from_str(path).expect("a record path is a header value");
    (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response()
}

/// The status, code and message a failed Hide or Unhide answers with.
fn hide_failure(error: HideRecordError) -> (StatusCode, &'static str, String) {
    let message = error.to_string();
    match error {
        HideRecordError::NotFound => (StatusCode::NOT_FOUND, "not_found", message),
        HideRecordError::MergedInto { .. } => (StatusCode::CONFLICT, "hidden_not_merged", message),
        HideRecordError::InvalidReason => (StatusCode::BAD_REQUEST, "invalid_reason", message),
        other @ (HideRecordError::Database(_) | HideRecordError::Lookup(_)) => {
            tracing::error!(
                error = format!("{:#}", anyhow::Error::from(other)),
                "changing a record's Hidden state failed"
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the server could not answer the request".to_string(),
            )
        }
    }
}

fn season_label(season: Season) -> String {
    match season.term {
        SeasonTerm::YearOnly => season.year.to_string(),
        SeasonTerm::Cruise => format!("Cruise {}", season.year),
        SeasonTerm::SpringSummer => format!("Spring / Summer {}", season.year),
        SeasonTerm::Prefall => format!("Prefall {}", season.year),
        SeasonTerm::FallWinter => format!("Fall / Winter {}", season.year),
    }
}

fn page_size(value: Option<&str>) -> Result<i64, ApiError> {
    let Some(value) = value else {
        return Ok(DEFAULT_PAGE_SIZE);
    };
    let Ok(size) = value.parse::<i64>() else {
        return Err(invalid_page_size(value));
    };
    if !(1..=100).contains(&size) {
        return Err(invalid_page_size(value));
    }
    Ok(size)
}

fn invalid_page_size(value: &str) -> ApiError {
    ApiError::bad_request(
        "invalid_page_size",
        format!("page_size must be a whole number from 1 to 100: {value:?}"),
    )
}

fn parse_id<T: std::str::FromStr>(id: &str) -> Result<T, ApiError> {
    id.parse().map_err(|_| ApiError::not_found())
}

fn page_url(path: &str, q: Option<&str>, page_size: Option<&str>, cursor: &str) -> String {
    let mut query = Vec::new();
    if let Some(q) = q.filter(|q| !q.is_empty()) {
        query.push(("q", q));
    }
    if let Some(page_size) = page_size {
        query.push(("page_size", page_size));
    }
    query.push(("cursor", cursor));
    format!(
        "{path}?{}",
        serde_urlencoded::to_string(query).expect("a page URL encodes")
    )
}

async fn designers_for(
    state: &AdminState,
    query: &DesignersQuery,
) -> Result<(Vec<DesignerItem>, Option<String>), ApiError> {
    let page_size = page_size(query.page_size.as_deref())?;
    let search = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty());
    match search {
        Some(text) => {
            let after = query
                .cursor
                .as_deref()
                .map(cursor::decode_designer_search)
                .transpose()?;
            let page = state
                .storage
                .admin_designers_search(text, after.as_ref(), page_size)
                .await
                .map_err(|error| ApiError::internal(error.into()))?;
            Ok((
                page.designers.into_iter().map(designer_item).collect(),
                page.next.as_ref().map(cursor::encode_designer_search),
            ))
        }
        None => {
            let after = query
                .cursor
                .as_deref()
                .map(cursor::decode_designer)
                .transpose()?;
            let page = state
                .storage
                .admin_designers(after.as_ref(), page_size)
                .await
                .map_err(|error| ApiError::internal(error.into()))?;
            Ok((
                page.designers.into_iter().map(designer_item).collect(),
                page.next.as_ref().map(cursor::encode_designer),
            ))
        }
    }
}

/// The Designers list, with a typo-tolerant search.
#[utoipa::path(
    get,
    path = "/api/designers",
    params(
        ("q" = Option<String>, Query, description = "Search text; ranked by trigram distance."),
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
    ),
    responses(
        (status = 200, body = DesignerList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn designers_json(
    State(state): State<AdminState>,
    Query(query): Query<DesignersQuery>,
) -> Result<Json<DesignerList>, ApiError> {
    let (items, next_cursor) = designers_for(&state, &query).await?;
    Ok(Json(DesignerList { items, next_cursor }))
}

/// The Designers list page.
pub async fn designers(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Query(query): Query<DesignersQuery>,
) -> Result<Response, ApiError> {
    let (designers, next_cursor) = designers_for(&state, &query).await?;
    let q = query.q.as_deref().unwrap_or("").trim();
    let next_url = next_cursor
        .as_deref()
        .map(|next| page_url("/designers", Some(q), query.page_size.as_deref(), next))
        .unwrap_or_default();
    let csrf = admin::csrf_token(&session.token);
    render(
        &DesignersTemplate {
            csrf_token: &csrf,
            query: q,
            designers: &designers,
            next_url: &next_url,
        },
        StatusCode::OK,
    )
}

/// Up to a page of Collections matching the filters, Hidden and merged ones
/// listed and marked, and where to continue.
async fn collections_for(
    state: &AdminState,
    query: &CollectionQuery,
) -> Result<(Vec<CollectionItem>, Option<String>), ApiError> {
    let page_size = page_size(query.page_size.as_deref())?;
    let filter = query.filter()?;
    let after = query
        .cursor
        .as_deref()
        .map(cursor::decode_collection)
        .transpose()?;
    let page = state
        .storage
        .admin_collections(&filter, after.as_ref(), page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    Ok((
        page.collections.into_iter().map(collection_item).collect(),
        page.next.as_ref().map(cursor::encode_collection),
    ))
}

/// The Collections list, newest Season first, with filters for Designer,
/// Season, Category, Gender and City. Hidden and merged Collections are
/// listed and marked.
#[utoipa::path(
    get,
    path = "/api/collections",
    params(
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
        ("designer" = Option<i64>, Query, description = "A Designer's id; the Collections of Designers merged into it count too."),
        ("season_year" = Option<i16>, Query, description = "The Season's year."),
        ("season_term" = Option<String>, Query, description = "The Season's term, such as `spring_summer`."),
        ("category" = Option<String>, Query, description = "The Category, such as `ready_to_wear`."),
        ("gender" = Option<String>, Query, description = "The Gender: `women` or `men`."),
        ("city" = Option<i32>, Query, description = "A City's id."),
    ),
    responses(
        (status = 200, body = CollectionList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn collections_json(
    State(state): State<AdminState>,
    Query(query): Query<CollectionQuery>,
) -> Result<Json<CollectionList>, ApiError> {
    let (items, next_cursor) = collections_for(&state, &query).await?;
    Ok(Json(CollectionList { items, next_cursor }))
}

/// The Collections page, with its filters, and the Cities to pick from.
pub async fn collections(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Query(query): Query<CollectionQuery>,
) -> Result<Response, ApiError> {
    let (collections, next_cursor) = collections_for(&state, &query).await?;
    let next_url = next_cursor
        .as_deref()
        .map(|next| collections_page_url(&query, next))
        .unwrap_or_default();
    let cities = state
        .storage
        .catalogue_cities()
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let cities: Vec<CityOption> = cities
        .into_iter()
        .map(|city| CityOption {
            selected: query.city.as_deref().and_then(|id| id.parse().ok()) == Some(city.id),
            label: format!("{}, {}", city.name, city.country),
            id: city.id,
        })
        .collect();
    let filter = CollectionFilterView {
        designer: query.designer.clone().unwrap_or_default(),
        season_year: query.season_year.clone().unwrap_or_default(),
        season_term: query.season_term.clone().unwrap_or_default(),
        category: query.category.clone().unwrap_or_default(),
        gender: query.gender.clone().unwrap_or_default(),
    };
    let csrf = admin::csrf_token(&session.token);
    render(
        &CollectionsTemplate {
            csrf_token: &csrf,
            filter: &filter,
            cities: &cities,
            collections: &collections,
            next_url: &next_url,
        },
        StatusCode::OK,
    )
}

/// A Collections page's URL, keeping the filters and moving to `cursor`.
fn collections_page_url(query: &CollectionQuery, cursor: &str) -> String {
    let mut params: Vec<(&str, &str)> = Vec::new();
    for (name, value) in [
        ("designer", &query.designer),
        ("season_year", &query.season_year),
        ("season_term", &query.season_term),
        ("category", &query.category),
        ("gender", &query.gender),
        ("city", &query.city),
        ("page_size", &query.page_size),
    ] {
        if let Some(value) = value.as_deref().filter(|value| !value.is_empty()) {
            params.push((name, value));
        }
    }
    params.push(("cursor", cursor));
    format!(
        "/collections?{}",
        serde_urlencoded::to_string(params).expect("a page URL encodes")
    )
}

/// One Designer with its Source Links and Collections.
#[utoipa::path(
    get,
    path = "/api/designers/{id}",
    params(
        ("id" = i64, Path, description = "The Designer's id."),
        ("page_size" = Option<i64>, Query, description = "The most Collections to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
    ),
    responses(
        (status = 200, body = DesignerDetail),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn designer_json(
    State(state): State<AdminState>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<DesignerDetail>, ApiError> {
    let (designer, source_links, collections, next_cursor) =
        designer_detail(&state, parse_id(&id)?, &query).await?;
    Ok(Json(DesignerDetail {
        designer,
        source_links,
        collections,
        next_cursor,
    }))
}

/// One Designer's page.
pub async fn designer(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Response, ApiError> {
    let id = parse_id(&id)?;
    designer_view(&state, &session, id, &query, "", StatusCode::OK).await
}

async fn designer_view(
    state: &AdminState,
    session: &AdminSession,
    id: DesignerId,
    query: &PageQuery,
    error: &str,
    status: StatusCode,
) -> Result<Response, ApiError> {
    let (designer, source_links, collections, next_cursor) =
        designer_detail(state, id, query).await?;
    let next_url = next_cursor
        .as_deref()
        .map(|next| {
            page_url(
                &format!("/designers/{id}"),
                None,
                query.page_size.as_deref(),
                next,
            )
        })
        .unwrap_or_default();
    let designers = state
        .storage
        .designers()
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let csrf = admin::csrf_token(&session.token);
    render(
        &DesignerTemplate {
            csrf_token: &csrf,
            designer: &designer,
            source_links: &source_links,
            collections: &collections,
            designers: &designers,
            error,
            next_url: &next_url,
        },
        status,
    )
}

fn redirect_to(to: &str) -> Response {
    let mut response = StatusCode::SEE_OTHER.into_response();
    response.headers_mut().insert(
        header::LOCATION,
        HeaderValue::from_str(to).expect("a Designer page path is a valid header value"),
    );
    response
}

fn designer_merge_api_error(error: DesignerMergeError) -> ApiError {
    let message = error.to_string();
    let (status, code) = match &error {
        DesignerMergeError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        DesignerMergeError::SelfMerge => (StatusCode::CONFLICT, "merge_into_self"),
        DesignerMergeError::AlreadyMerged(_) => (StatusCode::CONFLICT, "already_merged"),
        DesignerMergeError::Cycle { .. } => (StatusCode::CONFLICT, "merge_cycle"),
        DesignerMergeError::Hidden => (StatusCode::CONFLICT, "merge_not_hidden"),
        DesignerMergeError::Database(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    };
    match error {
        error @ DesignerMergeError::Database(_) => ApiError::internal(error.into()),
        _ => ApiError::new(status, code, message),
    }
}

/// Merge one Designer into another from the Designer page's form.
pub async fn merge_designer_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    axum::Form(form): axum::Form<DesignerMergeForm>,
) -> Response {
    let Ok(id) = parse_id(&id) else {
        return ApiError::not_found().into_response();
    };
    let (survivor, merged) = match form.survivor.as_str() {
        "current" => (id, form.other_designer_id),
        "other" => (form.other_designer_id, id),
        _ => {
            return ApiError::bad_request(
                "invalid_survivor",
                "survivor must be `current` or `other`",
            )
            .into_response();
        }
    };
    match state
        .storage
        .merge_designers(session.id, survivor, merged)
        .await
    {
        Ok(()) => redirect_to(&format!("/designers/{survivor}")),
        Err(error) => {
            if let DesignerMergeError::Database(source) = &error {
                tracing::error!(
                    error = format!("{error}: {source}"),
                    "merging Designers failed"
                );
            }
            let status = match &error {
                DesignerMergeError::NotFound(_) => StatusCode::NOT_FOUND,
                DesignerMergeError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::CONFLICT,
            };
            let message = error.to_string();
            let query = PageQuery {
                page_size: None,
                cursor: None,
            };
            match designer_view(&state, &session, id, &query, &message, status).await {
                Ok(response) => response,
                Err(error) => error.into_response(),
            }
        }
    }
}

/// `POST /api/designers/merge`: fold one Designer into another, with the
/// Collection cascade and the audit entries in one transaction.
#[utoipa::path(
    post,
    path = "/api/designers/merge",
    request_body = DesignerMergeRequest,
    responses(
        (status = 204, description = "the Designer is merged, with its Collections"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn merge_designers_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<DesignerMergeRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .storage
        .merge_designers(session.id, request.survivor_id, request.merged_id)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(designer_merge_api_error)
}

/// The similarity threshold from the query, 0.5 when absent.
fn similarity_threshold(value: Option<&str>) -> Result<f32, ApiError> {
    let Some(value) = value.map(str::trim).filter(|text| !text.is_empty()) else {
        return Ok(DEFAULT_SIMILARITY_THRESHOLD);
    };
    let invalid = || {
        ApiError::bad_request(
            "invalid_threshold",
            format!("threshold must be a number from 0 to 1: {value:?}"),
        )
    };
    let Ok(threshold) = value.parse::<f32>() else {
        return Err(invalid());
    };
    if !(0.0..=1.0).contains(&threshold) {
        return Err(invalid());
    }
    Ok(threshold)
}

fn candidate_side_item(side: runway_storage::admin::MergeCandidateSide) -> CandidateSideItem {
    CandidateSideItem {
        id: side.id,
        name: side.name,
        source_names: side.source_names,
        collection_count: side.collection_count,
        thumbnails: side.thumbnails,
    }
}

fn candidate_item(candidate: MergeCandidate) -> MergeCandidateItem {
    MergeCandidateItem {
        similarity: candidate.similarity,
        designer: candidate_side_item(candidate.designer),
        other: candidate_side_item(candidate.other),
    }
}

async fn merge_candidates_for(
    state: &AdminState,
    query: &MergeCandidatesQuery,
) -> Result<(Vec<MergeCandidateItem>, Option<String>, f32), ApiError> {
    let threshold = similarity_threshold(query.threshold.as_deref())?;
    let page_size = page_size(query.page_size.as_deref())?;
    let after = query
        .cursor
        .as_deref()
        .map(cursor::decode_merge_candidate)
        .transpose()?;
    let page = state
        .storage
        .merge_candidates(threshold, after.as_ref(), page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    Ok((
        page.candidates.into_iter().map(candidate_item).collect(),
        page.next.as_ref().map(cursor::encode_merge_candidate),
        threshold,
    ))
}

fn merge_candidates_url(threshold: f32, page_size: Option<&str>, cursor: &str) -> String {
    let mut params: Vec<(&str, String)> = vec![("threshold", threshold.to_string())];
    if let Some(page_size) = page_size {
        params.push(("page_size", page_size.to_string()));
    }
    params.push(("cursor", cursor.to_string()));
    format!(
        "/merge-candidates?{}",
        serde_urlencoded::to_string(params).expect("a page URL encodes")
    )
}

async fn merge_candidates_page(
    state: &AdminState,
    session: &AdminSession,
    query: &MergeCandidatesQuery,
    error: &str,
    status: StatusCode,
) -> Result<Response, ApiError> {
    let (candidates, next_cursor, threshold) = merge_candidates_for(state, query).await?;
    let next_url = next_cursor
        .as_deref()
        .map(|next| merge_candidates_url(threshold, query.page_size.as_deref(), next))
        .unwrap_or_default();
    let csrf = admin::csrf_token(&session.token);
    render(
        &MergeCandidatesTemplate {
            csrf_token: &csrf,
            threshold,
            candidates: &candidates,
            next_url: &next_url,
            error,
        },
        status,
    )
}

/// The Merge Candidates page.
pub async fn merge_candidates(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Query(query): Query<MergeCandidatesQuery>,
) -> Result<Response, ApiError> {
    merge_candidates_page(&state, &session, &query, "", StatusCode::OK).await
}

fn empty_merge_candidates_query() -> MergeCandidatesQuery {
    MergeCandidatesQuery {
        threshold: None,
        page_size: None,
        cursor: None,
    }
}

/// Approve a Merge Candidate from the page: the chosen survivor keeps the
/// other Designer's Collections.
pub async fn approve_merge_candidate_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Form(form): Form<ApproveMergeCandidateForm>,
) -> Response {
    if form.survivor_id != form.designer_id && form.survivor_id != form.other_designer_id {
        return ApiError::bad_request(
            "invalid_survivor",
            "the survivor must be one of the two Designers",
        )
        .into_response();
    }
    let merged = if form.survivor_id == form.designer_id {
        form.other_designer_id
    } else {
        form.designer_id
    };
    match state
        .storage
        .approve_merge_candidate(session.id, form.survivor_id, merged)
        .await
    {
        Ok(()) => redirect_to(&format!("/designers/{}", form.survivor_id)),
        Err(error) => {
            if let DesignerMergeError::Database(source) = &error {
                tracing::error!(
                    error = format!("{error}: {source}"),
                    "approving a Merge Candidate failed"
                );
            }
            let status = match &error {
                DesignerMergeError::NotFound(_) => StatusCode::NOT_FOUND,
                DesignerMergeError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::CONFLICT,
            };
            let message = error.to_string();
            match merge_candidates_page(
                &state,
                &session,
                &empty_merge_candidates_query(),
                &message,
                status,
            )
            .await
            {
                Ok(response) => response,
                Err(error) => error.into_response(),
            }
        }
    }
}

fn reject_merge_candidate_api_error(error: RejectMergeCandidateError) -> ApiError {
    let message = error.to_string();
    match error {
        RejectMergeCandidateError::NotFound(_) => ApiError::not_found(),
        RejectMergeCandidateError::SameDesigner => {
            ApiError::new(StatusCode::CONFLICT, "invalid_pair", message)
        }
        error @ RejectMergeCandidateError::Database(_) => ApiError::internal(error.into()),
    }
}

/// Reject a Merge Candidate from the page, so it is never suggested again.
pub async fn reject_merge_candidate_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Form(form): Form<RejectMergeCandidateForm>,
) -> Response {
    match state
        .storage
        .reject_merge_candidate(session.id, form.designer_id, form.other_designer_id)
        .await
    {
        Ok(()) => redirect_to("/merge-candidates"),
        Err(error) => {
            if let RejectMergeCandidateError::Database(source) = &error {
                tracing::error!(
                    error = format!("{error}: {source}"),
                    "rejecting a Merge Candidate failed"
                );
            }
            let status = match &error {
                RejectMergeCandidateError::NotFound(_) => StatusCode::NOT_FOUND,
                RejectMergeCandidateError::SameDesigner => StatusCode::CONFLICT,
                RejectMergeCandidateError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            let message = error.to_string();
            match merge_candidates_page(
                &state,
                &session,
                &empty_merge_candidates_query(),
                &message,
                status,
            )
            .await
            {
                Ok(response) => response,
                Err(error) => error.into_response(),
            }
        }
    }
}

/// `GET /api/merge-candidates`: pairs of Designers whose names may be one
/// house, highest similarity first.
#[utoipa::path(
    get,
    path = "/api/merge-candidates",
    params(
        ("threshold" = Option<f64>, Query, description = "The least normalised-name similarity, 0 to 1; 0.5 when absent."),
        ("page_size" = Option<i64>, Query, description = "The most items to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
    ),
    responses(
        (status = 200, body = MergeCandidateList),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn merge_candidates_json(
    State(state): State<AdminState>,
    Query(query): Query<MergeCandidatesQuery>,
) -> Result<Json<MergeCandidateList>, ApiError> {
    let (items, next_cursor, _) = merge_candidates_for(&state, &query).await?;
    Ok(Json(MergeCandidateList { items, next_cursor }))
}

/// `POST /api/merge-candidates/approve`: keep one Designer, with the Collection
/// cascade and the `merge_candidate_approved` audit entry in one transaction.
#[utoipa::path(
    post,
    path = "/api/merge-candidates/approve",
    request_body = ApproveMergeCandidateRequest,
    responses(
        (status = 204, description = "the candidate is approved and its Designers merged"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn approve_merge_candidate_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<ApproveMergeCandidateRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .storage
        .approve_merge_candidate(session.id, request.survivor_id, request.merged_id)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(designer_merge_api_error)
}

/// `POST /api/merge-candidates/reject`: never suggest the pair again, with the
/// `merge_candidate_rejected` audit entry in one transaction.
#[utoipa::path(
    post,
    path = "/api/merge-candidates/reject",
    request_body = RejectMergeCandidateRequest,
    responses(
        (status = 204, description = "the pair is rejected, or was already"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn reject_merge_candidate_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<RejectMergeCandidateRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .storage
        .reject_merge_candidate(session.id, request.designer_id, request.other_designer_id)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(reject_merge_candidate_api_error)
}

async fn designer_detail(
    state: &AdminState,
    id: DesignerId,
    query: &PageQuery,
) -> Result<
    (
        DesignerItem,
        Vec<SourceLinkItem>,
        Vec<CollectionItem>,
        Option<String>,
    ),
    ApiError,
> {
    let Some(designer) = state
        .storage
        .admin_designer(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let page_size = page_size(query.page_size.as_deref())?;
    let after = query
        .cursor
        .as_deref()
        .map(cursor::decode_collection)
        .transpose()?;
    let source_links = state
        .storage
        .admin_designer_source_links(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
        .into_iter()
        .map(|link| SourceLinkItem {
            source: link.source,
            name: link.name,
        })
        .collect();
    let collections = state
        .storage
        .admin_designer_collections(id, after.as_ref(), page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let next_cursor = collections.next.as_ref().map(cursor::encode_collection);
    Ok((
        designer_item(designer),
        source_links,
        collections
            .collections
            .into_iter()
            .map(collection_item)
            .collect(),
        next_cursor,
    ))
}

/// One Collection with its Image Collections.
#[utoipa::path(
    get,
    path = "/api/collections/{id}",
    params(
        ("id" = i64, Path, description = "The Collection's id."),
        ("page_size" = Option<i64>, Query, description = "The most Image Collections to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
    ),
    responses(
        (status = 200, body = CollectionDetail),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn collection_json(
    State(state): State<AdminState>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<CollectionDetail>, ApiError> {
    let (collection, image_collections, next_cursor) =
        collection_detail(&state, parse_id(&id)?, &query).await?;
    Ok(Json(CollectionDetail {
        collection,
        image_collections,
        next_cursor,
    }))
}

/// One Collection's page.
pub async fn collection(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Response, ApiError> {
    render_collection_page(&state, &session, parse_id(&id)?, &query, "", StatusCode::OK).await
}

async fn render_collection_page(
    state: &AdminState,
    session: &AdminSession,
    id: CollectionId,
    query: &PageQuery,
    error: &str,
    status: StatusCode,
) -> Result<Response, ApiError> {
    let (collection, image_collections, next_cursor) = collection_detail(state, id, query).await?;
    let next_url = next_cursor
        .as_deref()
        .map(|next| {
            page_url(
                &format!("/collections/{id}"),
                None,
                query.page_size.as_deref(),
                next,
            )
        })
        .unwrap_or_default();
    let csrf = admin::csrf_token(&session.token);
    render(
        &CollectionTemplate {
            csrf_token: &csrf,
            collection: &collection,
            image_collections: &image_collections,
            next_url: &next_url,
            error,
        },
        status,
    )
}

fn collection_merge_api_error(error: CollectionMergeError) -> ApiError {
    let message = error.to_string();
    let (status, code) = match &error {
        CollectionMergeError::NotFound(_) => (StatusCode::NOT_FOUND, "not_found"),
        CollectionMergeError::SelfMerge => (StatusCode::CONFLICT, "merge_into_self"),
        CollectionMergeError::AlreadyMerged(_) => (StatusCode::CONFLICT, "already_merged"),
        CollectionMergeError::Cycle { .. } => (StatusCode::CONFLICT, "merge_cycle"),
        CollectionMergeError::Hidden => (StatusCode::CONFLICT, "merge_not_hidden"),
        CollectionMergeError::Mismatch(_) => (StatusCode::CONFLICT, "merge_mismatch"),
        CollectionMergeError::Database(_) => (StatusCode::INTERNAL_SERVER_ERROR, "internal"),
    };
    match error {
        error @ CollectionMergeError::Database(_) => ApiError::internal(error.into()),
        _ => ApiError::new(status, code, message),
    }
}

/// Merge one Collection into another from the Collection page's form.
pub async fn merge_collection_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    axum::Form(form): axum::Form<CollectionMergeForm>,
) -> Response {
    let Ok(id) = parse_id(&id) else {
        return ApiError::not_found().into_response();
    };
    let (survivor, merged) = match form.survivor.as_str() {
        "current" => (id, form.other_collection_id),
        "other" => (form.other_collection_id, id),
        _ => {
            return ApiError::bad_request(
                "invalid_survivor",
                "survivor must be `current` or `other`",
            )
            .into_response();
        }
    };
    match state
        .storage
        .merge_collections(session.id, survivor, merged)
        .await
    {
        Ok(()) => redirect_to(&format!("/collections/{survivor}")),
        Err(error) => {
            if let CollectionMergeError::Database(source) = &error {
                tracing::error!(
                    error = format!("{error}: {source}"),
                    "merging Collections failed"
                );
            }
            let status = match &error {
                CollectionMergeError::NotFound(_) => StatusCode::NOT_FOUND,
                CollectionMergeError::Database(_) => StatusCode::INTERNAL_SERVER_ERROR,
                _ => StatusCode::CONFLICT,
            };
            let message = error.to_string();
            let query = PageQuery {
                page_size: None,
                cursor: None,
            };
            match render_collection_page(&state, &session, id, &query, &message, status).await {
                Ok(response) => response,
                Err(error) => error.into_response(),
            }
        }
    }
}

/// `POST /api/collections/merge`: fold one Collection into another, with its
/// `collections_merged` audit entry in one transaction.
#[utoipa::path(
    post,
    path = "/api/collections/merge",
    request_body = CollectionMergeRequest,
    responses(
        (status = 204, description = "the Collection is merged"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn merge_collections_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<CollectionMergeRequest>,
) -> Result<StatusCode, ApiError> {
    state
        .storage
        .merge_collections(session.id, request.survivor_id, request.merged_id)
        .await
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(collection_merge_api_error)
}

async fn collection_detail(
    state: &AdminState,
    id: CollectionId,
    query: &PageQuery,
) -> Result<(CollectionItem, Vec<ImageCollectionItem>, Option<String>), ApiError> {
    let Some(collection) = state
        .storage
        .admin_collection(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let page_size = page_size(query.page_size.as_deref())?;
    let after = query
        .cursor
        .as_deref()
        .map(cursor::decode_id)
        .transpose()?
        .map(ImageCollectionId::new);
    let image_collections = state
        .storage
        .admin_collection_image_collections(id, after, page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let next_cursor = image_collections.next.map(|id| cursor::encode_id(id.get()));
    Ok((
        collection_item(collection),
        image_collections
            .image_collections
            .into_iter()
            .map(image_collection_item)
            .collect(),
        next_cursor,
    ))
}

/// One Image Collection with its Images.
#[utoipa::path(
    get,
    path = "/api/image-collections/{id}",
    params(
        ("id" = i64, Path, description = "The Image Collection's id."),
        ("page_size" = Option<i64>, Query, description = "The most Images to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The previous page's next_cursor."),
    ),
    responses(
        (status = 200, body = ImageCollectionDetail),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn image_collection_json(
    State(state): State<AdminState>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Json<ImageCollectionDetail>, ApiError> {
    let (image_collection, collection, images, next_cursor) =
        image_collection_detail(&state, parse_id(&id)?, &query).await?;
    Ok(Json(ImageCollectionDetail {
        image_collection,
        collection,
        images,
        next_cursor,
    }))
}

/// One Image Collection's page.
pub async fn image_collection(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Query(query): Query<PageQuery>,
) -> Result<Response, ApiError> {
    render_image_collection_page(&state, &session, parse_id(&id)?, &query, "", StatusCode::OK).await
}

async fn render_image_collection_page(
    state: &AdminState,
    session: &AdminSession,
    id: ImageCollectionId,
    query: &PageQuery,
    error: &str,
    status: StatusCode,
) -> Result<Response, ApiError> {
    let (image_collection, collection, images, next_cursor) =
        image_collection_detail(state, id, query).await?;
    let next_url = next_cursor
        .as_deref()
        .map(|next| {
            page_url(
                &format!("/image-collections/{id}"),
                None,
                query.page_size.as_deref(),
                next,
            )
        })
        .unwrap_or_default();
    let csrf = admin::csrf_token(&session.token);
    render(
        &ImageCollectionTemplate {
            csrf_token: &csrf,
            image_collection: &image_collection,
            collection: &collection,
            images: &images,
            next_url: &next_url,
            error,
        },
        status,
    )
}

async fn image_collection_detail(
    state: &AdminState,
    id: ImageCollectionId,
    query: &PageQuery,
) -> Result<
    (
        ImageCollectionItem,
        CollectionItem,
        Vec<ImageItem>,
        Option<String>,
    ),
    ApiError,
> {
    let Some(image_collection) = state
        .storage
        .admin_image_collection(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let Some(collection) = state
        .storage
        .admin_collection(image_collection.collection_id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let page_size = page_size(query.page_size.as_deref())?;
    let after = query
        .cursor
        .as_deref()
        .map(cursor::decode_image)
        .transpose()?;
    let images = state
        .storage
        .admin_image_collection_images(id, after.as_ref(), page_size)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let next_cursor = images.next.as_ref().map(cursor::encode_image);
    Ok((
        image_collection_item(image_collection),
        collection_item(collection),
        images.images.into_iter().map(image_item).collect(),
        next_cursor,
    ))
}

/// One Image with its full Rendition and metadata.
#[utoipa::path(
    get,
    path = "/api/images/{id}",
    params(
        ("id" = i64, Path, description = "The Image's id."),
    ),
    responses(
        (status = 200, body = ImageDetail),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn image_json(
    State(state): State<AdminState>,
    Path(id): Path<String>,
) -> Result<Json<ImageDetail>, ApiError> {
    let detail = image_detail(&state, parse_id(&id)?).await?;
    Ok(Json(detail))
}

/// One Image's page.
pub async fn image(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    render_image_page(&state, &session, parse_id(&id)?, "", StatusCode::OK).await
}

async fn render_image_page(
    state: &AdminState,
    session: &AdminSession,
    id: ImageId,
    error: &str,
    status: StatusCode,
) -> Result<Response, ApiError> {
    let detail = image_detail(state, id).await?;
    let csrf = admin::csrf_token(&session.token);
    render(
        &ImageTemplate {
            csrf_token: &csrf,
            detail: &detail,
            error,
        },
        status,
    )
}

async fn image_detail(state: &AdminState, id: ImageId) -> Result<ImageDetail, ApiError> {
    let Some(detail) = state
        .storage
        .admin_image(id)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    Ok(ImageDetail {
        image: image_item(detail.image),
        image_collection: image_collection_item(detail.image_collection),
        collection: collection_item(detail.collection),
    })
}

fn empty_page_query() -> PageQuery {
    PageQuery {
        page_size: None,
        cursor: None,
    }
}

async fn render_record_page(
    state: &AdminState,
    session: &AdminSession,
    id: RecordId,
    error: &str,
    status: StatusCode,
) -> Response {
    let result = match id {
        RecordId::Designer(id) => {
            designer_view(state, session, id, &empty_page_query(), error, status).await
        }
        RecordId::Collection(id) => {
            render_collection_page(state, session, id, &empty_page_query(), error, status).await
        }
        RecordId::ImageCollection(id) => {
            render_image_collection_page(state, session, id, &empty_page_query(), error, status)
                .await
        }
        RecordId::Image(id) => render_image_page(state, session, id, error, status).await,
    };
    result.unwrap_or_else(|error| error.into_response())
}

async fn record_hide_form(
    state: &AdminState,
    session: &AdminSession,
    id: RecordId,
    reason: Option<String>,
) -> Response {
    match state
        .storage
        .hide_record(session.id, id, reason.as_deref())
        .await
    {
        Ok(_) => see_other(&record_path(id)),
        Err(error) => {
            let (status, _, message) = hide_failure(error);
            render_record_page(state, session, id, &message, status).await
        }
    }
}

async fn record_unhide_form(state: &AdminState, session: &AdminSession, id: RecordId) -> Response {
    match state.storage.unhide_record(session.id, id).await {
        Ok(_) => see_other(&record_path(id)),
        Err(error) => {
            let (status, _, message) = hide_failure(error);
            render_record_page(state, session, id, &message, status).await
        }
    }
}

async fn record_hide_json(
    state: &AdminState,
    session: &AdminSession,
    id: RecordId,
    reason: Option<String>,
) -> Response {
    match state
        .storage
        .hide_record(session.id, id, reason.as_deref())
        .await
    {
        Ok(hide) => Json(HideState::from(hide)).into_response(),
        Err(error) => {
            let (status, code, message) = hide_failure(error);
            ApiError::new(status, code, message).into_response()
        }
    }
}

async fn record_unhide_json(state: &AdminState, session: &AdminSession, id: RecordId) -> Response {
    match state.storage.unhide_record(session.id, id).await {
        Ok(hide) => Json(HideState::from(hide)).into_response(),
        Err(error) => {
            let (status, code, message) = hide_failure(error);
            ApiError::new(status, code, message).into_response()
        }
    }
}

/// Hide a Designer from its page.
pub async fn hide_designer_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Form(request): Form<HideRequest>,
) -> Response {
    let Ok(id) = id.parse::<DesignerId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_form(&state, &session, RecordId::Designer(id), request.reason).await
}

/// Unhide a Designer from its page.
pub async fn unhide_designer_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<DesignerId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_form(&state, &session, RecordId::Designer(id)).await
}

/// Hide a Collection from its page.
pub async fn hide_collection_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Form(request): Form<HideRequest>,
) -> Response {
    let Ok(id) = id.parse::<CollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_form(&state, &session, RecordId::Collection(id), request.reason).await
}

/// Unhide a Collection from its page.
pub async fn unhide_collection_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<CollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_form(&state, &session, RecordId::Collection(id)).await
}

/// Hide an Image Collection from its page.
pub async fn hide_image_collection_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Form(request): Form<HideRequest>,
) -> Response {
    let Ok(id) = id.parse::<ImageCollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_form(
        &state,
        &session,
        RecordId::ImageCollection(id),
        request.reason,
    )
    .await
}

/// Unhide an Image Collection from its page.
pub async fn unhide_image_collection_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<ImageCollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_form(&state, &session, RecordId::ImageCollection(id)).await
}

/// Hide an Image from its page.
pub async fn hide_image_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    Form(request): Form<HideRequest>,
) -> Response {
    let Ok(id) = id.parse::<ImageId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_form(&state, &session, RecordId::Image(id), request.reason).await
}

/// Unhide an Image from its page.
pub async fn unhide_image_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<ImageId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_form(&state, &session, RecordId::Image(id)).await
}

/// `POST /api/designers/{id}/hide`: hide a Designer, with its `record_hidden`
/// audit entry.
#[utoipa::path(
    post,
    path = "/api/designers/{id}/hide",
    params(("id" = i64, Path, description = "The Designer's id.")),
    request_body = HideRequest,
    responses(
        (status = 200, body = HideState),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn hide_designer_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    request: Option<Json<HideRequest>>,
) -> Response {
    let Ok(id) = id.parse::<DesignerId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_json(
        &state,
        &session,
        RecordId::Designer(id),
        request.and_then(|request| request.0.reason),
    )
    .await
}

/// `POST /api/designers/{id}/unhide`: unhide a Designer, with its
/// `record_unhidden` audit entry.
#[utoipa::path(
    post,
    path = "/api/designers/{id}/unhide",
    params(("id" = i64, Path, description = "The Designer's id.")),
    responses(
        (status = 200, body = HideState),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn unhide_designer_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<DesignerId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_json(&state, &session, RecordId::Designer(id)).await
}

/// `POST /api/collections/{id}/hide`: hide a Collection, with its
/// `record_hidden` audit entry.
#[utoipa::path(
    post,
    path = "/api/collections/{id}/hide",
    params(("id" = i64, Path, description = "The Collection's id.")),
    request_body = HideRequest,
    responses(
        (status = 200, body = HideState),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn hide_collection_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    request: Option<Json<HideRequest>>,
) -> Response {
    let Ok(id) = id.parse::<CollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_json(
        &state,
        &session,
        RecordId::Collection(id),
        request.and_then(|request| request.0.reason),
    )
    .await
}

/// `POST /api/collections/{id}/unhide`: unhide a Collection, with its
/// `record_unhidden` audit entry.
#[utoipa::path(
    post,
    path = "/api/collections/{id}/unhide",
    params(("id" = i64, Path, description = "The Collection's id.")),
    responses(
        (status = 200, body = HideState),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn unhide_collection_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<CollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_json(&state, &session, RecordId::Collection(id)).await
}

/// `POST /api/image-collections/{id}/hide`: hide an Image Collection, with its
/// `record_hidden` audit entry.
#[utoipa::path(
    post,
    path = "/api/image-collections/{id}/hide",
    params(("id" = i64, Path, description = "The Image Collection's id.")),
    request_body = HideRequest,
    responses(
        (status = 200, body = HideState),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn hide_image_collection_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    request: Option<Json<HideRequest>>,
) -> Response {
    let Ok(id) = id.parse::<ImageCollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_json(
        &state,
        &session,
        RecordId::ImageCollection(id),
        request.and_then(|request| request.0.reason),
    )
    .await
}

/// `POST /api/image-collections/{id}/unhide`: unhide an Image Collection, with
/// its `record_unhidden` audit entry.
#[utoipa::path(
    post,
    path = "/api/image-collections/{id}/unhide",
    params(("id" = i64, Path, description = "The Image Collection's id.")),
    responses(
        (status = 200, body = HideState),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn unhide_image_collection_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<ImageCollectionId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_json(&state, &session, RecordId::ImageCollection(id)).await
}

/// `POST /api/images/{id}/hide`: hide an Image, with its `record_hidden` audit
/// entry.
#[utoipa::path(
    post,
    path = "/api/images/{id}/hide",
    params(("id" = i64, Path, description = "The Image's id.")),
    request_body = HideRequest,
    responses(
        (status = 200, body = HideState),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn hide_image_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
    request: Option<Json<HideRequest>>,
) -> Response {
    let Ok(id) = id.parse::<ImageId>() else {
        return ApiError::not_found().into_response();
    };
    record_hide_json(
        &state,
        &session,
        RecordId::Image(id),
        request.and_then(|request| request.0.reason),
    )
    .await
}

/// `POST /api/images/{id}/unhide`: unhide an Image, with its `record_unhidden`
/// audit entry.
#[utoipa::path(
    post,
    path = "/api/images/{id}/unhide",
    params(("id" = i64, Path, description = "The Image's id.")),
    responses(
        (status = 200, body = HideState),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn unhide_image_json(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let Ok(id) = id.parse::<ImageId>() else {
        return ApiError::not_found().into_response();
    };
    record_unhide_json(&state, &session, RecordId::Image(id)).await
}

/// The Console's own Rendition route: any stored object, Hidden or not, to a
/// signed-in Admin, cached privately and never publicly.
pub async fn rendition(
    State(state): State<AdminState>,
    Path(sha256): Path<String>,
) -> Result<Response, ApiError> {
    let Some(digest) = decode_hex(&sha256) else {
        return Err(ApiError::not_found());
    };
    if digest.len() != 32 {
        return Err(ApiError::not_found());
    }
    let Some(content_type) = state
        .storage
        .admin_stored_object(&digest)
        .await
        .map_err(|error| ApiError::internal(error.into()))?
    else {
        return Err(ApiError::not_found());
    };
    let stream = state
        .storage
        .rendition_stream(&digest)
        .await
        .map_err(|error| ApiError::internal(error.into()))?;
    let content_length = stream.content_length();
    let mut response = Response::new(Body::new(stream));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_str(&content_type).map_err(|error| {
            ApiError::internal(anyhow::Error::new(error).context("a stored Content-Type"))
        })?,
    );
    if let Some(content_length) = content_length {
        response
            .headers_mut()
            .insert(header::CONTENT_LENGTH, HeaderValue::from(content_length));
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("private"));
    Ok(response)
}

pub(crate) fn decode_hex(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    text.as_bytes()
        .chunks(2)
        .map(|pair| {
            let high = hex_digit(pair[0])?;
            let low = hex_digit(pair[1])?;
            Some(high << 4 | low)
        })
        .collect()
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn render<T: Template>(template: &T, status: StatusCode) -> Result<Response, ApiError> {
    template
        .render()
        .map(|html| (status, Html(html)).into_response())
        .map_err(|error| ApiError::internal(anyhow::Error::new(error)))
}

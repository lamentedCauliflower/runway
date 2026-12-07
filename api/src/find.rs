//! The Admin Console's Find lookup: a Rendition URL or sha256 lists the Images
//! that use the stored object, and a Catalogue API URL or a kind and an id
//! opens that record's page.

use askama::Template;
use axum::Json;
use axum::extract::{Extension, Query, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderValue};
use axum::response::{Html, IntoResponse, Response};
use runway_storage::admin::{AdminImage, RecordKind};
use runway_storage::{CollectionId, DesignerId, ImageCollectionId, ImageId};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::admin_catalogue::{ImageItem, image_item, record_path};
use crate::app::AdminState;
use crate::error::{ApiError, ErrorBody};
use crate::templates::FindTemplate;

#[derive(Debug, Deserialize)]
pub struct FindQuery {
    pub q: Option<String>,
}

/// The record a Find query names.
#[derive(Debug, Serialize, ToSchema)]
pub struct FindRecord {
    /// `designer`, `collection`, `image-collection` or `image`.
    pub kind: String,
    pub id: i64,
    /// The record's Console page.
    pub path: String,
}

/// What one Find query found: a record, or the Images using a stored object.
#[derive(Debug, Serialize, ToSchema)]
pub struct FindResult {
    pub record: Option<FindRecord>,
    /// The lowercase hex sha256 when the query named a Rendition.
    pub sha256: Option<String>,
    /// The Images with a Rendition of that object, Hidden ones included.
    pub images: Vec<ImageItem>,
}

#[derive(Debug)]
enum Parsed {
    Record(RecordKind, i64),
    Rendition(Vec<u8>),
}

#[derive(Debug)]
enum Resolved {
    Record(RecordKind, i64),
    Rendition {
        sha256: String,
        images: Vec<AdminImage>,
    },
}

#[derive(Debug)]
enum LookupError {
    Invalid(String),
    UnknownRecord(RecordKind, i64),
    UnknownRendition,
    Other(anyhow::Error),
}

impl LookupError {
    fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid(message.into())
    }

    fn status(&self) -> StatusCode {
        match self {
            Self::Invalid(_) => StatusCode::BAD_REQUEST,
            Self::UnknownRecord(..) | Self::UnknownRendition => StatusCode::NOT_FOUND,
            Self::Other(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    fn message(&self) -> String {
        match self {
            Self::Invalid(message) => message.clone(),
            Self::UnknownRecord(kind, id) => {
                format!("No {} has id {id}.", kind_label(*kind))
            }
            Self::UnknownRendition => "No Rendition has that sha256.".to_string(),
            Self::Other(_) => "The server could not answer the request.".to_string(),
        }
    }

    fn api_error(self) -> ApiError {
        let status = self.status();
        let message = self.message();
        match self {
            Self::Invalid(message) => ApiError::bad_request("invalid_query", message),
            Self::Other(error) => ApiError::internal(error),
            Self::UnknownRecord(..) | Self::UnknownRendition => {
                ApiError::new(status, "not_found", message)
            }
        }
    }
}

fn kind_label(kind: RecordKind) -> &'static str {
    match kind {
        RecordKind::Designer => "designer",
        RecordKind::Collection => "collection",
        RecordKind::ImageCollection => "image-collection",
        RecordKind::Image => "image",
    }
}

fn kind(token: &str) -> Option<RecordKind> {
    match token.to_ascii_lowercase().as_str() {
        "designer" | "designers" => Some(RecordKind::Designer),
        "collection" | "collections" => Some(RecordKind::Collection),
        "image-collection" | "image-collections" | "image_collection" | "image_collections" => {
            Some(RecordKind::ImageCollection)
        }
        "image" | "images" => Some(RecordKind::Image),
        _ => None,
    }
}

fn record(kind: RecordKind, id: &str) -> Result<Parsed, LookupError> {
    match id.parse() {
        Ok(id) => Ok(Parsed::Record(kind, id)),
        Err(_) => Err(LookupError::invalid(format!(
            "{id:?} does not name a record."
        ))),
    }
}

/// The part of a Catalogue API URL after `/v1/`, whether or not it has a host.
fn api_path(text: &str) -> Option<&str> {
    match text.find("/v1/") {
        Some(start) => Some(&text[start + 4..]),
        None => text.strip_prefix("v1/"),
    }
}

fn parse_lookup(query: &str) -> Result<Parsed, LookupError> {
    let text = query.trim();
    if text.is_empty() {
        return Err(LookupError::invalid(
            "Type a Rendition URL, a Catalogue API URL, or a kind and an id.",
        ));
    }
    if text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        let digest =
            crate::admin_catalogue::decode_hex(text).expect("64 hex digits decode to a sha256");
        return Ok(Parsed::Rendition(digest));
    }
    if let Some(path) = api_path(text) {
        let path = path.split(['?', '#']).next().unwrap_or(path);
        let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        return match segments.as_slice() {
            ["designers", id] => record(RecordKind::Designer, id),
            ["collections", id] => record(RecordKind::Collection, id),
            ["image-collections", id, "images"] => record(RecordKind::ImageCollection, id),
            ["images", id] => record(RecordKind::Image, id),
            ["renditions", sha256] => match crate::admin_catalogue::decode_hex(sha256) {
                Some(digest) if digest.len() == 32 => Ok(Parsed::Rendition(digest)),
                _ => Err(LookupError::invalid(format!(
                    "{text:?} does not name a record."
                ))),
            },
            _ => Err(LookupError::invalid(format!(
                "{text:?} does not name a record."
            ))),
        };
    }

    let normalized = text.replace(['/', ':', '#', '='], " ");
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    let (kind, id) = match tokens.as_slice() {
        [token, id] => (kind(token), *id),
        ["image", collection, id] if matches!(*collection, "collection" | "collections") => {
            (Some(RecordKind::ImageCollection), *id)
        }
        _ => (None, ""),
    };
    if let Some(kind) = kind {
        return record(kind, id);
    }
    if !tokens.is_empty()
        && tokens
            .iter()
            .all(|token| token.chars().all(|c| c.is_ascii_digit()))
    {
        return Err(LookupError::invalid(
            "Say which kind and the id, such as `image 42` or `designers/42`.",
        ));
    }
    Err(LookupError::invalid(format!(
        "{text:?} does not name a record."
    )))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn record_exists(
    state: &AdminState,
    kind: RecordKind,
    id: i64,
) -> Result<bool, anyhow::Error> {
    match kind {
        RecordKind::Designer => Ok(state
            .storage
            .admin_designer(DesignerId::new(id))
            .await?
            .is_some()),
        RecordKind::Collection => Ok(state
            .storage
            .admin_collection(CollectionId::new(id))
            .await?
            .is_some()),
        RecordKind::ImageCollection => Ok(state
            .storage
            .admin_image_collection(ImageCollectionId::new(id))
            .await?
            .is_some()),
        RecordKind::Image => Ok(state.storage.admin_image(ImageId::new(id)).await?.is_some()),
    }
}

async fn resolve(state: &AdminState, query: &str) -> Result<Resolved, LookupError> {
    match parse_lookup(query)? {
        Parsed::Record(kind, id) => {
            if record_exists(state, kind, id)
                .await
                .map_err(LookupError::Other)?
            {
                Ok(Resolved::Record(kind, id))
            } else {
                Err(LookupError::UnknownRecord(kind, id))
            }
        }
        Parsed::Rendition(digest) => {
            let sha256 = hex(&digest);
            let images = state
                .storage
                .admin_images_by_rendition(&digest)
                .await
                .map_err(|error| LookupError::Other(error.into()))?;
            if images.is_empty() {
                Err(LookupError::UnknownRendition)
            } else {
                Ok(Resolved::Rendition { sha256, images })
            }
        }
    }
}

fn see_other(path: &str) -> Response {
    let location = HeaderValue::from_str(path).expect("a record path is a header value");
    (StatusCode::SEE_OTHER, [(header::LOCATION, location)]).into_response()
}

fn render<T: Template>(template: &T, status: StatusCode) -> Response {
    match template.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(error) => ApiError::internal(anyhow::Error::new(error)).into_response(),
    }
}

/// The Find page: a record redirects to its page, a Rendition lists its Images,
/// and an unknown or unparsable query says so on the page.
pub async fn find_page(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Query(query): Query<FindQuery>,
) -> Response {
    let query = query.q.unwrap_or_default();
    let csrf = admin::csrf_token(&session.token);
    match resolve(&state, &query).await {
        Ok(Resolved::Record(kind, id)) => see_other(&record_path(kind, id)),
        Ok(Resolved::Rendition { sha256, images }) => {
            let images: Vec<ImageItem> = images.into_iter().map(image_item).collect();
            render(
                &FindTemplate {
                    csrf_token: &csrf,
                    message: "",
                    sha256: &sha256,
                    images: &images,
                },
                StatusCode::OK,
            )
        }
        Err(error) => {
            let message = error.message();
            render(
                &FindTemplate {
                    csrf_token: &csrf,
                    message: &message,
                    sha256: "",
                    images: &[],
                },
                error.status(),
            )
        }
    }
}

/// `GET /api/find?q=…`: the same lookup as the Find box, as JSON.
#[utoipa::path(
    get,
    path = "/api/find",
    params(
        ("q" = String, Query, description = "A Rendition URL or sha256, a Catalogue API URL, or a kind and an id."),
    ),
    responses(
        (status = 200, body = FindResult),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn find_json(
    State(state): State<AdminState>,
    Query(query): Query<FindQuery>,
) -> Result<Json<FindResult>, ApiError> {
    let query = query.q.unwrap_or_default();
    match resolve(&state, &query).await {
        Ok(Resolved::Record(kind, id)) => Ok(Json(FindResult {
            record: Some(FindRecord {
                kind: kind_label(kind).to_string(),
                id,
                path: record_path(kind, id),
            }),
            sha256: None,
            images: Vec::new(),
        })),
        Ok(Resolved::Rendition { sha256, images }) => Ok(Json(FindResult {
            record: None,
            sha256: Some(sha256),
            images: images.into_iter().map(image_item).collect(),
        })),
        Err(error) => Err(error.api_error()),
    }
}

#[cfg(test)]
mod tests {
    use super::{Parsed, parse_lookup};

    fn record(query: &str) -> (&'static str, i64) {
        match parse_lookup(query).expect("a record lookup") {
            Parsed::Record(kind, id) => (
                match kind {
                    runway_storage::admin::RecordKind::Designer => "designer",
                    runway_storage::admin::RecordKind::Collection => "collection",
                    runway_storage::admin::RecordKind::ImageCollection => "image-collection",
                    runway_storage::admin::RecordKind::Image => "image",
                },
                id,
            ),
            Parsed::Rendition(_) => panic!("{query:?} is not a record"),
        }
    }

    fn sha(query: &str) -> String {
        match parse_lookup(query).expect("a Rendition lookup") {
            Parsed::Rendition(digest) => super::hex(&digest),
            Parsed::Record(..) => panic!("{query:?} is not a Rendition"),
        }
    }

    #[test]
    fn catalogue_urls_kinds_and_sha256s_parse() {
        let digest = "a".repeat(64);
        assert_eq!(
            record("https://catalogue.example/v1/designers/42?x=1"),
            ("designer", 42)
        );
        assert_eq!(record("/v1/collections/7"), ("collection", 7));
        assert_eq!(
            record("https://catalogue.example/v1/image-collections/9/images"),
            ("image-collection", 9)
        );
        assert_eq!(record("images/11"), ("image", 11));
        assert_eq!(record("image 12"), ("image", 12));
        assert_eq!(record("image collection 13"), ("image-collection", 13));
        assert_eq!(
            sha(&format!("https://catalogue.example/v1/renditions/{digest}")),
            digest
        );
        assert_eq!(sha(&digest), digest);
    }

    #[test]
    fn an_unknown_shape_says_what_is_wrong() {
        assert!(
            parse_lookup("123")
                .unwrap_err()
                .message()
                .contains("Say which kind")
        );
        assert!(format!("{:?}", parse_lookup("nonsense").unwrap_err()).contains("nonsense"));
        assert!(
            parse_lookup("/v1/images/not-an-id")
                .unwrap_err()
                .message()
                .contains("does not name a record")
        );
        assert!(
            parse_lookup(&format!("/v1/renditions/{}", "z".repeat(64)))
                .unwrap_err()
                .message()
                .contains("does not name a record"),
            "a sha256 URL of 64 non-hex characters is unparsable, not a panic"
        );
    }
}

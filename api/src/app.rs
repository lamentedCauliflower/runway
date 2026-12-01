//! The HTTP side of `runway-api`: the public Catalogue API under `/v1`.

use std::sync::Arc;

use axum::extract::State;
use axum::response::Html;
use axum::routing::get;
use axum::{Json, Router, middleware};
use runway_storage::Storage;
use tower_http::cors::CorsLayer;
use utoipa::openapi::OpenApi;

use crate::auth;
use crate::openapi;
use crate::routes;

#[derive(Clone)]
pub struct AppState {
    pub storage: Storage,
    pub openapi: Arc<OpenApi>,
    /// `RUNWAY_API_PUBLIC_URL`, the base of Rendition URLs.
    pub public_url: Arc<str>,
}

/// The whole Catalogue API. `/v1` endpoints other than the document, its docs
/// page and Rendition bytes pass through the API key check; CORS wraps both, so
/// a preflight is answered before the check and never needs a key.
pub fn router(storage: Storage, openapi: OpenApi, cors: CorsLayer, public_url: String) -> Router {
    let state = AppState {
        storage,
        openapi: Arc::new(openapi),
        public_url: public_url.into(),
    };
    let protected = Router::new()
        .route("/v1/designers", get(routes::designers))
        .route("/v1/designers/{id}", get(routes::designer))
        .route("/v1/collections", get(routes::collections))
        .route("/v1/collections/{id}", get(routes::collection))
        .route(
            "/v1/image-collections/{id}/images",
            get(routes::image_collection_images),
        )
        .route("/v1/images", get(routes::images))
        .route("/v1/images/batch", get(routes::images_batch))
        .route("/v1/images/{id}", get(routes::image))
        .route("/v1/cities", get(routes::cities))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_api_key,
        ));
    let public = Router::new()
        .route("/v1/renditions/{sha256}", get(routes::rendition))
        .route("/v1/openapi.json", get(document))
        .route("/v1/docs", get(docs));
    protected.merge(public).layer(cors).with_state(state)
}

async fn document(State(state): State<AppState>) -> Json<OpenApi> {
    Json(state.openapi.as_ref().clone())
}

async fn docs() -> Html<&'static str> {
    Html(openapi::DOCS_HTML)
}

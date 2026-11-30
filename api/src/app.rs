//! The HTTP side of `runway-api`: the public Catalogue API under `/v1` and the
//! Admin Console on its own port.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::State;
use axum::response::Html;
use axum::routing::{delete, get, post};
use axum::{Json, Router, middleware};
use runway_storage::Storage;
use tower_http::cors::CorsLayer;
use utoipa::openapi::OpenApi;

use crate::admin;
use crate::admin_routes;
use crate::auth;
use crate::openapi;
use crate::routes;

#[derive(Clone)]
pub struct AppState {
    pub storage: Storage,
    pub openapi: Arc<OpenApi>,
    pub admin_openapi: Arc<OpenApi>,
    pub session_lifetime: Duration,
}

/// The whole Catalogue API. `/v1` endpoints other than the document, its docs
/// page and Rendition bytes pass through the API key check; CORS wraps both, so
/// a preflight is answered before the check and never needs a key.
pub fn router(storage: Storage, openapi: OpenApi, cors: CorsLayer) -> Router {
    let state = AppState {
        storage,
        openapi: Arc::new(openapi),
        admin_openapi: Arc::new(Default::default()),
        session_lifetime: Duration::ZERO,
    };
    let protected = Router::new()
        .route("/v1/designers", get(routes::designers))
        .route("/v1/designers/{id}", get(routes::designer))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_api_key,
        ));
    let public = Router::new()
        .route("/v1/openapi.json", get(document))
        .route("/v1/docs", get(docs));
    protected.merge(public).layer(cors).with_state(state)
}

/// The Admin Console. Sign-in, its document and the vendored htmx are public;
/// every other request goes through the session and, when it changes state
/// with the cookie, the CSRF token.
pub fn admin_router(storage: Storage, openapi: OpenApi, session_lifetime: Duration) -> Router {
    let state = AppState {
        storage,
        openapi: Arc::new(Default::default()),
        admin_openapi: Arc::new(openapi),
        session_lifetime,
    };
    let protected = Router::new()
        .route("/", get(admin_routes::home))
        .route("/sign-out", post(admin_routes::sign_out))
        .route("/api/session", get(admin_routes::get_session))
        .route(
            "/api/sessions/current",
            delete(admin_routes::delete_session),
        )
        .route_layer(middleware::from_fn(admin::require_csrf))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            admin::require_session,
        ));
    let public = Router::new()
        .route(
            "/sign-in",
            get(admin_routes::sign_in_page).post(admin_routes::sign_in),
        )
        .route("/api/sessions", post(admin_routes::post_session))
        .route("/api/openapi.json", get(admin_document))
        .route("/static/htmx.min.js", get(admin_routes::htmx));
    protected.merge(public).with_state(state)
}

async fn document(State(state): State<AppState>) -> Json<OpenApi> {
    Json(state.openapi.as_ref().clone())
}

async fn admin_document(State(state): State<AppState>) -> Json<OpenApi> {
    Json(state.admin_openapi.as_ref().clone())
}

async fn docs() -> Html<&'static str> {
    Html(openapi::DOCS_HTML)
}

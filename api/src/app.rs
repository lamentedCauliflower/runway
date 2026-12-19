//! The HTTP side of `runway-api`: the public Catalogue API under `/v1` and the
//! Admin Console on its own port.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::StatusCode;
use axum::response::{Html, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router, middleware};
use runway_storage::Storage;
use tower_http::cors::CorsLayer;
use tower_http::timeout::TimeoutLayer;
use utoipa::openapi::OpenApi;

use crate::admin;
use crate::admin_catalogue;
use crate::admin_clients;
use crate::admin_routes;
use crate::auth;
use crate::failed_work;
use crate::openapi;
use crate::request::{self, RouterName};
use crate::routes;
use crate::workers;

/// The Catalogue API's state; nothing in it is for the Console.
#[derive(Clone)]
pub struct CatalogueState {
    pub storage: Storage,
    pub openapi: Arc<OpenApi>,
    /// `RUNWAY_API_PUBLIC_URL` and `/v1/renditions/`, the prefix of Rendition URLs.
    pub rendition_prefix: Arc<str>,
}

impl std::fmt::Debug for CatalogueState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CatalogueState")
            .field("storage", &"[storage]")
            .field("openapi", &"[OpenAPI document]")
            .field("rendition_prefix", &self.rendition_prefix)
            .finish()
    }
}

/// The Admin Console's state; nothing in it is for the Catalogue API.
#[derive(Clone)]
pub struct AdminState {
    pub storage: Storage,
    pub openapi: Arc<OpenApi>,
    pub session_lifetime: Duration,
    /// `RUNWAY_WORKER_DOWN_AFTER`, how old a Heartbeat may be before its Worker is down.
    pub worker_down_after: Duration,
}

impl std::fmt::Debug for AdminState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdminState")
            .field("storage", &"[storage]")
            .field("openapi", &"[OpenAPI document]")
            .field("session_lifetime", &self.session_lifetime)
            .field("worker_down_after", &self.worker_down_after)
            .finish()
    }
}

/// How long a request may take before it is answered with 408.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// The largest request body either router accepts. The Console's forms and
/// JSON requests are far smaller; the Catalogue API sends none.
const BODY_LIMIT: usize = 64 * 1024;

/// The shared layer settings for one router.
#[derive(Clone, Copy, Debug)]
struct HttpConfig {
    timeout: Duration,
    body_limit: usize,
    router: RouterName,
}

/// The layers every request passes through, in both routers. The measuring
/// layer is last, so it wraps CORS, the API key check, the timeout and the
/// handler.
fn http_layers(router: Router, config: HttpConfig) -> Router {
    let HttpConfig {
        timeout,
        body_limit,
        router: router_name,
    } = config;
    router
        .layer(DefaultBodyLimit::max(body_limit))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            timeout,
        ))
        .layer(middleware::from_fn_with_state(
            router_name,
            request::measure,
        ))
}

fn standard_layers(router: Router, router_name: RouterName) -> Router {
    http_layers(
        router,
        HttpConfig {
            timeout: REQUEST_TIMEOUT,
            body_limit: BODY_LIMIT,
            router: router_name,
        },
    )
}

/// The whole Catalogue API. `/v1` endpoints other than the document, its docs
/// page and Rendition bytes pass through the API key check; CORS wraps both, so
/// a preflight is answered before the check and never needs a key.
pub fn router(storage: Storage, openapi: OpenApi, cors: CorsLayer, public_url: String) -> Router {
    let state = CatalogueState {
        storage,
        openapi: Arc::new(openapi),
        rendition_prefix: format!("{}/v1/renditions/", public_url.trim_end_matches('/')).into(),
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
        .route("/v1/seasons", get(routes::seasons))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::require_api_key,
        ));
    let public = Router::new()
        .route("/v1/renditions/{sha256}", get(routes::rendition))
        .route("/v1/openapi.json", get(document))
        .route("/v1/docs", get(docs));
    standard_layers(
        protected.merge(public).layer(cors).with_state(state),
        RouterName("api"),
    )
    .layer(middleware::from_fn(reuse_connection))
}

/// Let the catalogue reads of one `/v1` request share one pooled connection.
async fn reuse_connection(request: Request, next: middleware::Next) -> Response {
    runway_storage::with_request_connection(next.run(request)).await
}

/// The Admin Console. Sign-in, its document and the vendored htmx are public;
/// every other request goes through the session and, when it changes state
/// with the cookie, the CSRF token.
pub fn admin_router(
    storage: Storage,
    openapi: OpenApi,
    session_lifetime: Duration,
    worker_down_after: Duration,
) -> Router {
    let state = AdminState {
        storage,
        openapi: Arc::new(openapi),
        session_lifetime,
        worker_down_after,
    };
    let protected = Router::new()
        .route("/", get(admin_routes::home))
        .route("/find", get(crate::find::find_page))
        .route(
            "/admins",
            get(admin_routes::admins_page).post(admin_routes::create_admin_form),
        )
        .route(
            "/admins/{id}/disable",
            post(admin_routes::disable_admin_form),
        )
        .route("/audit", get(admin_routes::audit_page))
        .route("/sources/{source}/failed/{queue}", get(failed_work::page))
        .route(
            "/sources/{source}/failed/{queue}/retry",
            post(failed_work::retry_all_form),
        )
        .route(
            "/sources/{source}/failed/{queue}/{id}/retry",
            post(failed_work::retry_one_form),
        )
        .route(
            "/api/sources/{source}/failed/{queue}",
            get(failed_work::list_json),
        )
        .route(
            "/api/sources/{source}/failed/{queue}/retry",
            post(failed_work::retry_all_json),
        )
        .route(
            "/api/sources/{source}/failed/{queue}/{id}/retry",
            post(failed_work::retry_one_json),
        )
        .route(
            "/clients",
            get(admin_clients::clients_page).post(admin_clients::register_client_form),
        )
        .route("/clients/{id}/keys", post(admin_clients::issue_key_form))
        .route("/keys/{id}/revoke", post(admin_clients::revoke_key_form))
        .route(
            "/api/clients",
            get(admin_clients::get_clients).post(admin_clients::post_client),
        )
        .route(
            "/api/clients/{id}/keys",
            post(admin_clients::post_client_key),
        )
        .route(
            "/api/keys/{id}/revoke",
            post(admin_clients::post_revoke_key),
        )
        .route(
            "/sources/{name}/pause",
            post(admin_routes::pause_source_form),
        )
        .route(
            "/sources/{name}/resume",
            post(admin_routes::resume_source_form),
        )
        .route("/storage-budget", post(admin_routes::set_budget_form))
        .route(
            "/storage-budget/clear",
            post(admin_routes::clear_budget_form),
        )
        .route(
            "/api/admins",
            get(admin_routes::get_admins).post(admin_routes::post_admin),
        )
        .route(
            "/api/admins/{id}/disable",
            post(admin_routes::post_disable_admin),
        )
        .route("/api/audit", get(admin_routes::get_audit))
        .route(
            "/api/sources/{name}/pause",
            post(admin_routes::post_pause_source),
        )
        .route(
            "/api/sources/{name}/resume",
            post(admin_routes::post_resume_source),
        )
        .route(
            "/api/storage-budget",
            axum::routing::put(admin_routes::put_storage_budget)
                .delete(admin_routes::delete_storage_budget),
        )
        .route("/designers", get(admin_catalogue::designers))
        .route("/collections", get(admin_catalogue::collections))
        .route("/merge-candidates", get(admin_catalogue::merge_candidates))
        .route(
            "/merge-candidates/approve",
            post(admin_catalogue::approve_merge_candidate_form),
        )
        .route(
            "/merge-candidates/reject",
            post(admin_catalogue::reject_merge_candidate_form),
        )
        .route("/designers/{id}", get(admin_catalogue::designer))
        .route(
            "/designers/{id}/merge",
            post(admin_catalogue::merge_designer_form),
        )
        .route(
            "/designers/{id}/hide",
            post(admin_catalogue::hide_designer_form),
        )
        .route(
            "/designers/{id}/unhide",
            post(admin_catalogue::unhide_designer_form),
        )
        .route("/collections/{id}", get(admin_catalogue::collection))
        .route(
            "/collections/{id}/merge",
            post(admin_catalogue::merge_collection_form),
        )
        .route(
            "/collections/{id}/hide",
            post(admin_catalogue::hide_collection_form),
        )
        .route(
            "/collections/{id}/unhide",
            post(admin_catalogue::unhide_collection_form),
        )
        .route(
            "/image-collections/{id}",
            get(admin_catalogue::image_collection),
        )
        .route(
            "/image-collections/{id}/hide",
            post(admin_catalogue::hide_image_collection_form),
        )
        .route(
            "/image-collections/{id}/unhide",
            post(admin_catalogue::unhide_image_collection_form),
        )
        .route("/images/{id}", get(admin_catalogue::image))
        .route("/images/{id}/hide", post(admin_catalogue::hide_image_form))
        .route(
            "/images/{id}/unhide",
            post(admin_catalogue::unhide_image_form),
        )
        .route("/renditions/{sha256}", get(admin_catalogue::rendition))
        .route("/api/designers", get(admin_catalogue::designers_json))
        .route(
            "/api/merge-candidates",
            get(admin_catalogue::merge_candidates_json),
        )
        .route(
            "/api/merge-candidates/approve",
            post(admin_catalogue::approve_merge_candidate_json),
        )
        .route(
            "/api/merge-candidates/reject",
            post(admin_catalogue::reject_merge_candidate_json),
        )
        .route("/api/designers/{id}", get(admin_catalogue::designer_json))
        .route(
            "/api/designers/merge",
            post(admin_catalogue::merge_designers_json),
        )
        .route(
            "/api/designers/{id}/hide",
            post(admin_catalogue::hide_designer_json),
        )
        .route(
            "/api/designers/{id}/unhide",
            post(admin_catalogue::unhide_designer_json),
        )
        .route("/api/collections", get(admin_catalogue::collections_json))
        .route(
            "/api/collections/{id}",
            get(admin_catalogue::collection_json),
        )
        .route(
            "/api/collections/merge",
            post(admin_catalogue::merge_collections_json),
        )
        .route(
            "/api/collections/{id}/hide",
            post(admin_catalogue::hide_collection_json),
        )
        .route(
            "/api/collections/{id}/unhide",
            post(admin_catalogue::unhide_collection_json),
        )
        .route(
            "/api/image-collections/{id}",
            get(admin_catalogue::image_collection_json),
        )
        .route(
            "/api/image-collections/{id}/hide",
            post(admin_catalogue::hide_image_collection_json),
        )
        .route(
            "/api/image-collections/{id}/unhide",
            post(admin_catalogue::unhide_image_collection_json),
        )
        .route("/api/images/{id}", get(admin_catalogue::image_json))
        .route(
            "/api/images/{id}/hide",
            post(admin_catalogue::hide_image_json),
        )
        .route(
            "/api/images/{id}/unhide",
            post(admin_catalogue::unhide_image_json),
        )
        .route("/workers", get(workers::partial))
        .route("/api/workers", get(workers::json))
        .route("/sign-out", post(admin_routes::sign_out))
        .route("/api/session", get(admin_routes::get_session))
        .route("/api/find", get(crate::find::find_json))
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
    standard_layers(
        protected.merge(public).with_state(state),
        RouterName("admin"),
    )
}

async fn document(State(state): State<CatalogueState>) -> Json<OpenApi> {
    Json(state.openapi.as_ref().clone())
}

async fn admin_document(State(state): State<AdminState>) -> Json<OpenApi> {
    Json(state.openapi.as_ref().clone())
}

async fn docs() -> Html<&'static str> {
    Html(openapi::DOCS_HTML)
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn echo(body: String) -> String {
        body
    }

    /// Serve `router` on a loopback port until the test ends.
    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a loopback port");
        let address = listener.local_addr().expect("the bound address");
        tokio::spawn(async move {
            axum::serve(listener, router)
                .await
                .expect("serve the test router");
        });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn a_request_past_the_timeout_answers_408() {
        let base = serve(http_layers(
            Router::new().route(
                "/slow",
                get(|| async {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }),
            ),
            HttpConfig {
                timeout: Duration::from_millis(50),
                body_limit: BODY_LIMIT,
                router: RouterName("api"),
            },
        ))
        .await;

        let response = reqwest::get(format!("{base}/slow"))
            .await
            .expect("GET /slow");
        assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
        assert!(
            response.headers().contains_key("server-timing"),
            "a timed-out request is measured too"
        );
    }

    #[tokio::test]
    async fn a_body_over_the_limit_answers_413() {
        let base = serve(http_layers(
            Router::new().route("/echo", post(echo)),
            HttpConfig {
                timeout: REQUEST_TIMEOUT,
                body_limit: 1024,
                router: RouterName("api"),
            },
        ))
        .await;

        let response = reqwest::Client::new()
            .post(format!("{base}/echo"))
            .body("x".repeat(1025))
            .send()
            .await
            .expect("POST /echo");
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }
}

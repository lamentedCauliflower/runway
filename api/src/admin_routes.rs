//! The Admin Console's HTTP endpoints: the HTML pages and the JSON admin API
//! on the Console's port.

use askama::Template;
use axum::Json;
use axum::extract::{Extension, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::app::AdminState;
use crate::error::{ApiError, ErrorBody};
use crate::templates::{HTMX, HomeTemplate, SignInTemplate};
use crate::workers;

/// The one message a wrong password, an unknown login and a disabled Admin
/// all answer, so sign-in says nothing about which.
const SIGN_IN_FAILED: &str = "The login or password is incorrect.";

/// A sign-in request, from the HTML form or the JSON API.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SignInRequest {
    pub login: String,
    pub password: String,
}

/// The token a JSON sign-in answers with.
#[derive(Debug, Serialize, ToSchema)]
pub struct SessionToken {
    pub token: String,
}

/// The Admin a request is signed in as.
#[derive(Debug, Serialize, ToSchema)]
pub struct SessionInfo {
    pub login: String,
}

pub(crate) fn render<T: Template>(template: &T, status: StatusCode) -> Response {
    match template.render() {
        Ok(html) => (status, Html(html)).into_response(),
        Err(err) => ApiError::internal(anyhow::Error::new(err)).into_response(),
    }
}

/// The sign-in page.
pub async fn sign_in_page() -> Response {
    render(&SignInTemplate { error: "" }, StatusCode::OK)
}

/// Sign in from the form: refuse a cross-site request, verify the password,
/// open a session and set the cookie.
pub async fn sign_in(
    State(state): State<AdminState>,
    headers: HeaderMap,
    axum::Form(request): axum::Form<SignInRequest>,
) -> Response {
    if admin::is_cross_site(&headers) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a cross-site sign-in is refused",
        )
        .into_response();
    }
    let signed_in =
        match admin::authenticate(&state.storage, &request.login, &request.password).await {
            Ok(signed_in) => signed_in,
            Err(err) => return ApiError::internal(err).into_response(),
        };
    let Some((admin_id, _)) = signed_in else {
        return render(
            &SignInTemplate {
                error: SIGN_IN_FAILED,
            },
            StatusCode::UNAUTHORIZED,
        );
    };
    let token = match admin::open_session(&state.storage, admin_id, state.session_lifetime).await {
        Ok(Some(token)) => token,
        Ok(None) => {
            return render(
                &SignInTemplate {
                    error: SIGN_IN_FAILED,
                },
                StatusCode::UNAUTHORIZED,
            );
        }
        Err(err) => return ApiError::internal(err).into_response(),
    };
    let cookie = admin::session_cookie(&token, state.session_lifetime, admin::is_secure(&headers));
    let mut response = (StatusCode::SEE_OTHER, [(header::LOCATION, "/")]).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
}

/// The home page: the dashboard, the signed-in Admin's login and a sign-out button.
pub async fn home(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    let dashboard = match workers::load(&state.storage, state.worker_down_after).await {
        Ok(dashboard) => dashboard,
        Err(err) => return ApiError::internal(err).into_response(),
    };
    let csrf = admin::csrf_token(&session.token);
    render(
        &HomeTemplate {
            login: &session.login,
            csrf_token: &csrf,
            dashboard: &dashboard,
        },
        StatusCode::OK,
    )
}

/// Sign out: end the session and clear the cookie.
pub async fn sign_out(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = state
        .storage
        .delete_admin_session(&admin::token_hash(&session.token))
        .await
    {
        return ApiError::internal(err).into_response();
    }
    let mut response = (StatusCode::SEE_OTHER, [(header::LOCATION, "/sign-in")]).into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        admin::clear_cookie(admin::is_secure(&headers)),
    );
    response
}

/// `POST /api/sessions`: the JSON sign-in, answering the session token.
#[utoipa::path(
    post,
    path = "/api/sessions",
    request_body = SignInRequest,
    responses(
        (status = 200, body = SessionToken),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_session(
    State(state): State<AdminState>,
    headers: HeaderMap,
    Json(request): Json<SignInRequest>,
) -> Response {
    if admin::is_cross_site(&headers) {
        return ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a cross-site sign-in is refused",
        )
        .into_response();
    }
    let signed_in =
        match admin::authenticate(&state.storage, &request.login, &request.password).await {
            Ok(signed_in) => signed_in,
            Err(err) => return ApiError::internal(err).into_response(),
        };
    let Some((admin_id, _)) = signed_in else {
        return ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            SIGN_IN_FAILED,
        )
        .into_response();
    };
    match admin::open_session(&state.storage, admin_id, state.session_lifetime).await {
        Ok(Some(token)) => Json(SessionToken { token }).into_response(),
        Ok(None) => ApiError::new(
            StatusCode::UNAUTHORIZED,
            "invalid_credentials",
            SIGN_IN_FAILED,
        )
        .into_response(),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

/// `GET /api/session`: the signed-in Admin's login.
#[utoipa::path(
    get,
    path = "/api/session",
    responses(
        (status = 200, body = SessionInfo),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn get_session(Extension(session): Extension<AdminSession>) -> Json<SessionInfo> {
    Json(SessionInfo {
        login: session.login,
    })
}

/// `DELETE /api/sessions/current`: end the current session.
#[utoipa::path(
    delete,
    path = "/api/sessions/current",
    responses(
        (status = 204, description = "the session ended"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn delete_session(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    headers: HeaderMap,
) -> Response {
    if let Err(err) = state
        .storage
        .delete_admin_session(&admin::token_hash(&session.token))
        .await
    {
        return ApiError::internal(err).into_response();
    }
    if session.via_bearer {
        return StatusCode::NO_CONTENT.into_response();
    }
    let mut response = StatusCode::NO_CONTENT.into_response();
    response.headers_mut().insert(
        header::SET_COOKIE,
        admin::clear_cookie(admin::is_secure(&headers)),
    );
    response
}

/// The vendored htmx, immutable because its URL names its version.
pub async fn htmx() -> Response {
    (
        StatusCode::OK,
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/javascript; charset=utf-8"),
            ),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=31536000, immutable"),
            ),
        ],
        HTMX,
    )
        .into_response()
}

//! API key authentication: every `/v1` endpoint except the OpenAPI document,
//! its docs page and Rendition bytes requires `Authorization: Bearer <key>`.
//!
//! Only the key's sha256 reaches the database, through `api_key_client()`
//! (0009), which ignores a revoked key. A missing, unknown or revoked key all
//! answer 401 with the same JSON error.

use axum::extract::{Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};

use crate::app::AppState;
use crate::error::ApiError;

/// The Client an authenticated request belongs to.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub struct ClientId(pub i64);

/// The middleware on `/v1`: check the bearer key, then continue.
pub async fn require_api_key(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(key) = bearer(request.headers()) else {
        return ApiError::unauthorized().into_response();
    };
    let hash = Sha256::digest(key.as_bytes());
    match state.storage.api_key_client(&hash).await {
        Ok(Some(client_id)) => {
            request.extensions_mut().insert(ClientId(client_id));
            next.run(request).await
        }
        Ok(None) => ApiError::unauthorized().into_response(),
        Err(err) => ApiError::internal(err).into_response(),
    }
}

fn bearer(headers: &axum::http::HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return None;
    }
    Some(token)
}

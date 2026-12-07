//! The Admin Console's sessions and CSRF, as ADR 0008 and the plan fix them.
//!
//! A session is an opaque random token in the `runway_admin` cookie, stored as
//! its sha256 in `admin_session`. Every request authenticates through
//! `admin_session_admin()` (0008). A cookie-authenticated state change also
//! needs the CSRF token `HMAC-SHA256(key = session token, "csrf")`, compared in
//! constant time. A request carrying `Authorization: Bearer <token>` needs no
//! CSRF token: no browser sends that header on its own.

use std::time::Duration;

use anyhow::{Context, Result};
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{self, HeaderValue};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
pub use runway_storage::admin::{hash_password, verify_password};
use runway_storage::{AdminId, Storage};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};

use crate::app::AdminState;
use crate::error::ApiError;

/// The session cookie's name.
pub const COOKIE: &str = "runway_admin";
/// htmx sends the CSRF token in this header, through `hx-headers`.
const CSRF_HEADER: &str = "x-csrf-token";
/// The form field the CSRF token may arrive in.
const CSRF_FIELD: &str = "csrf_token";
/// The largest form body the CSRF check reads.
const CSRF_BODY_LIMIT: usize = 64 * 1024;

/// The Admin behind a request, set by [`require_session`].
#[derive(Clone, Debug)]
pub struct AdminSession {
    pub id: AdminId,
    pub login: String,
    /// The raw session token, from the cookie or the bearer header.
    pub token: SecretString,
    pub via_bearer: bool,
}

/// The Admin a login and password name, when the password is right and the
/// Admin is enabled. A disabled Admin and a wrong password are one answer.
pub async fn authenticate(
    storage: &Storage,
    login: &str,
    password: &SecretString,
) -> Result<Option<(AdminId, String)>> {
    let credentials = storage.admin_credentials(login).await?;
    let hash = credentials
        .as_ref()
        .map(|admin| admin.password_hash.clone());
    let password = password.clone();
    let verified = tokio::task::spawn_blocking(move || {
        verify_password(hash.as_deref(), password.expose_secret())
    })
    .await
    .context("verifying a password")?;
    let Some(credentials) = credentials else {
        return Ok(None);
    };
    if !verified || !credentials.enabled {
        return Ok(None);
    }
    Ok(Some((credentials.id, credentials.login)))
}

/// A fresh opaque session token and the sha256 to store for it.
pub fn new_session_token() -> Result<(SecretString, Vec<u8>)> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| anyhow::anyhow!("reading random bytes for a session: {error}"))?;
    let token = SecretString::from(URL_SAFE_NO_PAD.encode(bytes));
    let hash = token_hash(&token);
    Ok((token, hash))
}

pub fn token_hash(token: &SecretString) -> Vec<u8> {
    Sha256::digest(token.expose_secret().as_bytes()).to_vec()
}

/// Open a session for an Admin and answer its token, or `None` when the Admin
/// was disabled meanwhile.
pub async fn open_session(
    storage: &Storage,
    admin_id: AdminId,
    lifetime: Duration,
) -> Result<Option<SecretString>> {
    let (token, hash) = new_session_token()?;
    let expires_at = Utc::now() + chrono::Duration::from_std(lifetime)?;
    if storage
        .create_admin_session(admin_id, &hash, expires_at)
        .await?
    {
        Ok(Some(token))
    } else {
        Ok(None)
    }
}

/// The CSRF token of a session, as hex.
pub fn csrf_token(session_token: &SecretString) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(session_token.expose_secret().as_bytes())
        .expect("HMAC accepts a key of any length");
    mac.update(b"csrf");
    hex(&mac.finalize().into_bytes())
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in left.iter().zip(right) {
        difference |= left ^ right;
    }
    difference == 0
}

/// The request came over TLS at the reverse proxy, so the cookie is `Secure`.
pub fn is_secure(headers: &HeaderMap) -> bool {
    headers
        .get("x-forwarded-proto")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("https"))
}

/// The `Set-Cookie` for a new session: HttpOnly, SameSite=Strict, and Secure
/// when the request came over HTTPS.
pub fn session_cookie(token: &str, lifetime: Duration, secure: bool) -> HeaderValue {
    let mut cookie = format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}",
        lifetime.as_secs()
    );
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a session token is a valid cookie value")
}

/// The `Set-Cookie` that clears the session cookie.
pub fn clear_cookie(secure: bool) -> HeaderValue {
    let mut cookie = format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0");
    if secure {
        cookie.push_str("; Secure");
    }
    HeaderValue::from_str(&cookie).expect("a static cookie")
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("bearer") || token.is_empty() {
        return None;
    }
    Some(token)
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split(';')
        .filter_map(|pair| pair.trim().split_once('='))
        .find_map(|(name, value)| (name == COOKIE).then_some(value))
}

fn redirect(to: &'static str) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response()
}

fn unauthenticated(request: &Request) -> Response {
    if request.uri().path().starts_with("/api/") {
        ApiError::unauthorized().into_response()
    } else {
        redirect("/sign-in")
    }
}

/// The middleware over everything but sign-in: a cookie or bearer session, or
/// a redirect to sign-in for a page and 401 for the JSON API.
pub async fn require_session(
    State(state): State<AdminState>,
    mut request: Request,
    next: Next,
) -> Response {
    let (token, via_bearer) = match bearer_or_cookie(request.headers()) {
        Some((token, via_bearer)) => (SecretString::from(token), via_bearer),
        None => return unauthenticated(&request),
    };
    let admin_id = match state.storage.admin_session_admin(&token_hash(&token)).await {
        Ok(Some(admin_id)) => admin_id,
        Ok(None) => return unauthenticated(&request),
        Err(err) => return ApiError::internal(err.into()).into_response(),
    };
    let login = match state.storage.admin_login(admin_id).await {
        Ok(Some(login)) => login,
        Ok(None) => return unauthenticated(&request),
        Err(err) => return ApiError::internal(err.into()).into_response(),
    };
    request.extensions_mut().insert(AdminSession {
        id: admin_id,
        login,
        token,
        via_bearer,
    });
    next.run(request).await
}

fn bearer_or_cookie(headers: &HeaderMap) -> Option<(&str, bool)> {
    if let Some(token) = bearer(headers) {
        return Some((token, true));
    }
    cookie(headers).map(|token| (token, false))
}

fn is_safe(method: &Method) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS)
}

/// The middleware after [`require_session`]: a cookie-authenticated state
/// change needs the session's CSRF token, as a form field or in
/// `X-CSRF-Token`. The body is read and put back for the handler.
pub async fn require_csrf(request: Request, next: Next) -> Response {
    let Some(session) = request.extensions().get::<AdminSession>().cloned() else {
        return ApiError::unauthorized().into_response();
    };
    if is_safe(request.method()) || session.via_bearer {
        return next.run(request).await;
    }

    let (parts, body) = request.into_parts();
    let bytes = match axum::body::to_bytes(body, CSRF_BODY_LIMIT).await {
        Ok(bytes) => bytes,
        Err(_) => return forbidden(),
    };
    let header = parts
        .headers
        .get(CSRF_HEADER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let field = serde_urlencoded::from_bytes::<Vec<(String, String)>>(&bytes)
        .ok()
        .and_then(|fields| {
            fields
                .into_iter()
                .find_map(|(name, value)| (name == CSRF_FIELD).then_some(value))
        });
    let expected = csrf_token(&session.token);
    let presented = header.or(field).unwrap_or_default();
    if !constant_time_eq(presented.as_bytes(), expected.as_bytes()) {
        return forbidden();
    }
    next.run(Request::from_parts(parts, Body::from(bytes)))
        .await
}

fn forbidden() -> Response {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        "a valid CSRF token is required",
    )
    .into_response()
}

/// Sign-in is refused when the browser says the request is cross-site.
pub fn is_cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("cross-site"))
}

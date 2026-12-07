//! The Admin Console's Clients page and the JSON admin API it shares its code
//! with: registering Clients, issuing API keys and revoking them.

use axum::Json;
use axum::extract::{Extension, Path, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderValue};
use axum::response::{IntoResponse, Response};
use runway_storage::clients::{
    ApiKey, Client, IssueApiKeyError, RegisterClientError, RevokeApiKeyError,
};
use runway_storage::{ApiKeyId, ClientId};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::app::AdminState;
use crate::error::{ApiError, ErrorBody};
use crate::templates::ClientsTemplate;

/// A Client name, from the HTML form or the JSON API.
#[derive(Debug, Deserialize, ToSchema)]
pub struct RegisterClientRequest {
    pub name: String,
}

/// One API key as the Console and the JSON API list it: its prefix, never its
/// secret.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ApiKeyItem {
    #[schema(value_type = i64)]
    pub id: ApiKeyId,
    pub prefix: String,
    pub created_at: String,
    /// Whether the key is revoked; a revoked key stops working at once.
    pub revoked: bool,
    pub revoked_at: Option<String>,
    /// Whether the configuration declares the key; a Declared key is revoked
    /// only by leaving the configuration.
    pub declared: bool,
}

/// One Client and its keys.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ClientItem {
    #[schema(value_type = i64)]
    pub id: ClientId,
    pub name: String,
    pub created_at: String,
    /// Whether the configuration declares the Client; new keys are issued only
    /// from the configuration.
    pub declared: bool,
    pub keys: Vec<ApiKeyItem>,
}

/// Every Client and its keys.
#[derive(Debug, Serialize, ToSchema)]
pub struct ClientList {
    pub items: Vec<ClientItem>,
}

/// A newly issued key. `key` is the full key, shown only in this response.
#[derive(Serialize, ToSchema)]
pub struct IssuedKeyItem {
    #[schema(value_type = i64)]
    pub id: ApiKeyId,
    #[schema(value_type = i64)]
    pub client_id: ClientId,
    pub prefix: String,
    pub created_at: String,
    /// The full key. It is not stored and can never be shown again.
    pub key: String,
}

impl std::fmt::Debug for IssuedKeyItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedKeyItem")
            .field("id", &self.id)
            .field("client_id", &self.client_id)
            .field("prefix", &self.prefix)
            .field("created_at", &self.created_at)
            .field("key", &"[REDACTED]")
            .finish()
    }
}

fn time_text(time: chrono::DateTime<chrono::Utc>) -> String {
    time.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

fn key_item(key: ApiKey) -> ApiKeyItem {
    let revoked = key.is_revoked();
    ApiKeyItem {
        id: key.id,
        prefix: key.prefix,
        created_at: time_text(key.created_at),
        revoked,
        revoked_at: key.revoked_at.map(time_text),
        declared: key.declared,
    }
}

fn client_item(client: Client) -> ClientItem {
    ClientItem {
        id: client.id,
        name: client.name,
        created_at: time_text(client.created_at),
        declared: client.declared,
        keys: client.keys.into_iter().map(key_item).collect(),
    }
}

fn parse_id<T: std::str::FromStr>(id: &str) -> Result<T, ApiError> {
    id.parse().map_err(|_| ApiError::not_found())
}

fn register_client_error(error: RegisterClientError) -> ApiError {
    match error {
        RegisterClientError::InvalidName(_) => {
            ApiError::bad_request("invalid_client_name", error.to_string())
        }
        RegisterClientError::TakenName(_) => {
            ApiError::bad_request("taken_client_name", error.to_string())
        }
        RegisterClientError::Database(error) => ApiError::internal(error.into()),
    }
}

fn issue_key_error(error: IssueApiKeyError) -> ApiError {
    match error {
        IssueApiKeyError::NotFound => ApiError::not_found(),
        IssueApiKeyError::Declared => {
            ApiError::new(StatusCode::CONFLICT, "declared", error.to_string())
        }
        IssueApiKeyError::Database(error) => ApiError::internal(error.into()),
        IssueApiKeyError::Random(error) => ApiError::internal(error.into()),
    }
}

fn revoke_key_error(error: RevokeApiKeyError) -> ApiError {
    match error {
        RevokeApiKeyError::NotFound => ApiError::not_found(),
        RevokeApiKeyError::AlreadyRevoked => {
            ApiError::new(StatusCode::CONFLICT, "already_revoked", error.to_string())
        }
        RevokeApiKeyError::Declared => {
            ApiError::new(StatusCode::CONFLICT, "declared", error.to_string())
        }
        RevokeApiKeyError::Database(error) => ApiError::internal(error.into()),
    }
}

async fn load_clients(state: &AdminState) -> Result<Vec<ClientItem>, ApiError> {
    state
        .storage
        .clients()
        .await
        .map(|clients| clients.into_iter().map(client_item).collect())
        .map_err(|error| ApiError::internal(error.into()))
}

async fn render_clients(
    state: &AdminState,
    session: &AdminSession,
    error: &str,
    status: StatusCode,
    new_key: Option<&IssuedKeyItem>,
) -> Response {
    let clients = match load_clients(state).await {
        Ok(clients) => clients,
        Err(err) => return err.into_response(),
    };
    let csrf = admin::csrf_token(&session.token);
    let response = crate::admin_routes::render(
        &ClientsTemplate {
            csrf_token: &csrf,
            clients: &clients,
            error,
            new_key,
        },
        status,
    );
    if new_key.is_some() {
        let mut response = response;
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    } else {
        response
    }
}

/// The Clients page: every Client, its keys, and the forms that change them.
pub async fn clients_page(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    render_clients(&state, &session, "", StatusCode::OK, None).await
}

/// Register a Client from the HTML form, with its `client_registered` entry.
pub async fn register_client_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    axum::Form(request): axum::Form<RegisterClientRequest>,
) -> Response {
    match state
        .storage
        .register_client(session.id, &request.name)
        .await
    {
        Ok(_) => (StatusCode::SEE_OTHER, [(header::LOCATION, "/clients")]).into_response(),
        Err(error) => {
            let status = match &error {
                RegisterClientError::InvalidName(_) | RegisterClientError::TakenName(_) => {
                    StatusCode::BAD_REQUEST
                }
                RegisterClientError::Database(source) => {
                    tracing::error!(error = %source, "registering a Client failed");
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            };
            render_clients(&state, &session, &error.to_string(), status, None).await
        }
    }
}

/// Issue a Client an API key from the HTML form, showing the full key once.
pub async fn issue_key_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let id = match parse_id(&id) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };
    match state.storage.issue_api_key(session.id, id).await {
        Ok(issued) => {
            let item = IssuedKeyItem {
                id: issued.key.id,
                client_id: issued.key.client_id,
                prefix: issued.key.prefix,
                created_at: time_text(issued.key.created_at),
                key: issued.secret.expose_secret().to_string(),
            };
            render_clients(&state, &session, "", StatusCode::OK, Some(&item)).await
        }
        Err(error) => {
            let status = match &error {
                IssueApiKeyError::NotFound => StatusCode::NOT_FOUND,
                IssueApiKeyError::Declared => StatusCode::CONFLICT,
                IssueApiKeyError::Database(source) => {
                    tracing::error!(error = %source, "issuing an API key failed");
                    StatusCode::INTERNAL_SERVER_ERROR
                }
                IssueApiKeyError::Random(source) => {
                    tracing::error!(error = %source, "issuing an API key failed");
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            };
            render_clients(&state, &session, &error.to_string(), status, None).await
        }
    }
}

/// Revoke an API key from the HTML form, with its `api_key_revoked` entry.
pub async fn revoke_key_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let id = match parse_id(&id) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };
    match state.storage.revoke_api_key(session.id, id).await {
        Ok(()) => (StatusCode::SEE_OTHER, [(header::LOCATION, "/clients")]).into_response(),
        Err(error) => {
            let status = match &error {
                RevokeApiKeyError::NotFound => StatusCode::NOT_FOUND,
                RevokeApiKeyError::AlreadyRevoked | RevokeApiKeyError::Declared => {
                    StatusCode::CONFLICT
                }
                RevokeApiKeyError::Database(source) => {
                    tracing::error!(error = %source, "revoking an API key failed");
                    StatusCode::INTERNAL_SERVER_ERROR
                }
            };
            render_clients(&state, &session, &error.to_string(), status, None).await
        }
    }
}

/// `GET /api/clients`: every Client and its keys, by prefix only.
#[utoipa::path(
    get,
    path = "/api/clients",
    responses(
        (status = 200, body = ClientList),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn get_clients(State(state): State<AdminState>) -> Result<Json<ClientList>, ApiError> {
    Ok(Json(ClientList {
        items: load_clients(&state).await?,
    }))
}

/// `POST /api/clients`: register a Client, with its `client_registered` entry.
#[utoipa::path(
    post,
    path = "/api/clients",
    request_body = RegisterClientRequest,
    responses(
        (status = 201, body = ClientItem),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_client(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<RegisterClientRequest>,
) -> Response {
    match state
        .storage
        .register_client(session.id, &request.name)
        .await
    {
        Ok(client) => (StatusCode::CREATED, Json(client_item(client))).into_response(),
        Err(error) => register_client_error(error).into_response(),
    }
}

/// `POST /api/clients/{id}/keys`: issue a Client an API key, with its
/// `api_key_issued` entry. The response carries the full key once.
#[utoipa::path(
    post,
    path = "/api/clients/{id}/keys",
    params(("id" = i64, Path, description = "The Client's id.")),
    responses(
        (status = 201, body = IssuedKeyItem),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_client_key(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let id = match parse_id(&id) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };
    match state.storage.issue_api_key(session.id, id).await {
        Ok(issued) => {
            let item = IssuedKeyItem {
                id: issued.key.id,
                client_id: issued.key.client_id,
                prefix: issued.key.prefix,
                created_at: time_text(issued.key.created_at),
                key: issued.secret.expose_secret().to_string(),
            };
            let mut response = (StatusCode::CREATED, Json(item)).into_response();
            response
                .headers_mut()
                .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            response
        }
        Err(error) => issue_key_error(error).into_response(),
    }
}

/// `POST /api/keys/{id}/revoke`: revoke an API key, with its
/// `api_key_revoked` entry. A revocation is final.
#[utoipa::path(
    post,
    path = "/api/keys/{id}/revoke",
    params(("id" = i64, Path, description = "The API key's id.")),
    responses(
        (status = 204, description = "the key is revoked"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_revoke_key(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<String>,
) -> Response {
    let id = match parse_id(&id) {
        Ok(id) => id,
        Err(err) => return err.into_response(),
    };
    match state.storage.revoke_api_key(session.id, id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => revoke_key_error(error).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issued_key_debug_does_not_print_the_key() {
        let item = IssuedKeyItem {
            id: ApiKeyId::new(1),
            client_id: ClientId::new(2),
            prefix: "prefix00".to_string(),
            created_at: "2026-01-01 00:00:00 UTC".to_string(),
            key: "the-issued-api-key".to_string(),
        };
        let debug = format!("{item:?}");
        assert!(!debug.contains("the-issued-api-key"), "{debug}");
        assert!(debug.contains("REDACTED"), "{debug}");
    }
}

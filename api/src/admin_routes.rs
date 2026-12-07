//! The Admin Console's HTTP endpoints: the HTML pages and the JSON admin API
//! on the Console's port.

use askama::Template;
use axum::Json;
use axum::extract::{Extension, Path, Query, State};
use axum::http::StatusCode;
use axum::http::header::{self, HeaderMap, HeaderValue};
use axum::response::{Html, IntoResponse, Response};
use secrecy::{ExposeSecret, SecretString};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::admin::{self, AdminSession};
use crate::app::AdminState;
use crate::cursor;
use crate::error::{ApiError, ErrorBody};
use crate::templates::{
    AdminRowView, AdminsTemplate, AuditEntryView, AuditTemplate, HTMX, HomeTemplate, SignInTemplate,
};
use crate::workers;
use runway_storage::admin::{
    AdminAction, AdminRow, CreateAdminError, DisableAdminError, SourceControlError,
};
use runway_storage::budget;
use runway_storage::{AdminActionId, AdminId};

/// The one message a wrong password, an unknown login and a disabled Admin
/// all answer, so sign-in says nothing about which.
const SIGN_IN_FAILED: &str = "The login or password is incorrect.";

/// A sign-in request, from the HTML form or the JSON API.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SignInRequest {
    pub login: String,
    #[schema(value_type = String)]
    pub password: SecretString,
}

/// The token a JSON sign-in answers with.
#[derive(Serialize, ToSchema)]
pub struct SessionToken {
    pub token: String,
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionToken")
            .field("token", &"[REDACTED]")
            .finish()
    }
}

/// The Admin a request is signed in as.
#[derive(Debug, Serialize, ToSchema)]
pub struct SignedInAdmin {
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
    let cookie = admin::session_cookie(
        token.expose_secret(),
        state.session_lifetime,
        admin::is_secure(&headers),
    );
    let mut response = (StatusCode::SEE_OTHER, [(header::LOCATION, "/")]).into_response();
    response.headers_mut().insert(header::SET_COOKIE, cookie);
    response
}

/// The home page: the dashboard, the signed-in Admin's login and a sign-out button.
pub async fn home(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    render_home(&state, &session, "", StatusCode::OK).await
}

/// The dashboard, with a message when the last action failed.
async fn render_home(
    state: &AdminState,
    session: &AdminSession,
    error: &str,
    status: StatusCode,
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
            error,
        },
        status,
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
        return ApiError::internal(err.into()).into_response();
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
        Ok(Some(token)) => Json(SessionToken {
            token: token.expose_secret().to_string(),
        })
        .into_response(),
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
        (status = 200, body = SignedInAdmin),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn get_session(Extension(session): Extension<AdminSession>) -> Json<SignedInAdmin> {
    Json(SignedInAdmin {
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
        return ApiError::internal(err.into()).into_response();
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

/// Where an HTML action sends the browser after it succeeds.
fn see_other(to: &'static str) -> Response {
    (StatusCode::SEE_OTHER, [(header::LOCATION, to)]).into_response()
}

fn time_text(acted_at: chrono::DateTime<chrono::Utc>) -> String {
    acted_at.format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

/// A new Admin's login and initial password, from the HTML form or the JSON
/// API.
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateAdminRequest {
    pub login: String,
    #[schema(value_type = String)]
    pub password: SecretString,
}

/// One Admin in the JSON API's list.
#[derive(Debug, Serialize, ToSchema)]
pub struct AdminSummary {
    #[schema(value_type = i64)]
    pub id: AdminId,
    pub login: String,
    pub created_at: String,
    pub disabled: bool,
    /// Whether the host's configuration declares the Admin, which makes them
    /// read-only in the Console (ADR 0013).
    pub declared: bool,
}

/// The Admins the JSON API lists, enabled and disabled.
#[derive(Debug, Serialize, ToSchema)]
pub struct AdminList {
    pub items: Vec<AdminSummary>,
}

/// One record an audit entry names.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditTarget {
    /// The kind of record, such as `admin` or `designer`.
    pub kind: String,
    /// The record's id.
    pub id: i64,
    /// What a reader knows the record by, when it has a name.
    pub label: Option<String>,
}

/// One entry of the audit log.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditEntry {
    #[schema(value_type = i64)]
    pub id: AdminActionId,
    /// The login of the Admin who acted.
    pub admin: String,
    /// When the action was recorded, in RFC 3339.
    pub acted_at: String,
    /// The action's kind, such as `admin_created`.
    pub kind: String,
    /// The records the action named.
    pub targets: Vec<AuditTarget>,
    /// The action's parameters, when its kind records any.
    pub parameters: Vec<String>,
}

/// A page of the audit log, newest first.
#[derive(Debug, Serialize, ToSchema)]
pub struct AuditPage {
    pub items: Vec<AuditEntry>,
    /// The opaque cursor of the next page, or `null` on the last page.
    pub next_cursor: Option<String>,
}

fn summary(admin: AdminRow) -> AdminSummary {
    AdminSummary {
        id: admin.id,
        login: admin.login,
        created_at: time_text(admin.created_at),
        disabled: admin.disabled,
        declared: admin.declared,
    }
}

fn admin_views(admins: Vec<AdminRow>, session: &AdminSession) -> Vec<AdminRowView> {
    admins
        .into_iter()
        .map(|admin| AdminRowView {
            id: admin.id,
            login: admin.login,
            created_at: time_text(admin.created_at),
            disabled: admin.disabled,
            declared: admin.declared,
            is_self: admin.id == session.id,
        })
        .collect()
}

fn audit_views(actions: Vec<AdminAction>) -> Vec<AuditEntryView> {
    actions
        .into_iter()
        .map(|action| AuditEntryView {
            acted_at: time_text(action.acted_at),
            admin: action.admin_login,
            kind: action.kind,
            targets: action
                .targets
                .iter()
                .map(|target| match &target.label {
                    Some(label) => format!("{} {} ({})", target.kind, target.id, label),
                    None => format!("{} {}", target.kind, target.id),
                })
                .collect::<Vec<_>>()
                .join(", "),
            parameters: action.parameters.join(", "),
        })
        .collect()
}

async fn render_admins(
    state: &AdminState,
    session: &AdminSession,
    error: &str,
    status: StatusCode,
) -> Response {
    let admins = match state.storage.admins().await {
        Ok(admins) => admins,
        Err(err) => return ApiError::internal(err.into()).into_response(),
    };
    let views = admin_views(admins, session);
    let csrf = admin::csrf_token(&session.token);
    render(
        &AdminsTemplate {
            csrf_token: &csrf,
            admins: &views,
            error,
        },
        status,
    )
}

/// The Admins page: every Admin and the form that creates one.
pub async fn admins_page(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    render_admins(&state, &session, "", StatusCode::OK).await
}

/// Create an Admin from the HTML form, with its `admin_created` audit entry.
pub async fn create_admin_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    axum::Form(request): axum::Form<CreateAdminRequest>,
) -> Response {
    if request.password.expose_secret().is_empty() {
        return render_admins(
            &state,
            &session,
            "The initial password cannot be empty.",
            StatusCode::BAD_REQUEST,
        )
        .await;
    }
    let hash = match admin::hash_password(request.password.expose_secret()) {
        Ok(hash) => hash,
        Err(err) => return ApiError::internal(err.into()).into_response(),
    };
    match state
        .storage
        .create_admin_by(session.id, &request.login, &hash)
        .await
    {
        Ok(_) => see_other("/admins"),
        Err(error) => {
            if let CreateAdminError::Database(ref err) = error {
                tracing::error!(error = format!("{err:#}"), "creating an Admin failed");
            }
            render_admins(
                &state,
                &session,
                &error.to_string(),
                StatusCode::BAD_REQUEST,
            )
            .await
        }
    }
}

/// Disable an Admin from the HTML form, with its `admin_disabled` audit entry.
pub async fn disable_admin_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<i64>,
) -> Response {
    match state
        .storage
        .disable_admin(session.id, AdminId::new(id))
        .await
    {
        Ok(()) => see_other("/admins"),
        Err(error) => {
            if let DisableAdminError::Database(ref err) = error {
                tracing::error!(error = format!("{err:#}"), "disabling an Admin failed");
            }
            let status = match error {
                DisableAdminError::NotFound => StatusCode::NOT_FOUND,
                _ => StatusCode::CONFLICT,
            };
            render_admins(&state, &session, &error.to_string(), status).await
        }
    }
}

/// Pause or resume one Source through the storage method both the dashboard
/// and the JSON API call.
async fn set_source_pause(
    state: &AdminState,
    session: &AdminSession,
    name: &str,
    pause: bool,
) -> Result<(), SourceControlError> {
    if pause {
        state.storage.pause_source(session.id, name).await
    } else {
        state.storage.resume_source(session.id, name).await
    }
}

/// The dashboard's pause or resume of one Source.
async fn source_control_form(
    state: &AdminState,
    session: &AdminSession,
    name: &str,
    pause: bool,
) -> Response {
    let result = set_source_pause(state, session, name, pause).await;
    match result {
        Ok(()) => see_other("/"),
        Err(SourceControlError::NotFound(name)) => {
            render_home(
                state,
                session,
                &format!("There is no Source named {name:?}."),
                StatusCode::NOT_FOUND,
            )
            .await
        }
        Err(err @ SourceControlError::Database { .. }) => {
            ApiError::internal(err.into()).into_response()
        }
    }
}

/// `POST /sources/{name}/pause`: pause a Source's crawl from the dashboard.
pub async fn pause_source_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(name): Path<String>,
) -> Response {
    source_control_form(&state, &session, &name, true).await
}

/// `POST /sources/{name}/resume`: resume a Source's crawl from the dashboard.
pub async fn resume_source_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(name): Path<String>,
) -> Response {
    source_control_form(&state, &session, &name, false).await
}

/// The dashboard's Storage Budget form.
#[derive(Debug, Deserialize)]
pub struct SetBudgetForm {
    pub budget: String,
}

/// `POST /storage-budget`: set the Storage Budget from the dashboard, in bytes
/// or with a unit such as `500GiB`.
pub async fn set_budget_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    axum::Form(request): axum::Form<SetBudgetForm>,
) -> Response {
    let budget = match budget::parse(request.budget.trim()) {
        Ok(budget) => budget,
        Err(err) => {
            let message = format!("The Storage Budget was not set: {err}.");
            return render_home(&state, &session, &message, StatusCode::BAD_REQUEST).await;
        }
    };
    match state.storage.set_storage_budget(session.id, budget).await {
        Ok(()) => see_other("/"),
        Err(err) => ApiError::internal(err.into()).into_response(),
    }
}

/// `POST /storage-budget/clear`: clear the Storage Budget from the dashboard.
pub async fn clear_budget_form(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    match state.storage.clear_storage_budget(session.id).await {
        Ok(()) => see_other("/"),
        Err(err) => ApiError::internal(err.into()).into_response(),
    }
}

/// A Storage Budget from the JSON API: bytes as a number, or the syntax of
/// `RUNWAY_STORAGE_BUDGET` as a string.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(untagged)]
pub enum BudgetValue {
    Bytes(i64),
    Size(String),
}

impl BudgetValue {
    fn bytes(self) -> anyhow::Result<budget::Bytes> {
        match self {
            Self::Bytes(bytes) => budget::Bytes::new(bytes).map_err(|_| {
                anyhow::anyhow!("{bytes:?} is not a byte size: a Storage Budget is at least zero")
            }),
            Self::Size(size) => budget::parse(&size).map_err(anyhow::Error::from),
        }
    }
}

/// The Storage Budget to set, in bytes or with a unit such as `500GiB`.
#[derive(Debug, Deserialize, ToSchema)]
pub struct SetStorageBudgetRequest {
    pub budget: BudgetValue,
}

/// `POST /api/sources/{name}/pause`: pause a Source's crawl.
#[utoipa::path(
    post,
    path = "/api/sources/{name}/pause",
    params(("name" = String, Path, description = "The Source's name.")),
    responses(
        (status = 204, description = "the Source is paused"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_pause_source(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(name): Path<String>,
) -> Response {
    source_control_json(&state, &session, &name, true).await
}

/// `POST /api/sources/{name}/resume`: resume a Source's crawl.
#[utoipa::path(
    post,
    path = "/api/sources/{name}/resume",
    params(("name" = String, Path, description = "The Source's name.")),
    responses(
        (status = 204, description = "the Source is resumed"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_resume_source(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(name): Path<String>,
) -> Response {
    source_control_json(&state, &session, &name, false).await
}

/// The JSON API's pause or resume, which answers with a status instead of a
/// page.
async fn source_control_json(
    state: &AdminState,
    session: &AdminSession,
    name: &str,
    pause: bool,
) -> Response {
    let result = set_source_pause(state, session, name, pause).await;
    match result {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(SourceControlError::NotFound(_)) => ApiError::not_found().into_response(),
        Err(err @ SourceControlError::Database { .. }) => {
            ApiError::internal(err.into()).into_response()
        }
    }
}

/// `PUT /api/storage-budget`: set the Storage Budget, in bytes or with a unit
/// such as `500GiB`.
#[utoipa::path(
    put,
    path = "/api/storage-budget",
    request_body = SetStorageBudgetRequest,
    responses(
        (status = 204, description = "the Storage Budget is set"),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn put_storage_budget(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<SetStorageBudgetRequest>,
) -> Response {
    let budget = match request.budget.bytes() {
        Ok(budget) => budget,
        Err(err) => {
            return ApiError::bad_request("invalid_budget", err.to_string()).into_response();
        }
    };
    match state.storage.set_storage_budget(session.id, budget).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => ApiError::internal(err.into()).into_response(),
    }
}

/// `DELETE /api/storage-budget`: clear the Storage Budget, so
/// `RUNWAY_STORAGE_BUDGET` applies again.
#[utoipa::path(
    delete,
    path = "/api/storage-budget",
    responses(
        (status = 204, description = "the Storage Budget is cleared"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn delete_storage_budget(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
) -> Response {
    match state.storage.clear_storage_budget(session.id).await {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => ApiError::internal(err.into()).into_response(),
    }
}

/// The audit log page, newest first, paged by an opaque cursor.
pub async fn audit_page(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Query(query): Query<AuditQuery>,
) -> Response {
    let (actions, next_cursor) = match read_audit(&state, &query).await {
        Ok(page) => page,
        Err(err) => return err.into_response(),
    };
    let entries = audit_views(actions);
    let csrf = admin::csrf_token(&session.token);
    render(
        &AuditTemplate {
            csrf_token: &csrf,
            entries: &entries,
            next_cursor: next_cursor.as_deref().unwrap_or(""),
        },
        StatusCode::OK,
    )
}

#[derive(Debug, Deserialize)]
pub struct AuditQuery {
    pub page_size: Option<String>,
    pub cursor: Option<String>,
}

/// Read one page of the audit log for either the HTML page or the JSON API.
async fn read_audit(
    state: &AdminState,
    query: &AuditQuery,
) -> Result<(Vec<AdminAction>, Option<String>), ApiError> {
    let page_size = crate::routes::page_size(query.page_size.as_deref())?;
    let before = query
        .cursor
        .as_deref()
        .map(cursor::decode_audit)
        .transpose()?;
    let page = state
        .storage
        .admin_actions(before, page_size)
        .await
        .map_err(|err| ApiError::internal(err.into()))?;
    let next_cursor = page.next.map(cursor::encode_audit);
    Ok((page.actions, next_cursor))
}

fn create_admin_error(error: CreateAdminError) -> ApiError {
    match error {
        CreateAdminError::InvalidLogin(_) | CreateAdminError::TakenLogin(_) => {
            ApiError::bad_request("invalid_login", error.to_string())
        }
        CreateAdminError::Database(err) => ApiError::internal(err.into()),
    }
}

fn disable_admin_error(error: DisableAdminError) -> ApiError {
    match error {
        DisableAdminError::SelfDisable => ApiError::new(
            StatusCode::CONFLICT,
            "cannot_disable_self",
            error.to_string(),
        ),
        DisableAdminError::NotFound => ApiError::not_found(),
        DisableAdminError::AlreadyDisabled => {
            ApiError::new(StatusCode::CONFLICT, "already_disabled", error.to_string())
        }
        DisableAdminError::Declared => {
            ApiError::new(StatusCode::CONFLICT, "declared", error.to_string())
        }
        DisableAdminError::Database(err) => ApiError::internal(err.into()),
    }
}

/// `GET /api/admins`: every Admin, enabled and disabled.
#[utoipa::path(
    get,
    path = "/api/admins",
    responses(
        (status = 200, body = AdminList),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn get_admins(State(state): State<AdminState>) -> Result<Json<AdminList>, ApiError> {
    let admins = state
        .storage
        .admins()
        .await
        .map_err(|err| ApiError::internal(err.into()))?;
    Ok(Json(AdminList {
        items: admins.into_iter().map(summary).collect(),
    }))
}

/// `POST /api/admins`: create an Admin, with its `admin_created` audit entry.
#[utoipa::path(
    post,
    path = "/api/admins",
    request_body = CreateAdminRequest,
    responses(
        (status = 201, body = AdminSummary),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_admin(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Json(request): Json<CreateAdminRequest>,
) -> Response {
    if request.password.expose_secret().is_empty() {
        return ApiError::bad_request("invalid_password", "the initial password cannot be empty")
            .into_response();
    }
    let hash = match admin::hash_password(request.password.expose_secret()) {
        Ok(hash) => hash,
        Err(err) => return ApiError::internal(err.into()).into_response(),
    };
    match state
        .storage
        .create_admin_by(session.id, &request.login, &hash)
        .await
    {
        Ok(admin) => (StatusCode::CREATED, Json(summary(admin))).into_response(),
        Err(error) => create_admin_error(error).into_response(),
    }
}

/// `POST /api/admins/{id}/disable`: disable an Admin, with its
/// `admin_disabled` audit entry. Disabling is final, and a Declared Admin is
/// refused with 409 `declared`.
#[utoipa::path(
    post,
    path = "/api/admins/{id}/disable",
    params(("id" = i64, Path, description = "The Admin's id.")),
    responses(
        (status = 204, description = "the Admin is disabled"),
        (status = 401, body = ErrorBody),
        (status = 403, body = ErrorBody),
        (status = 404, body = ErrorBody),
        (status = 409, description = "the Admin is Declared and read-only (`declared`), already disabled (`already_disabled`), or the actor is the Admin (`cannot_disable_self`)", body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn post_disable_admin(
    State(state): State<AdminState>,
    Extension(session): Extension<AdminSession>,
    Path(id): Path<i64>,
) -> Response {
    match state
        .storage
        .disable_admin(session.id, AdminId::new(id))
        .await
    {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(error) => disable_admin_error(error).into_response(),
    }
}

/// `GET /api/audit`: the audit log, newest first, paged by cursor.
#[utoipa::path(
    get,
    path = "/api/audit",
    params(
        ("page_size" = Option<i64>, Query, description = "The most entries to return, 1 to 100; 25 when absent."),
        ("cursor" = Option<String>, Query, description = "The opaque cursor of the previous page's next_cursor; absent for the first page."),
    ),
    responses(
        (status = 200, body = AuditPage),
        (status = 400, body = ErrorBody),
        (status = 401, body = ErrorBody),
        (status = 500, body = ErrorBody),
    )
)]
pub async fn get_audit(
    State(state): State<AdminState>,
    Query(query): Query<AuditQuery>,
) -> Result<Json<AuditPage>, ApiError> {
    let (actions, next_cursor) = read_audit(&state, &query).await?;
    Ok(Json(AuditPage {
        items: actions
            .into_iter()
            .map(|action| AuditEntry {
                id: action.id,
                admin: action.admin_login,
                acted_at: action.acted_at.to_rfc3339(),
                kind: action.kind,
                targets: action
                    .targets
                    .into_iter()
                    .map(|target| AuditTarget {
                        kind: target.kind,
                        id: target.id,
                        label: target.label,
                    })
                    .collect(),
                parameters: action.parameters,
            })
            .collect(),
        next_cursor,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_token_debug_does_not_print_the_token() {
        let token = SessionToken {
            token: "the-session-token".to_string(),
        };
        let debug = format!("{token:?}");
        assert!(!debug.contains("the-session-token"), "{debug}");
        assert!(debug.contains("REDACTED"), "{debug}");
    }
}

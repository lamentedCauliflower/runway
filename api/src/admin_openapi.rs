//! The JSON admin API's OpenAPI 3.1 document, on the Console's port only.

use utoipa::OpenApi;
use utoipa::openapi::OpenApi as Document;

use crate::admin_routes::{
    AdminList, AdminSummary, AuditEntry, AuditPage, AuditTarget, CreateAdminRequest, SessionInfo,
    SessionToken, SignInRequest,
};
use crate::error::{ErrorBody, ErrorDetail};
use crate::workers::{
    Dashboard, HeartbeatQueue, HeartbeatQueues, SourceQueues, SourceView, WorkQueue, WorkerView,
};

#[derive(OpenApi)]
#[openapi(
    info(
        title = "runway Admin API",
        version = "0.1.0",
        description = "The Admin Console's actions as JSON, for scripts. Sign in with POST /api/sessions and send its token as a bearer."
    ),
    paths(
        crate::admin_routes::post_session,
        crate::admin_routes::get_session,
        crate::admin_routes::delete_session,
        crate::admin_routes::get_admins,
        crate::admin_routes::post_admin,
        crate::admin_routes::post_disable_admin,
        crate::admin_routes::get_audit,
        crate::workers::json,
    ),
    components(schemas(
        SignInRequest,
        SessionToken,
        SessionInfo,
        CreateAdminRequest,
        AdminSummary,
        AdminList,
        AuditEntry,
        AuditTarget,
        AuditPage,
        ErrorBody,
        ErrorDetail,
        Dashboard,
        WorkerView,
        HeartbeatQueues,
        HeartbeatQueue,
        SourceView,
        SourceQueues,
        WorkQueue,
    ))
)]
struct AdminDoc;

pub fn document() -> Document {
    AdminDoc::openapi()
}

//! The JSON admin API's OpenAPI 3.1 document, on the Console's port only.

use utoipa::OpenApi;
use utoipa::openapi::OpenApi as Document;

use crate::admin_catalogue::{
    ApproveMergeCandidateRequest, CandidateSideItem, CityItem, CollectionDetail, CollectionItem,
    CollectionList, CollectionMergeRequest, DesignerDetail, DesignerItem, DesignerList,
    DesignerMergeRequest, HideRequest, HideState, ImageCollectionDetail, ImageCollectionItem,
    ImageDetail, ImageItem, MergeCandidateItem, MergeCandidateList, RejectMergeCandidateRequest,
    RenditionItem, SourceLinkItem,
};
use crate::admin_clients::{
    ApiKeyItem, ClientItem, ClientList, IssuedKeyItem, RegisterClientRequest,
};
use crate::admin_routes::{
    AdminList, AdminSummary, AuditEntry, AuditPage, AuditTarget, BudgetValue, CreateAdminRequest,
    SessionToken, SetStorageBudgetRequest, SignInRequest, SignedInAdmin,
};
use crate::error::{ErrorBody, ErrorDetail};
use crate::failed_work::{FailedWorkItem, FailedWorkList, RetryResult};
use crate::find::{FindRecord, FindResult};
use crate::workers::{
    Dashboard, HeartbeatQueue, HeartbeatQueues, SourceQueues, SourceView, WorkQueue, WorkerView,
};

#[derive(OpenApi, Debug)]
#[openapi(
    info(
        title = "runway Admin API",
        version = "0.1.0",
        description = "The Admin Console's actions and catalogue reads as JSON, for scripts. Sign in with POST /api/sessions and send its token as a bearer."
    ),
    paths(
        crate::admin_routes::post_session,
        crate::admin_routes::get_session,
        crate::admin_routes::delete_session,
        crate::admin_routes::get_admins,
        crate::admin_routes::post_admin,
        crate::admin_routes::post_disable_admin,
        crate::admin_routes::get_audit,
        crate::failed_work::list_json,
        crate::failed_work::retry_all_json,
        crate::failed_work::retry_one_json,
        crate::admin_clients::get_clients,
        crate::admin_clients::post_client,
        crate::admin_clients::post_client_key,
        crate::admin_clients::post_revoke_key,
        crate::admin_routes::post_pause_source,
        crate::admin_routes::post_resume_source,
        crate::admin_routes::put_storage_budget,
        crate::admin_routes::delete_storage_budget,
        crate::admin_catalogue::designers_json,
        crate::admin_catalogue::collections_json,
        crate::admin_catalogue::designer_json,
        crate::admin_catalogue::merge_designers_json,
        crate::admin_catalogue::merge_candidates_json,
        crate::admin_catalogue::approve_merge_candidate_json,
        crate::admin_catalogue::reject_merge_candidate_json,
        crate::admin_catalogue::collection_json,
        crate::admin_catalogue::merge_collections_json,
        crate::admin_catalogue::image_collection_json,
        crate::admin_catalogue::image_json,
        crate::admin_catalogue::hide_designer_json,
        crate::admin_catalogue::unhide_designer_json,
        crate::admin_catalogue::hide_collection_json,
        crate::admin_catalogue::unhide_collection_json,
        crate::admin_catalogue::hide_image_collection_json,
        crate::admin_catalogue::unhide_image_collection_json,
        crate::admin_catalogue::hide_image_json,
        crate::admin_catalogue::unhide_image_json,
        crate::find::find_json,
        crate::workers::json,
    ),
    components(schemas(
        SignInRequest,
        SessionToken,
        SignedInAdmin,
        CreateAdminRequest,
        SetStorageBudgetRequest,
        BudgetValue,
        AdminSummary,
        AdminList,
        AuditEntry,
        AuditTarget,
        AuditPage,
        FailedWorkItem,
        FailedWorkList,
        RetryResult,
        RegisterClientRequest,
        IssuedKeyItem,
        ApiKeyItem,
        ClientItem,
        ClientList,
        ErrorBody,
        ErrorDetail,
        HideState,
        HideRequest,
        DesignerItem,
        DesignerList,
        CollectionList,
        SourceLinkItem,
        CityItem,
        CollectionItem,
        DesignerDetail,
        DesignerMergeRequest,
        MergeCandidateItem,
        CandidateSideItem,
        MergeCandidateList,
        ApproveMergeCandidateRequest,
        RejectMergeCandidateRequest,
        CollectionMergeRequest,
        ImageCollectionItem,
        CollectionDetail,
        RenditionItem,
        ImageItem,
        ImageCollectionDetail,
        ImageDetail,
        FindRecord,
        FindResult,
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

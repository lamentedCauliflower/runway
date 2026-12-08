//! The Console's templates, compiled in with askama, and the vendored htmx.

use askama::Template;

use crate::workers::Dashboard;
use runway_storage::{AdminId, CityId, WorkUnitId};

/// The signed-in home page.
#[derive(Template, Debug)]
#[template(path = "home.html")]
pub struct HomeTemplate<'a> {
    pub login: &'a str,
    pub csrf_token: &'a str,
    pub dashboard: &'a Dashboard,
    /// A message about the last action, empty when it succeeded.
    pub error: &'a str,
}

/// The refreshing Workers table, rendered alone for htmx.
#[derive(Template, Debug)]
#[template(path = "workers.html")]
pub struct WorkersTemplate<'a> {
    pub csrf_token: &'a str,
    pub dashboard: &'a Dashboard,
    /// A message about the last action, empty when it succeeded.
    pub error: &'a str,
}

/// One row of the Admins page.
#[derive(Debug)]
pub struct AdminRowView {
    pub id: AdminId,
    pub login: String,
    pub created_at: String,
    pub disabled: bool,
    pub declared: bool,
    pub is_self: bool,
}

/// The Admins page: every Admin and the form that creates one.
#[derive(Template, Debug)]
#[template(path = "admins.html")]
pub struct AdminsTemplate<'a> {
    pub csrf_token: &'a str,
    pub admins: &'a [AdminRowView],
    pub error: &'a str,
}

/// One row of the audit log.
#[derive(Debug)]
pub struct AuditEntryView {
    pub acted_at: String,
    pub admin: String,
    pub kind: String,
    pub targets: String,
    pub parameters: String,
}

/// The audit log page, newest first. An empty cursor is the last page.
#[derive(Template, Debug)]
#[template(path = "audit.html")]
pub struct AuditTemplate<'a> {
    pub csrf_token: &'a str,
    pub entries: &'a [AuditEntryView],
    pub next_cursor: &'a str,
}

/// Sign-in, with a message when the previous attempt failed.
#[derive(Template, Debug)]
#[template(path = "sign_in.html")]
pub struct SignInTemplate<'a> {
    pub error: &'a str,
}

/// One failed unit of a work queue.
#[derive(Debug)]
pub struct FailedWorkView {
    pub id: WorkUnitId,
    pub reference: String,
    pub attempts: i32,
    pub last_error: String,
}

/// One queue's failed units for a Source, newest first.
#[derive(Template, Debug)]
#[template(path = "failed_work.html")]
pub struct FailedWorkTemplate<'a> {
    pub source: &'a str,
    pub queue: &'a str,
    pub queue_label: &'a str,
    pub csrf_token: &'a str,
    pub units: &'a [FailedWorkView],
    pub next_url: &'a str,
}

/// htmx 2.0.11, vendored so the Console needs no CDN and no Node build.
pub const HTMX: &str = include_str!("../static/htmx.min.js");

use crate::admin_catalogue::{
    CollectionItem, DesignerItem, ImageCollectionItem, ImageItem, MergeCandidateItem,
    SourceLinkItem,
};

/// The Merge Candidates page: the threshold form and each pair's actions.
#[derive(Template, Debug)]
#[template(path = "merge_candidates.html")]
pub struct MergeCandidatesTemplate<'a> {
    pub csrf_token: &'a str,
    pub threshold: f32,
    pub candidates: &'a [MergeCandidateItem],
    pub next_url: &'a str,
    pub error: &'a str,
}

/// The Designers list, with its search box.
#[derive(Template, Debug)]
#[template(path = "designers.html")]
pub struct DesignersTemplate<'a> {
    pub csrf_token: &'a str,
    pub query: &'a str,
    pub designers: &'a [DesignerItem],
    pub next_url: &'a str,
}

/// The Collections page's filter form, as the page echoes it back.
#[derive(Debug)]
pub struct CollectionFilterView {
    pub designer: String,
    pub season_year: String,
    pub season_term: String,
    pub category: String,
    pub gender: String,
}

/// One City in the Collections page's City picker.
#[derive(Debug)]
pub struct CityOption {
    pub id: CityId,
    pub label: String,
    pub selected: bool,
}

/// The Collections list, newest Season first, with its filters.
#[derive(Template, Debug)]
#[template(path = "collections.html")]
pub struct CollectionsTemplate<'a> {
    pub csrf_token: &'a str,
    pub filter: &'a CollectionFilterView,
    pub cities: &'a [CityOption],
    pub collections: &'a [CollectionItem],
    pub next_url: &'a str,
}

/// One Designer's page.
#[derive(Template, Debug)]
#[template(path = "designer.html")]
pub struct DesignerTemplate<'a> {
    pub csrf_token: &'a str,
    pub designer: &'a DesignerItem,
    pub source_links: &'a [SourceLinkItem],
    pub collections: &'a [CollectionItem],
    pub designers: &'a [runway_storage::Designer],
    pub error: &'a str,
    pub next_url: &'a str,
}

/// One Collection's page.
#[derive(Template, Debug)]
#[template(path = "collection.html")]
pub struct CollectionTemplate<'a> {
    pub csrf_token: &'a str,
    pub collection: &'a CollectionItem,
    pub image_collections: &'a [ImageCollectionItem],
    pub next_url: &'a str,
    pub error: &'a str,
}

/// One Image Collection's page.
#[derive(Template, Debug)]
#[template(path = "image_collection.html")]
pub struct ImageCollectionTemplate<'a> {
    pub csrf_token: &'a str,
    pub image_collection: &'a ImageCollectionItem,
    pub collection: &'a CollectionItem,
    pub images: &'a [ImageItem],
    pub next_url: &'a str,
    pub error: &'a str,
}

/// One Image's page.
#[derive(Template, Debug)]
#[template(path = "image.html")]
pub struct ImageTemplate<'a> {
    pub csrf_token: &'a str,
    pub detail: &'a crate::admin_catalogue::ImageDetail,
    pub error: &'a str,
}

/// The Find page: a Rendition's Images, or why the lookup found nothing.
#[derive(Template, Debug)]
#[template(path = "find.html")]
pub struct FindTemplate<'a> {
    pub csrf_token: &'a str,
    pub message: &'a str,
    pub sha256: &'a str,
    pub images: &'a [ImageItem],
}

use crate::admin_clients::{ClientItem, IssuedKeyItem};

/// The Clients page: every Client, its keys, and the forms that change them.
#[derive(Template, Debug)]
#[template(path = "clients.html")]
pub struct ClientsTemplate<'a> {
    pub csrf_token: &'a str,
    pub clients: &'a [ClientItem],
    pub error: &'a str,
    /// The one response that may show a full key, and never again.
    pub new_key: Option<&'a IssuedKeyItem>,
}

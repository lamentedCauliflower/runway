//! The Console's templates, compiled in with askama, and the vendored htmx.

use askama::Template;

use crate::workers::Dashboard;

/// The signed-in home page.
#[derive(Template)]
#[template(path = "home.html")]
pub struct HomeTemplate<'a> {
    pub login: &'a str,
    pub csrf_token: &'a str,
    pub dashboard: &'a Dashboard,
}

/// The refreshing Workers table, rendered alone for htmx.
#[derive(Template)]
#[template(path = "workers.html")]
pub struct WorkersTemplate<'a> {
    pub dashboard: &'a Dashboard,
}

/// One row of the Admins page.
pub struct AdminRowView {
    pub id: i64,
    pub login: String,
    pub created_at: String,
    pub disabled: bool,
    pub is_self: bool,
}

/// The Admins page: every Admin and the form that creates one.
#[derive(Template)]
#[template(path = "admins.html")]
pub struct AdminsTemplate<'a> {
    pub csrf_token: &'a str,
    pub admins: &'a [AdminRowView],
    pub error: &'a str,
}

/// One row of the audit log.
pub struct AuditEntryView {
    pub acted_at: String,
    pub admin: String,
    pub kind: String,
    pub targets: String,
    pub parameters: String,
}

/// The audit log page, newest first. An empty cursor is the last page.
#[derive(Template)]
#[template(path = "audit.html")]
pub struct AuditTemplate<'a> {
    pub csrf_token: &'a str,
    pub entries: &'a [AuditEntryView],
    pub next_cursor: &'a str,
}

/// Sign-in, with a message when the previous attempt failed.
#[derive(Template)]
#[template(path = "sign_in.html")]
pub struct SignInTemplate<'a> {
    pub error: &'a str,
}

/// htmx 2.0.11, vendored so the Console needs no CDN and no Node build.
pub const HTMX: &str = include_str!("../static/htmx.min.js");

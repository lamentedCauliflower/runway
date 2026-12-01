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

/// Sign-in, with a message when the previous attempt failed.
#[derive(Template)]
#[template(path = "sign_in.html")]
pub struct SignInTemplate<'a> {
    pub error: &'a str,
}

/// htmx 2.0.11, vendored so the Console needs no CDN and no Node build.
pub const HTMX: &str = include_str!("../static/htmx.min.js");

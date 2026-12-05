//! Declared Admins: `runway-api` reconciles the Admins in
//! `RUNWAY_API_DECLARED_FILE` at every start. The tests start the real binary
//! with a declaration file and a credentials directory, and assert over HTTP on
//! the two ports.

mod harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use harness::{Api, TestEnv, create_admin, error_code, fresh_env, start_output};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::{Value, json};

const SETTING: &str = "RUNWAY_API_DECLARED_FILE";

/// A declaration file and the credentials directory it names, in a fresh
/// directory of their own.
struct Declaration {
    dir: PathBuf,
    file: PathBuf,
    credentials: PathBuf,
}

impl Declaration {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock reads past the Unix epoch")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "runway-declared-{}-{nanos}-{id}",
            std::process::id()
        ));
        let credentials = dir.join("credentials");
        std::fs::create_dir_all(&credentials).expect("create the credentials directory");
        let declaration = Self {
            file: dir.join("declared.json"),
            dir,
            credentials,
        };
        declaration.write(&declaration_of(json!({}), json!({})));
        declaration
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.file, text).expect("write the declaration file");
    }

    fn credential(&self, id: &str, value: &str) {
        std::fs::write(self.credentials.join(id), value).expect("write a credential");
    }

    fn envs(&self) -> [(&'static str, &str); 2] {
        [
            (
                SETTING,
                self.file.to_str().expect("a UTF-8 declaration path"),
            ),
            (
                "CREDENTIALS_DIRECTORY",
                self.credentials.to_str().expect("a UTF-8 credentials path"),
            ),
        ]
    }
}

impl Drop for Declaration {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn declaration_of(admins: Value, clients: Value) -> String {
    json!({ "admins": admins, "clients": clients }).to_string()
}

fn admin(credential: &str) -> Value {
    json!({ "passwordCredential": credential })
}

fn client_declaration(keys: &[&str]) -> Value {
    json!({ "keyCredentials": keys })
}

/// A client that does not follow redirects, so a sign-in's 303 is visible.
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

async fn sign_in(api: &Api, login: &str, password: &str) -> reqwest::Response {
    let body = serde_urlencoded::to_string([("login", login), ("password", password)])
        .expect("a URL-encoded sign-in form");
    client()
        .post(api.admin_url("/sign-in"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /sign-in")
}

async fn sign_in_ok(api: &Api, login: &str, password: &str) -> String {
    let response = sign_in(api, login, password).await;
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "{login} signs in with the declared password"
    );
    response
        .headers()
        .get(SET_COOKIE)
        .expect("a sign-in sets the session cookie")
        .to_str()
        .expect("a cookie header")
        .split(';')
        .next()
        .expect("the cookie pair")
        .to_string()
}

/// Whether the session cookie still opens the Console.
async fn session_works(api: &Api, cookie: &str) -> bool {
    let response = client()
        .get(api.admin_url("/"))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET / with the session cookie");
    if response.status() == StatusCode::OK {
        return true;
    }
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "an ended session redirects to sign-in"
    );
    assert_eq!(
        response
            .headers()
            .get(LOCATION)
            .and_then(|l| l.to_str().ok()),
        Some("/sign-in")
    );
    false
}

async fn assert_sign_in_fails(api: &Api, login: &str, password: &str) {
    let response = sign_in(api, login, password).await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "{login} cannot sign in with {password:?}"
    );
}

fn output(output: &std::process::Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A declared Admin and their session cookie, from a start that reconciles
/// the declaration.
async fn declared_alan(env: &TestEnv, declaration: &Declaration) -> (Api, String) {
    declaration.write(&declaration_of(
        json!({ "alan": admin("admin-password.alan") }),
        json!({}),
    ));
    declaration.credential("admin-password.alan", "alan password");
    let api = Api::start(env, &declaration.envs()).await;
    let cookie = sign_in_ok(&api, "alan", "alan password").await;
    (api, cookie)
}

/// The CSRF token an Admins page puts in its forms.
fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

async fn admins_page(api: &Api, cookie: &str) -> (StatusCode, String) {
    let response = client()
        .get(api.admin_url("/admins"))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET /admins");
    let status = response.status();
    (status, response.text().await.expect("the Admins page"))
}

/// Create an Admin through the HTML form, as the signed-in Admin.
async fn create_console_admin(api: &Api, cookie: &str, login: &str) {
    let (_, page) = admins_page(api, cookie).await;
    let csrf = csrf_token(&page);
    let body = serde_urlencoded::to_string([
        ("login", login),
        ("password", "console password"),
        ("csrf_token", csrf.as_str()),
    ])
    .expect("a URL-encoded create form");
    let response = client()
        .post(api.admin_url("/admins"))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /admins");
    assert_eq!(response.status(), StatusCode::SEE_OTHER, "creating {login}");
}

async fn json_token(api: &Api, login: &str, password: &str) -> String {
    let response = client()
        .post(api.admin_url("/api/sessions"))
        .json(&json!({ "login": login, "password": password }))
        .send()
        .await
        .expect("POST /api/sessions");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON session token");
    body["token"].as_str().expect("a token").to_string()
}

async fn admins_json(api: &Api, token: &str) -> Value {
    let response = client()
        .get(api.admin_url("/api/admins"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/admins");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON Admin list")
}

fn admin_item(admins: &Value, login: &str) -> Value {
    admins["items"]
        .as_array()
        .expect("the Admin list's items")
        .iter()
        .find(|item| item["login"] == login)
        .unwrap_or_else(|| panic!("the Admin list names {login}: {admins}"))
        .clone()
}

fn admin_id(admins: &Value, login: &str) -> i64 {
    admin_item(admins, login)["id"]
        .as_i64()
        .expect("the Admin's id")
}

async fn disable_json(api: &Api, token: &str, id: i64) -> reqwest::Response {
    client()
        .post(api.admin_url(&format!("/api/admins/{id}/disable")))
        .bearer_auth(token)
        .send()
        .await
        .expect("POST /api/admins/{id}/disable")
}

async fn disable_form(api: &Api, cookie: &str, id: i64, csrf: &str) -> reqwest::Response {
    let body = serde_urlencoded::to_string([("csrf_token", csrf)]).expect("a URL-encoded form");
    client()
        .post(api.admin_url(&format!("/admins/{id}/disable")))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /admins/{id}/disable")
}

async fn audit(api: &Api, token: &str) -> Value {
    let response = client()
        .get(api.admin_url("/api/audit?page_size=100"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON audit page")
}

#[tokio::test]
async fn a_declared_admin_is_marked_declared_in_the_json_list_and_on_the_admins_page() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let (api, alan_cookie) = declared_alan(&env, &declaration).await;
    create_console_admin(&api, &alan_cookie, "bea").await;
    create_console_admin(&api, &alan_cookie, "carol").await;

    let token = json_token(&api, "bea", "console password").await;
    let admins = admins_json(&api, &token).await;
    assert_eq!(admin_item(&admins, "alan")["declared"], json!(true));
    assert_eq!(admin_item(&admins, "bea")["declared"], json!(false));
    assert_eq!(admin_item(&admins, "carol")["declared"], json!(false));

    let alan = admin_id(&admins, "alan");
    let carol = admin_id(&admins, "carol");
    let bea_cookie = sign_in_ok(&api, "bea", "console password").await;
    let (status, page) = admins_page(&api, &bea_cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("<td>declared</td>"),
        "the page marks alan declared: {page}"
    );
    assert!(
        !page.contains(&format!("action=\"/admins/{alan}/disable\"")),
        "the page offers no disable form for the Declared Admin: {page}"
    );
    assert!(
        page.contains(&format!("action=\"/admins/{carol}/disable\"")),
        "the page still offers a disable form for a Console Admin: {page}"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn the_json_api_refuses_to_disable_a_declared_admin_with_409_declared() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let (api, alan_cookie) = declared_alan(&env, &declaration).await;
    create_console_admin(&api, &alan_cookie, "bea").await;

    let token = json_token(&api, "bea", "console password").await;
    let alan = admin_id(&admins_json(&api, &token).await, "alan");
    let response = disable_json(&api, &token, alan).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(response).await, "declared");

    sign_in_ok(&api, "alan", "alan password").await;
    let entries = audit(&api, &token).await;
    assert!(
        !entries["items"]
            .as_array()
            .expect("audit entries")
            .iter()
            .any(|entry| entry["kind"] == "admin_disabled"),
        "a refused disable writes no audit entry: {entries}"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn the_html_form_refuses_to_disable_a_declared_admin_with_a_message() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let (api, alan_cookie) = declared_alan(&env, &declaration).await;
    create_console_admin(&api, &alan_cookie, "bea").await;

    let bea_cookie = sign_in_ok(&api, "bea", "console password").await;
    let token = json_token(&api, "bea", "console password").await;
    let alan = admin_id(&admins_json(&api, &token).await, "alan");
    let (_, page) = admins_page(&api, &bea_cookie).await;
    let response = disable_form(&api, &bea_cookie, alan, &csrf_token(&page)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let page = response.text().await.expect("the refusal page");
    assert!(
        page.contains("Declared") && page.contains("cannot be disabled"),
        "the form shows the refusal: {page}"
    );

    sign_in_ok(&api, "alan", "alan password").await;
    let entries = audit(&api, &token).await;
    assert!(
        !entries["items"]
            .as_array()
            .expect("audit entries")
            .iter()
            .any(|entry| entry["kind"] == "admin_disabled"),
        "a refused disable writes no audit entry: {entries}"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn a_console_admin_is_still_disabled_through_the_json_api_and_the_html_form() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let (api, alan_cookie) = declared_alan(&env, &declaration).await;
    create_console_admin(&api, &alan_cookie, "bea").await;
    create_console_admin(&api, &alan_cookie, "carol").await;
    create_console_admin(&api, &alan_cookie, "dave").await;

    let token = json_token(&api, "bea", "console password").await;
    let admins = admins_json(&api, &token).await;
    let carol = admin_id(&admins, "carol");
    let dave = admin_id(&admins, "dave");

    let response = disable_json(&api, &token, carol).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_sign_in_fails(&api, "carol", "console password").await;

    let bea_cookie = sign_in_ok(&api, "bea", "console password").await;
    let (_, page) = admins_page(&api, &bea_cookie).await;
    let response = disable_form(&api, &bea_cookie, dave, &csrf_token(&page)).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_sign_in_fails(&api, "dave", "console password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn the_admin_openapi_document_names_the_declared_field_and_the_409_response() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json");
    assert_eq!(response.status(), StatusCode::OK);
    let document: Value = response.json().await.expect("the OpenAPI document");
    assert!(
        document["components"]["schemas"]["AdminSummary"]["properties"]["declared"].is_object(),
        "AdminSummary documents declared: {document}"
    );
    assert!(
        document["paths"]["/api/admins/{id}/disable"]["post"]["responses"]["409"].is_object(),
        "the disable action documents its 409: {document}"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn a_declared_admin_signs_in_with_the_password_in_their_credential() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        json!({}),
    ));
    // systemd hands the credential file over as it is; a trailing newline is
    // not part of the password.
    declaration.credential("admin-password.alice", "first password\n");

    let api = Api::start(&env, &declaration.envs()).await;
    let cookie = sign_in_ok(&api, "alice", "first password").await;
    assert!(session_works(&api, &cookie).await);
    api.sigterm().await;
}

#[tokio::test]
async fn a_restart_with_a_changed_password_ends_the_old_password_and_session() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "bob": admin("admin-password.bob") }),
        json!({}),
    ));
    declaration.credential("admin-password.bob", "old password\r\n");

    let api = Api::start(&env, &declaration.envs()).await;
    let cookie = sign_in_ok(&api, "bob", "old password").await;
    api.sigterm().await;

    declaration.credential("admin-password.bob", "new password");
    let api = Api::start(&env, &declaration.envs()).await;
    assert_sign_in_fails(&api, "bob", "old password").await;
    assert!(
        !session_works(&api, &cookie).await,
        "the session from the old password has ended"
    );
    sign_in_ok(&api, "bob", "new password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn a_restart_with_the_same_password_keeps_the_session() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "carol": admin("admin-password.carol") }),
        json!({}),
    ));
    declaration.credential("admin-password.carol", "the password");

    let api = Api::start(&env, &declaration.envs()).await;
    let cookie = sign_in_ok(&api, "carol", "the password").await;
    api.sigterm().await;

    let api = Api::start(&env, &declaration.envs()).await;
    assert!(
        session_works(&api, &cookie).await,
        "the session survives a restart that changes nothing"
    );
    sign_in_ok(&api, "carol", "the password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn removing_a_declared_admin_disables_them_and_declaring_them_again_restores_them() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "dave": admin("admin-password.dave") }),
        json!({}),
    ));
    declaration.credential("admin-password.dave", "the password");

    let api = Api::start(&env, &declaration.envs()).await;
    let cookie = sign_in_ok(&api, "dave", "the password").await;
    api.sigterm().await;

    declaration.write(&declaration_of(json!({}), json!({})));
    let api = Api::start(&env, &declaration.envs()).await;
    assert_sign_in_fails(&api, "dave", "the password").await;
    assert!(
        !session_works(&api, &cookie).await,
        "the removed Admin's session has ended"
    );
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "dave": admin("admin-password.dave") }),
        json!({}),
    ));
    let api = Api::start(&env, &declaration.envs()).await;
    sign_in_ok(&api, "dave", "the password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn an_admin_from_create_admin_becomes_declared_and_signs_in_with_the_declared_password() {
    let env = fresh_env().await;
    let created = create_admin(&env, "erin", "console password").await;
    assert!(
        created.status.success(),
        "create-admin exits 0: {} {}",
        created.stdout,
        created.stderr
    );

    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "erin": admin("admin-password.erin") }),
        json!({}),
    ));
    declaration.credential("admin-password.erin", "declared password");

    let api = Api::start(&env, &declaration.envs()).await;
    sign_in_ok(&api, "erin", "declared password").await;
    assert_sign_in_fails(&api, "erin", "console password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn a_bad_declaration_refuses_the_start_and_leaves_the_database_unchanged() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let good = declaration_of(
        json!({ "frank": admin("admin-password.frank") }),
        json!({ "frontend": client_declaration(&["client-key.frontend.0"]) }),
    );
    declaration.write(&good);
    declaration.credential("admin-password.frank", "the password");

    let api = Api::start(&env, &declaration.envs()).await;
    sign_in_ok(&api, "frank", "the password").await;
    api.sigterm().await;

    // A malformed file.
    declaration.write("{\"admins\":");
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(!failed.status.success(), "a malformed file exits non-zero");
    assert!(
        output(&failed).contains(SETTING),
        "the message names {SETTING}: {}",
        output(&failed)
    );

    // An unknown member.
    declaration.write(&json!({ "admins": {}, "clients": {}, "extra": {} }).to_string());
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(!failed.status.success(), "an unknown member exits non-zero");
    assert!(
        output(&failed).contains(SETTING),
        "the message names {SETTING}: {}",
        output(&failed)
    );

    // A missing credential, named with its Admin and credential ID.
    declaration.write(&declaration_of(
        json!({ "frank": admin("admin-password.missing") }),
        json!({}),
    ));
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(
        !failed.status.success(),
        "a missing credential exits non-zero"
    );
    let message = output(&failed);
    assert!(message.contains(SETTING), "the message names {SETTING}");
    assert!(message.contains("frank"), "the message names the Admin");
    assert!(
        message.contains("admin-password.missing"),
        "the message names the credential ID"
    );

    // An empty password.
    declaration.write(&declaration_of(
        json!({ "frank": admin("admin-password.empty") }),
        json!({}),
    ));
    declaration.credential("admin-password.empty", "\n");
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(!failed.status.success(), "an empty password exits non-zero");
    let message = output(&failed);
    assert!(message.contains(SETTING), "the message names {SETTING}");
    assert!(
        message.contains("admin-password.empty"),
        "the message names the credential ID"
    );

    // An invalid login, named with its credential ID.
    declaration.write(&declaration_of(
        json!({ "Frank": admin("admin-password.invalid") }),
        json!({}),
    ));
    declaration.credential("admin-password.invalid", "the password");
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(!failed.status.success(), "an invalid login exits non-zero");
    let message = output(&failed);
    assert!(message.contains(SETTING), "the message names {SETTING}");
    assert!(message.contains("Frank"), "the message names the login");
    assert!(
        message.contains("admin-password.invalid"),
        "the message names the credential ID"
    );

    // None of that touched the database: the Admin from the good start is
    // still enabled with the password it was given.
    declaration.write(&good);
    declaration.credential("admin-password.frank", "the password");
    let api = Api::start(&env, &declaration.envs()).await;
    sign_in_ok(&api, "frank", "the password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn a_reconciling_start_writes_no_audit_entry() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "grace": admin("admin-password.grace") }),
        json!({}),
    ));
    declaration.credential("admin-password.grace", "the password");

    let api = Api::start(&env, &declaration.envs()).await;
    let cookie = sign_in_ok(&api, "grace", "the password").await;
    let audit: Value = client()
        .get(api.admin_url("/api/audit"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /api/audit")
        .json()
        .await
        .expect("the audit log's JSON");
    assert_eq!(
        audit["items"],
        json!([]),
        "creating and declaring an Admin writes no audit entry"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn without_the_setting_runway_api_serves_as_before() {
    let env: TestEnv = fresh_env().await;
    let created = create_admin(&env, "heidi", "a console password").await;
    assert!(
        created.status.success(),
        "create-admin exits 0: {} {}",
        created.stdout,
        created.stderr
    );

    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "heidi", "a console password").await;
    assert!(session_works(&api, &cookie).await);
    api.sigterm().await;
}

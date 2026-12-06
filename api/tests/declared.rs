//! Declared Admins: `runway-api` reconciles the Admins in
//! `RUNWAY_API_DECLARED_FILE` at every start. The tests start the real binary
//! with a declaration file and a credentials directory, and assert over HTTP on
//! the two ports.

mod harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use harness::{Api, TestEnv, create_admin, error_code, fresh_env, start_output};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use runway_storage::admin::DisableAdminError;
use runway_storage::clients::generate_api_key;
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

/// The file's `clients` member: each Client's name and its credential IDs.
fn clients(entries: &[(&str, &[&str])]) -> Value {
    let mut member = serde_json::Map::new();
    for (name, credentials) in entries {
        member.insert((*name).to_string(), client_declaration(credentials));
    }
    Value::Object(member)
}

fn fresh_key() -> String {
    generate_api_key().expect("a fresh API key")
}

async fn json_session(api: &Api, login: &str, password: &str) -> String {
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

async fn register_json(api: &Api, token: &str, name: &str) -> i64 {
    let response = client()
        .post(api.admin_url("/api/clients"))
        .bearer_auth(token)
        .json(&json!({ "name": name }))
        .send()
        .await
        .expect("POST /api/clients");
    assert_eq!(response.status(), StatusCode::CREATED);
    let body: Value = response.json().await.expect("a Client");
    body["id"].as_i64().expect("the Client's id")
}

/// A Console-issued key of a Client: the full secret and its prefix.
async fn issue_json(api: &Api, token: &str, client_id: i64) -> (String, String) {
    let response = client()
        .post(api.admin_url(&format!("/api/clients/{client_id}/keys")))
        .bearer_auth(token)
        .send()
        .await
        .expect("POST /api/clients/{id}/keys");
    assert_eq!(response.status(), StatusCode::CREATED);
    let body: Value = response.json().await.expect("an issued key");
    (
        body["key"].as_str().expect("the full key").to_string(),
        body["prefix"].as_str().expect("the prefix").to_string(),
    )
}

async fn clients_json(api: &Api, token: &str) -> Value {
    let response = client()
        .get(api.admin_url("/api/clients"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/clients");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("the Client list's JSON")
}

fn client_named<'a>(clients: &'a Value, name: &str) -> &'a Value {
    clients["items"]
        .as_array()
        .expect("the Client list's items")
        .iter()
        .find(|client| client["name"] == name)
        .unwrap_or_else(|| panic!("the Console lists the Client {name:?}"))
}

async fn key_status(api: &Api, key: &str) -> StatusCode {
    client()
        .get(api.url("/v1/designers"))
        .bearer_auth(key)
        .send()
        .await
        .expect("GET /v1/designers with the key")
        .status()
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

// ---- Declared Admins are read-only in the Admin Console ----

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

/// The table row that starts at `marker`: the marker to the row's end.
fn page_row<'a>(page: &'a str, marker: &str) -> &'a str {
    let start = page
        .find(marker)
        .unwrap_or_else(|| panic!("the page lists {marker}: {page}"));
    page[start..].split("</tr>").next().expect("the row's end")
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

#[tokio::test]
async fn a_declared_admin_is_marked_declared_in_the_json_list_and_on_the_admins_page() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let (api, alan_cookie) = declared_alan(&env, &declaration).await;
    create_console_admin(&api, &alan_cookie, "bea").await;
    create_console_admin(&api, &alan_cookie, "carol").await;

    let token = json_session(&api, "bea", "console password").await;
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
        page_row(&page, "<td>alan").contains("declared"),
        "the page marks alan declared: {page}"
    );
    assert!(
        page_row(&page, "<td>carol").contains("enabled"),
        "the page calls carol enabled: {page}"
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

    let token = json_session(&api, "bea", "console password").await;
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
    let token = json_session(&api, "bea", "console password").await;
    let alan = admin_id(&admins_json(&api, &token).await, "alan");
    let (_, page) = admins_page(&api, &bea_cookie).await;
    let response = form_post(
        &api,
        &format!("/admins/{alan}/disable"),
        &bea_cookie,
        &csrf_token(&page),
    )
    .await;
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

/// The storage-level race 0024's trigger exists for: a declare commits after
/// the disable's pre-check and before its INSERT, so only the trigger sees it,
/// and its CONSTRAINT name is what turns the refusal into `Declared`.
#[tokio::test]
async fn a_declare_landing_mid_disable_answers_declared_from_the_trigger() {
    let env = fresh_env().await;
    let hash = runway_storage::admin::hash_password("a password").expect("a password hash");
    let bea = env
        .storage
        .create_admin("bea", &hash)
        .await
        .expect("create bea");
    let alan = env
        .storage
        .create_admin("alan", &hash)
        .await
        .expect("create alan");

    // The declaration transaction marks alan Declared, uncommitted, and holds
    // his row, so the disable's pre-check cannot see the mark and its INSERT
    // waits at the trigger's lock.
    let mut declare = env.pool.begin().await.expect("begin the declare");
    sqlx::query("SELECT 1 FROM admin WHERE id = $1 FOR UPDATE")
        .bind(alan)
        .execute(&mut *declare)
        .await
        .expect("lock alan's row");
    sqlx::query("INSERT INTO admin_declared (admin_id) VALUES ($1)")
        .bind(alan)
        .execute(&mut *declare)
        .await
        .expect("declare alan");

    let storage = env.storage.clone();
    let disable = tokio::spawn(async move { storage.disable_admin(bea, alan).await });

    // Commit the declare only once the disable's INSERT is blocked on it, or
    // the disable could have read the mark in its pre-check instead.
    let mut blocked = false;
    for _ in 0..200 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
              WHERE datname = current_database()
                AND state = 'active' AND wait_event_type = 'Lock'",
        )
        .fetch_one(&env.pool)
        .await
        .expect("read the waiting backends");
        if waiting > 0 {
            blocked = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(blocked, "the disable's INSERT waits at the trigger's lock");
    declare.commit().await.expect("commit the declare");

    match disable.await.expect("the disable task") {
        Err(DisableAdminError::Declared) => {}
        other => panic!("a declare landing mid-disable answers Declared: {other:?}"),
    }
    let disabled: i64 =
        sqlx::query_scalar("SELECT count(*) FROM admin_disabled WHERE admin_id = $1")
            .bind(alan)
            .fetch_one(&env.pool)
            .await
            .expect("read alan's disable");
    assert_eq!(disabled, 0, "the refused disable writes no mark");
    let logged: i64 =
        sqlx::query_scalar("SELECT count(*) FROM admin_action WHERE kind = 'admin_disabled'")
            .fetch_one(&env.pool)
            .await
            .expect("read the audit log");
    assert_eq!(logged, 0, "the refused disable writes no audit entry");
}

#[tokio::test]
async fn a_console_admin_is_still_disabled_through_the_json_api_and_the_html_form() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let (api, alan_cookie) = declared_alan(&env, &declaration).await;
    create_console_admin(&api, &alan_cookie, "bea").await;
    create_console_admin(&api, &alan_cookie, "carol").await;
    create_console_admin(&api, &alan_cookie, "dave").await;

    let token = json_session(&api, "bea", "console password").await;
    let admins = admins_json(&api, &token).await;
    let carol = admin_id(&admins, "carol");
    let dave = admin_id(&admins, "dave");

    let response = disable_json(&api, &token, carol).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_sign_in_fails(&api, "carol", "console password").await;

    let bea_cookie = sign_in_ok(&api, "bea", "console password").await;
    let (_, page) = admins_page(&api, &bea_cookie).await;
    let response = form_post(
        &api,
        &format!("/admins/{dave}/disable"),
        &bea_cookie,
        &csrf_token(&page),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_sign_in_fails(&api, "dave", "console password").await;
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
    declaration.credential("client-key.frontend.0", &format!("{}\n", fresh_key()));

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
    let key = fresh_key();
    declaration.write(&declaration_of(
        json!({ "grace": admin("admin-password.grace") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.grace", "the password");
    declaration.credential("client-key.frontend.0", &format!("{key}\n"));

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
        "declaring an Admin, a Client and its key writes no audit entry"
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

#[tokio::test]
async fn a_declared_clients_key_calls_the_catalogue() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let key = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{key}\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(
        key_status(&api, &key).await,
        StatusCode::OK,
        "a declared Client's key calls /v1"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn a_restart_with_a_key_removed_revokes_it_and_keeps_the_other() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let removed = fresh_key();
    let kept = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[(
            "frontend",
            &["client-key.frontend.0", "client-key.frontend.1"],
        )]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{removed}\n"));
    declaration.credential("client-key.frontend.1", &format!("{kept}\r\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(key_status(&api, &removed).await, StatusCode::OK);
    assert_eq!(key_status(&api, &kept).await, StatusCode::OK);
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.1"])]),
    ));
    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(
        key_status(&api, &removed).await,
        StatusCode::UNAUTHORIZED,
        "the removed key is revoked at once"
    );
    assert_eq!(
        key_status(&api, &kept).await,
        StatusCode::OK,
        "the other declared key of the Client still works"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn a_restart_that_declares_a_revoked_key_refuses_the_start() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let revoked = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{revoked}\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(key_status(&api, &revoked).await, StatusCode::OK);
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        json!({}),
    ));
    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(
        key_status(&api, &revoked).await,
        StatusCode::UNAUTHORIZED,
        "leaving revokes the key"
    );
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(
        !failed.status.success(),
        "declaring a revoked key exits non-zero"
    );
    let message = output(&failed);
    assert!(
        message.contains(&revoked[..8]),
        "the message names the key's prefix {}: {message}",
        &revoked[..8]
    );
}

#[tokio::test]
async fn a_restart_with_a_malformed_key_refuses_the_start_without_naming_it() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        json!({}),
    ));
    declaration.credential("admin-password.alice", "the password");
    let api = Api::start(&env, &declaration.envs()).await;
    api.sigterm().await;

    let valid = fresh_key();
    // 43 characters whose last one carries bits a 32-byte payload never sets.
    let mut noncanonical = valid.into_bytes();
    let last = noncanonical.len() - 1;
    noncanonical[last] = b'B';
    let malformed = [
        "x".repeat(42),
        format!("{}+", "A".repeat(42)),
        String::from_utf8(noncanonical).expect("an ASCII key"),
    ];
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.bad"])]),
    ));
    for bad in &malformed {
        declaration.credential("client-key.frontend.bad", bad);
        let failed = start_output(&env, &declaration.envs()).await;
        assert!(
            !failed.status.success(),
            "the malformed key {bad:?} exits non-zero"
        );
        let message = output(&failed);
        assert!(
            message.contains(SETTING),
            "the message names {SETTING}: {message}"
        );
        assert!(
            message.contains("client-key.frontend.bad"),
            "the message names the credential ID: {message}"
        );
        assert!(
            !message.contains(bad.as_str()),
            "the message never names the credential's content: {message}"
        );
    }
}

#[tokio::test]
async fn removing_a_client_revokes_its_declared_keys_but_keeps_it_registered() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "the password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "the password").await;
    let client_id = register_json(&api, &token, "frontend").await;
    let (console_key, _) = issue_json(&api, &token, client_id).await;
    api.sigterm().await;

    let declaration = Declaration::new();
    let declared_key = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{declared_key}\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(key_status(&api, &declared_key).await, StatusCode::OK);
    assert_eq!(
        key_status(&api, &console_key).await,
        StatusCode::OK,
        "the key issued before the Client was declared still works"
    );
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        json!({}),
    ));
    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(
        key_status(&api, &declared_key).await,
        StatusCode::UNAUTHORIZED,
        "the Client's Declared key is revoked"
    );
    assert_eq!(
        key_status(&api, &console_key).await,
        StatusCode::OK,
        "its Console-issued key is untouched"
    );
    let token = json_session(&api, "alice", "the password").await;
    let clients = clients_json(&api, &token).await;
    assert_eq!(
        client_named(&clients, "frontend")["id"],
        json!(client_id),
        "the Client stays registered with its id"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn declaring_a_client_registered_in_the_console_keeps_its_name_and_id() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        json!({}),
    ));
    declaration.credential("admin-password.alice", "the password");

    let api = Api::start(&env, &declaration.envs()).await;
    let token = json_session(&api, "alice", "the password").await;
    let client_id = register_json(&api, &token, "frontend").await;
    api.sigterm().await;

    let key = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("client-key.frontend.0", &format!("{key}\n"));
    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(
        key_status(&api, &key).await,
        StatusCode::OK,
        "the declared key of it works"
    );
    let token = json_session(&api, "alice", "the password").await;
    let clients = clients_json(&api, &token).await;
    let registered = client_named(&clients, "frontend");
    assert_eq!(registered["id"], json!(client_id), "its id is unchanged");
    assert_eq!(
        registered["name"],
        json!("frontend"),
        "its name is unchanged"
    );
    assert_eq!(
        registered["keys"][0]["prefix"],
        json!(&key[..8]),
        "its declared key is listed on the same Client"
    );
    api.sigterm().await;
}

#[tokio::test]
async fn a_failed_start_changes_nothing() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let revoked = fresh_key();
    declaration.write(&declaration_of(
        json!({ "frank": admin("admin-password.frank") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.frank", "the password");
    declaration.credential("client-key.frontend.0", &format!("{revoked}\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    sign_in_ok(&api, "frank", "the password").await;
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "frank": admin("admin-password.frank") }),
        json!({}),
    ));
    let api = Api::start(&env, &declaration.envs()).await;
    assert_eq!(key_status(&api, &revoked).await, StatusCode::UNAUTHORIZED);
    api.sigterm().await;

    // Removing the Admin and declaring the now revoked key in one file: the
    // key refuses the start, so the Admin is not undeclared either.
    declaration.write(&declaration_of(
        json!({}),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(!failed.status.success(), "a revoked key exits non-zero");

    // No declaration file: Frank only signs in if the failed start left his
    // Declared mark and enabled state as they were.
    let api = Api::start(&env, &[]).await;
    sign_in_ok(&api, "frank", "the password").await;
    api.sigterm().await;
}

#[tokio::test]
async fn a_key_declared_twice_or_under_another_client_refuses_the_start() {
    let env = fresh_env().await;
    let declaration = Declaration::new();
    let shared = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[(
            "frontend",
            &["client-key.frontend.0", "client-key.frontend.1"],
        )]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{shared}\n"));
    declaration.credential("client-key.frontend.1", &format!("{shared}\n"));

    let failed = start_output(&env, &declaration.envs()).await;
    assert!(
        !failed.status.success(),
        "the same key twice exits non-zero"
    );
    assert!(
        output(&failed).contains(&shared[..8]),
        "the message names the key's prefix: {}",
        output(&failed)
    );

    // A key already issued to one Client, declared under another.
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        json!({}),
    ));
    let api = Api::start(&env, &declaration.envs()).await;
    let token = json_session(&api, "alice", "the password").await;
    let client_id = register_json(&api, &token, "frontend").await;
    let (console_key, prefix) = issue_json(&api, &token, client_id).await;
    api.sigterm().await;

    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("backend", &["client-key.backend.0"])]),
    ));
    declaration.credential("client-key.backend.0", &format!("{console_key}\n"));
    let failed = start_output(&env, &declaration.envs()).await;
    assert!(
        !failed.status.success(),
        "a key of another Client exits non-zero"
    );
    assert!(
        output(&failed).contains(&prefix),
        "the message names the key's prefix {prefix}: {}",
        output(&failed)
    );
}

// ---- Declared Clients and API keys are read-only in the Admin Console ----

fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let start = text.find(start).expect("the start marker") + start.len();
    text[start..].split(end).next().expect("the end marker")
}

/// The table row of the key with `prefix`: its prefix cell to the row's end.
fn key_row<'a>(page: &'a str, prefix: &str) -> &'a str {
    page_row(page, &format!("<code>{prefix}</code>"))
}

async fn clients_page(api: &Api, cookie: &str) -> (StatusCode, String) {
    let response = client()
        .get(api.admin_url("/clients"))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET /clients");
    let status = response.status();
    (status, response.text().await.expect("the Clients page"))
}

async fn form_post(api: &Api, path: &str, cookie: &str, csrf: &str) -> reqwest::Response {
    client()
        .post(api.admin_url(path))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(serde_urlencoded::to_string([("csrf_token", csrf)]).expect("a URL-encoded form"))
        .send()
        .await
        .expect("POST a Clients form")
}

async fn audit(api: &Api, token: &str) -> Value {
    client()
        .get(api.admin_url("/api/audit?page_size=100"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit")
        .json()
        .await
        .expect("the audit log's JSON")
}

/// A declaration with one Declared Client and key, a Console-registered
/// Client, and a session for both the JSON API and the HTML pages.
struct DeclaredClients {
    _declaration: Declaration,
    api: Api,
    token: String,
    cookie: String,
    declared_client_id: i64,
    declared_key_id: i64,
    declared_key: String,
    console_client_id: i64,
}

async fn declared_and_console_clients() -> DeclaredClients {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "the password")
            .await
            .status
            .success()
    );
    let declaration = Declaration::new();
    let key = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{key}\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    let token = json_session(&api, "alice", "the password").await;
    let cookie = sign_in_ok(&api, "alice", "the password").await;

    let listed = clients_json(&api, &token).await;
    let declared = client_named(&listed, "frontend");
    let declared_client_id = declared["id"].as_i64().expect("the Declared Client's id");
    let declared_key_id = declared["keys"][0]["id"]
        .as_i64()
        .expect("the Declared key's id");
    let console_client_id = register_json(&api, &token, "backend").await;

    DeclaredClients {
        _declaration: declaration,
        api,
        token,
        cookie,
        declared_client_id,
        declared_key_id,
        declared_key: key,
        console_client_id,
    }
}

#[tokio::test]
async fn declared_clients_and_keys_are_marked_and_have_no_console_controls() {
    let fixture = declared_and_console_clients().await;
    issue_json(&fixture.api, &fixture.token, fixture.console_client_id).await;

    let listed = clients_json(&fixture.api, &fixture.token).await;
    let declared = client_named(&listed, "frontend");
    assert_eq!(declared["declared"], json!(true));
    assert_eq!(declared["keys"][0]["declared"], json!(true));
    let console = client_named(&listed, "backend");
    assert_eq!(console["declared"], json!(false));
    assert_eq!(console["keys"][0]["declared"], json!(false));
    let declared_prefix = declared["keys"][0]["prefix"]
        .as_str()
        .expect("the Declared key's prefix");
    let console_prefix = console["keys"][0]["prefix"]
        .as_str()
        .expect("the Console key's prefix");

    let (status, page) = clients_page(&fixture.api, &fixture.cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        page.contains("<td>frontend <span class=\"declared\">declared</span></td>"),
        "the page marks the Declared Client: {page}"
    );
    let declared_row = key_row(&page, declared_prefix);
    assert!(
        declared_row.contains("declared"),
        "the page marks the Declared key: {declared_row}"
    );
    let console_row = key_row(&page, console_prefix);
    assert!(
        console_row.contains("active"),
        "the Console-issued key is active: {console_row}"
    );
    assert!(
        !page.contains(&format!(
            "action=\"/clients/{}/keys\"",
            fixture.declared_client_id
        )),
        "the Declared Client has no issue form"
    );
    assert!(
        !page.contains(&format!(
            "action=\"/keys/{}/revoke\"",
            fixture.declared_key_id
        )),
        "the Declared key has no revoke form"
    );
    assert!(
        page.contains(&format!(
            "action=\"/clients/{}/keys\"",
            fixture.console_client_id
        )),
        "the Console-registered Client still has its issue form"
    );

    fixture.api.sigterm().await;
}

#[tokio::test]
async fn issuing_or_revoking_a_declared_clients_key_is_refused_and_writes_no_audit_entry() {
    let fixture = declared_and_console_clients().await;
    let before = audit(&fixture.api, &fixture.token).await;

    let response = client()
        .post(
            fixture
                .api
                .admin_url(&format!("/api/clients/{}/keys", fixture.declared_client_id)),
        )
        .bearer_auth(&fixture.token)
        .send()
        .await
        .expect("POST /api/clients/{id}/keys for the Declared Client");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(response).await, "declared");

    let response = client()
        .post(
            fixture
                .api
                .admin_url(&format!("/api/keys/{}/revoke", fixture.declared_key_id)),
        )
        .bearer_auth(&fixture.token)
        .send()
        .await
        .expect("POST /api/keys/{id}/revoke for the Declared key");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(response).await, "declared");

    let (_, page) = clients_page(&fixture.api, &fixture.cookie).await;
    let csrf = csrf_token(&page);
    let refused = form_post(
        &fixture.api,
        &format!("/clients/{}/keys", fixture.declared_client_id),
        &fixture.cookie,
        &csrf,
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert!(
        refused
            .text()
            .await
            .expect("the refusal")
            .contains("Declared"),
        "the form names the Declared Client's refusal"
    );
    let refused = form_post(
        &fixture.api,
        &format!("/keys/{}/revoke", fixture.declared_key_id),
        &fixture.cookie,
        &csrf,
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    assert!(
        refused
            .text()
            .await
            .expect("the refusal")
            .contains("Declared"),
        "the form names the Declared key's refusal"
    );

    assert_eq!(
        key_status(&fixture.api, &fixture.declared_key).await,
        StatusCode::OK,
        "the Declared key still calls /v1"
    );
    let after = audit(&fixture.api, &fixture.token).await;
    assert_eq!(
        after["items"], before["items"],
        "a refused issuing or revocation writes no audit entry"
    );

    fixture.api.sigterm().await;
}

#[tokio::test]
async fn a_console_registered_clients_keys_are_issued_and_revoked_as_before() {
    let fixture = declared_and_console_clients().await;
    let (_, page) = clients_page(&fixture.api, &fixture.cookie).await;
    let csrf = csrf_token(&page);

    let issued = form_post(
        &fixture.api,
        &format!("/clients/{}/keys", fixture.console_client_id),
        &fixture.cookie,
        &csrf,
    )
    .await;
    assert_eq!(issued.status(), StatusCode::OK);
    let issued_page = issued.text().await.expect("the page with the new key");
    let key = between(
        &issued_page,
        "<p class=\"key\">New API key: <code>",
        "</code>",
    )
    .to_string();
    assert_eq!(key_status(&fixture.api, &key).await, StatusCode::OK);
    let key_id: i64 = between(&issued_page, "action=\"/keys/", "/revoke\"")
        .parse()
        .expect("the key's id");

    let revoked = form_post(
        &fixture.api,
        &format!("/keys/{key_id}/revoke"),
        &fixture.cookie,
        &csrf_token(&issued_page),
    )
    .await;
    assert_eq!(revoked.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        key_status(&fixture.api, &key).await,
        StatusCode::UNAUTHORIZED,
        "the form revokes the Console-issued key"
    );

    let (key, prefix) = issue_json(&fixture.api, &fixture.token, fixture.console_client_id).await;
    assert_eq!(key_status(&fixture.api, &key).await, StatusCode::OK);
    let listed = clients_json(&fixture.api, &fixture.token).await;
    let console = client_named(&listed, "backend");
    assert_eq!(console["declared"], json!(false));
    let issued = console["keys"]
        .as_array()
        .expect("the Console Client's keys")
        .iter()
        .find(|key| key["prefix"] == json!(prefix))
        .expect("the JSON-issued key is listed");
    assert_eq!(issued["declared"], json!(false));

    let key_id = issued["id"].as_i64().expect("the key's id");
    let response = client()
        .post(fixture.api.admin_url(&format!("/api/keys/{key_id}/revoke")))
        .bearer_auth(&fixture.token)
        .send()
        .await
        .expect("POST /api/keys/{id}/revoke for the Console Client");
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        key_status(&fixture.api, &key).await,
        StatusCode::UNAUTHORIZED,
        "the JSON API revokes the Console-issued key"
    );

    fixture.api.sigterm().await;
}

//! Declared Admins: `runway-api` reconciles the Admins in
//! `RUNWAY_API_DECLARED_FILE` at every start. The tests start the real binary
//! with a declaration file and a credentials directory, and assert over HTTP on
//! the two ports.

mod harness;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use harness::{Api, TestEnv, create_admin, fresh_env, start_output};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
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
    let declaration = Declaration::new();
    let declared_key = fresh_key();
    declaration.write(&declaration_of(
        json!({ "alice": admin("admin-password.alice") }),
        clients(&[("frontend", &["client-key.frontend.0"])]),
    ));
    declaration.credential("admin-password.alice", "the password");
    declaration.credential("client-key.frontend.0", &format!("{declared_key}\n"));

    let api = Api::start(&env, &declaration.envs()).await;
    let token = json_session(&api, "alice", "the password").await;
    let clients = clients_json(&api, &token).await;
    let client_id = client_named(&clients, "frontend")["id"]
        .as_i64()
        .expect("the Client's id");
    let (console_key, _) = issue_json(&api, &token, client_id).await;
    assert_eq!(key_status(&api, &declared_key).await, StatusCode::OK);
    assert_eq!(key_status(&api, &console_key).await, StatusCode::OK);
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

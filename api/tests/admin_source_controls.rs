//! The Admin Console's Source controls: pausing and resuming a Source's crawl,
//! and setting or clearing the Storage Budget, from the dashboard, the JSON
//! admin API, and the audit entries each action writes.

mod harness;

use harness::{Api, TestEnv, create_admin, fresh_env};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

/// A client that does not follow redirects, so an action's 303 is visible.
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

async fn seed_source(env: &TestEnv, name: &str) {
    sqlx::query(
        "INSERT INTO source (name) VALUES ($1::text)
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name",
    )
    .bind(name)
    .execute(&env.pool)
    .await
    .expect("seed a Source");
}

async fn sign_in_ok(api: &Api, login: &str, password: &str) -> String {
    let body = serde_urlencoded::to_string([("login", login), ("password", password)])
        .expect("a URL-encoded sign-in form");
    let response = client()
        .post(api.admin_url("/sign-in"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /sign-in");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    response
        .headers()
        .get(SET_COOKIE)
        .expect("a session cookie")
        .to_str()
        .expect("a cookie header")
        .split(';')
        .next()
        .expect("the cookie pair")
        .to_string()
}

async fn json_session(api: &Api, login: &str, password: &str) -> String {
    let response = client()
        .post(api.admin_url("/api/sessions"))
        .json(&serde_json::json!({"login": login, "password": password}))
        .send()
        .await
        .expect("POST /api/sessions");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON session token");
    body["token"].as_str().expect("a token").to_string()
}

/// The CSRF token the refreshing Workers table carries in its forms.
async fn csrf_token(api: &Api, cookie: &str) -> String {
    let response = client()
        .get(api.admin_url("/workers"))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET /workers");
    assert_eq!(response.status(), StatusCode::OK);
    let html = response.text().await.expect("the Workers table");
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the table has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

async fn post_form(
    api: &Api,
    path: &str,
    cookie: &str,
    fields: &[(&str, &str)],
) -> reqwest::Response {
    client()
        .post(api.admin_url(path))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(serde_urlencoded::to_string(fields).expect("a URL-encoded form"))
        .send()
        .await
        .unwrap_or_else(|err| panic!("POST {path}: {err}"))
}

async fn get_home(api: &Api, cookie: &str) -> String {
    let response = client()
        .get(api.admin_url("/"))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET /");
    assert_eq!(response.status(), StatusCode::OK);
    response.text().await.expect("the dashboard")
}

/// The dashboard row of one Source, so an assertion reads only that Source.
fn source_row<'a>(html: &'a str, name: &str) -> &'a str {
    let start = html
        .find(&format!("data-source=\"{name}\""))
        .unwrap_or_else(|| panic!("the dashboard lists {name}: {html}"));
    let rest = &html[start..];
    &rest[..rest.find("</tr>").expect("a closed row")]
}

fn budget_override(html: &str) -> &str {
    const LABEL: &str = "Storage Budget override: ";
    let start = html.find(LABEL).expect("the override is shown") + LABEL.len();
    html[start..].split('<').next().expect("the override value")
}

async fn audit(api: &Api, token: &str) -> Vec<Value> {
    let response = client()
        .get(api.admin_url("/api/audit?page_size=100"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit");
    assert_eq!(response.status(), StatusCode::OK);
    response.json::<Value>().await.expect("a JSON audit page")["items"]
        .as_array()
        .expect("audit entries")
        .clone()
}

fn kinds_naming(entries: &[Value], kind: &str, source: &str) -> usize {
    entries
        .iter()
        .filter(|entry| entry["kind"] == kind)
        .filter(|entry| {
            entry["targets"]
                .as_array()
                .expect("targets")
                .iter()
                .any(|target| target["label"] == source)
        })
        .count()
}

#[tokio::test]
async fn pausing_and_resuming_a_source_changes_the_dashboard_and_the_audit_log() {
    let env = fresh_env().await;
    seed_source(&env, "firstview").await;
    assert!(
        create_admin(&env, "ada", "ada password")
            .await
            .status
            .success()
    );

    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "ada", "ada password").await;
    let csrf = csrf_token(&api, &cookie).await;
    let token = json_session(&api, "ada", "ada password").await;

    let paused = post_form(
        &api,
        "/sources/firstview/pause",
        &cookie,
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(paused.status(), StatusCode::SEE_OTHER);
    assert_eq!(paused.headers()[LOCATION], "/");

    let home = get_home(&api, &cookie).await;
    assert!(
        source_row(&home, "firstview").contains("paused"),
        "the Source is paused: {home}"
    );
    let entries = audit(&api, &token).await;
    assert_eq!(kinds_naming(&entries, "source_paused", "firstview"), 1);

    // A second pause of the same Source shows the state it is already in.
    let again = post_form(
        &api,
        "/sources/firstview/pause",
        &cookie,
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(again.status(), StatusCode::SEE_OTHER);
    let home = get_home(&api, &cookie).await;
    assert!(source_row(&home, "firstview").contains("paused"));
    assert_eq!(
        kinds_naming(&audit(&api, &token).await, "source_paused", "firstview"),
        1,
        "a pause that changed nothing is not logged again"
    );

    let resumed = post_form(
        &api,
        "/sources/firstview/resume",
        &cookie,
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(resumed.status(), StatusCode::SEE_OTHER);
    let home = get_home(&api, &cookie).await;
    assert!(
        source_row(&home, "firstview").contains("running"),
        "the Source is running: {home}"
    );
    let entries = audit(&api, &token).await;
    assert_eq!(kinds_naming(&entries, "source_resumed", "firstview"), 1);

    // Resuming a Source that is not paused shows the state it is in.
    let again = post_form(
        &api,
        "/sources/firstview/resume",
        &cookie,
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(again.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        kinds_naming(&audit(&api, &token).await, "source_resumed", "firstview"),
        1
    );
}

#[tokio::test]
async fn setting_and_clearing_the_storage_budget_changes_the_dashboard_and_the_audit_log() {
    let env = fresh_env().await;
    seed_source(&env, "firstview").await;
    assert!(
        create_admin(&env, "ada", "ada password")
            .await
            .status
            .success()
    );

    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "ada", "ada password").await;
    let csrf = csrf_token(&api, &cookie).await;
    let token = json_session(&api, "ada", "ada password").await;

    assert_eq!(budget_override(&get_home(&api, &cookie).await), "none");

    let set = post_form(
        &api,
        "/storage-budget",
        &cookie,
        &[("budget", "1GiB"), ("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(set.status(), StatusCode::SEE_OTHER);
    assert_eq!(set.headers()[LOCATION], "/");
    assert_eq!(
        budget_override(&get_home(&api, &cookie).await),
        (1 << 30).to_string(),
        "the budget is shown in bytes"
    );
    let entries = audit(&api, &token).await;
    let budget = entries
        .iter()
        .find(|entry| entry["kind"] == "storage_budget_set")
        .expect("the storage_budget_set entry");
    assert_eq!(
        budget["parameters"][0],
        format!("storage budget {}", 1 << 30),
        "the entry records the budget in bytes"
    );

    let cleared = post_form(
        &api,
        "/storage-budget/clear",
        &cookie,
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(cleared.status(), StatusCode::SEE_OTHER);
    assert_eq!(budget_override(&get_home(&api, &cookie).await), "none");
    let entries = audit(&api, &token).await;
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["kind"] == "storage_budget_cleared")
            .count(),
        1
    );
}

#[tokio::test]
async fn an_invalid_budget_is_refused_and_nothing_is_written() {
    let env = fresh_env().await;
    seed_source(&env, "firstview").await;
    assert!(
        create_admin(&env, "ada", "ada password")
            .await
            .status
            .success()
    );

    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "ada", "ada password").await;
    let csrf = csrf_token(&api, &cookie).await;
    let token = json_session(&api, "ada", "ada password").await;

    let refused = post_form(
        &api,
        "/storage-budget",
        &cookie,
        &[("budget", "1.5TB"), ("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let page = refused.text().await.expect("the refused dashboard");
    assert!(
        page.contains("1.5TB"),
        "the message names the refused value: {page}"
    );

    let json = client()
        .put(api.admin_url("/api/storage-budget"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"budget": "1.5TB"}))
        .send()
        .await
        .expect("PUT /api/storage-budget");
    assert_eq!(json.status(), StatusCode::BAD_REQUEST);
    let body: Value = json.json().await.expect("a JSON error");
    assert_eq!(body["error"]["code"], "invalid_budget");

    assert_eq!(
        budget_override(&get_home(&api, &cookie).await),
        "none",
        "nothing was written"
    );
    let entries = audit(&api, &token).await;
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["kind"] == "storage_budget_set")
            .count(),
        0,
        "a refused budget writes no audit entry"
    );
}

#[tokio::test]
async fn the_json_api_has_the_same_actions_with_bytes_or_a_size_suffix() {
    let env = fresh_env().await;
    seed_source(&env, "firstview").await;
    assert!(
        create_admin(&env, "ada", "ada password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "ada", "ada password").await;

    let paused = client()
        .post(api.admin_url("/api/sources/firstview/pause"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/sources/firstview/pause");
    assert_eq!(paused.status(), StatusCode::NO_CONTENT);
    let dashboard: Value = client()
        .get(api.admin_url("/api/workers"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/workers")
        .json()
        .await
        .expect("the dashboard JSON");
    assert_eq!(dashboard["sources"][0]["paused"], true);

    let resumed = client()
        .post(api.admin_url("/api/sources/firstview/resume"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/sources/firstview/resume");
    assert_eq!(resumed.status(), StatusCode::NO_CONTENT);

    // A JSON number is bytes.
    let set = client()
        .put(api.admin_url("/api/storage-budget"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"budget": 1048576}))
        .send()
        .await
        .expect("PUT /api/storage-budget");
    assert_eq!(set.status(), StatusCode::NO_CONTENT);
    let dashboard: Value = client()
        .get(api.admin_url("/api/workers"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/workers")
        .json()
        .await
        .expect("the dashboard JSON");
    assert_eq!(dashboard["storage_budget_override"], 1_048_576);

    // A string is the same syntax as RUNWAY_STORAGE_BUDGET.
    let set = client()
        .put(api.admin_url("/api/storage-budget"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"budget": "500GiB"}))
        .send()
        .await
        .expect("PUT /api/storage-budget");
    assert_eq!(set.status(), StatusCode::NO_CONTENT);
    let dashboard: Value = client()
        .get(api.admin_url("/api/workers"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/workers")
        .json()
        .await
        .expect("the dashboard JSON");
    assert_eq!(dashboard["storage_budget_override"], 500 * (1i64 << 30));

    let cleared = client()
        .delete(api.admin_url("/api/storage-budget"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("DELETE /api/storage-budget");
    assert_eq!(cleared.status(), StatusCode::NO_CONTENT);
    let dashboard: Value = client()
        .get(api.admin_url("/api/workers"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/workers")
        .json()
        .await
        .expect("the dashboard JSON");
    assert_eq!(dashboard["storage_budget_override"], Value::Null);

    let unknown = client()
        .post(api.admin_url("/api/sources/nowhere/pause"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST a pause of an unknown Source");
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn each_action_is_refused_without_a_csrf_token_over_a_cookie_session() {
    let env = fresh_env().await;
    seed_source(&env, "firstview").await;
    assert!(
        create_admin(&env, "ada", "ada password")
            .await
            .status
            .success()
    );

    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "ada", "ada password").await;
    let csrf = csrf_token(&api, &cookie).await;

    for (path, fields) in [
        ("/sources/firstview/pause", vec![]),
        ("/sources/firstview/resume", vec![]),
        ("/storage-budget", vec![("budget", "1GiB")]),
        ("/storage-budget/clear", vec![]),
    ] {
        let refused = post_form(&api, path, &cookie, &fields).await;
        assert_eq!(
            refused.status(),
            StatusCode::FORBIDDEN,
            "{path} needs the CSRF token"
        );
    }

    let home = get_home(&api, &cookie).await;
    assert!(
        source_row(&home, "firstview").contains("running"),
        "no pause was written: {home}"
    );
    assert_eq!(budget_override(&home), "none", "no budget was written");

    let paused = post_form(
        &api,
        "/sources/firstview/pause",
        &cookie,
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(paused.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_console_openapi_document_lists_the_json_actions() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let document: Value = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json")
        .json()
        .await
        .expect("the OpenAPI document");
    for path in [
        "/api/sources/{name}/pause",
        "/api/sources/{name}/resume",
        "/api/storage-budget",
    ] {
        assert!(
            document["paths"].get(path).is_some(),
            "{path} is documented: {}",
            document["paths"]
        );
    }
}

//! The Admin Console's failed-work page and its retry actions, over the HTML
//! forms and the JSON admin API, with the `failed_work_retried` audit entries
//! they write.

mod harness;

use harness::{Api, TestEnv, create_admin, fresh_env};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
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
    let body: Value = response.json().await.expect("a session token");
    body["token"].as_str().expect("a token").to_string()
}

async fn seeded_env() -> TestEnv {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    env
}

async fn source_id(env: &TestEnv) -> i16 {
    sqlx::query_scalar("SELECT id FROM source WHERE name = 'firstview'")
        .fetch_one(&env.pool)
        .await
        .expect("the firstview Source")
}

/// A failed listing page, with its last error.
async fn seed_failed_listing_page(env: &TestEnv, url: &str, error: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO listing_page_work
             (source_id, url, order_key, state, attempts, last_error)
         VALUES ($1, $2::text::http_url, 0, 'failed', 3, $3::text::error_text)
         RETURNING id",
    )
    .bind(source_id(env).await)
    .bind(url)
    .bind(error)
    .fetch_one(&env.pool)
    .await
    .expect("seed a failed listing page")
}

async fn seed_failed_fetch(env: &TestEnv, image_collection_ref: &str, error: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO image_collection_fetch_work
             (source_id, image_collection_ref, order_key, state, attempts,
              last_error)
         VALUES ($1, $2::text::source_ref, 0, 'failed', 3, $3::text::error_text)
         RETURNING id",
    )
    .bind(source_id(env).await)
    .bind(image_collection_ref)
    .bind(error)
    .fetch_one(&env.pool)
    .await
    .expect("seed a failed Fetch")
}

async fn seed_failed_download(env: &TestEnv, image_ref: &str, error: &str) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO image_download_work
             (source_id, image_ref, order_key, state, attempts, last_error)
         VALUES ($1, $2::text::source_ref, 0, 'failed', 3, $3::text::error_text)
         RETURNING id",
    )
    .bind(source_id(env).await)
    .bind(image_ref)
    .bind(error)
    .fetch_one(&env.pool)
    .await
    .expect("seed a failed Image download")
}

async fn pending(env: &TestEnv, queue: &str) -> i64 {
    let sql = match queue {
        "listing_page_work" => {
            "SELECT count(*) FROM listing_page_work WHERE state IN ('queued', 'running')"
        }
        "image_collection_fetch_work" => {
            "SELECT count(*) FROM image_collection_fetch_work WHERE state IN ('queued', 'running')"
        }
        "image_download_work" => {
            "SELECT count(*) FROM image_download_work WHERE state IN ('queued', 'running')"
        }
        other => panic!("unknown queue {other}"),
    };
    sqlx::query_scalar(sql)
        .fetch_one(&env.pool)
        .await
        .expect("count the pending units")
}

async fn audit_entries(api: &Api, token: &str) -> Vec<Value> {
    let response = client()
        .get(api.admin_url("/api/audit?page_size=100"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("an audit page");
    body["items"].as_array().expect("entries").clone()
}

#[tokio::test]
async fn each_queues_failed_units_are_listed_with_their_last_error() {
    let env = seeded_env().await;
    let image = harness::seed_image(&env, "Chanel", "look-1", "image-1").await;
    harness::seed_image_at(&env, image.image_collection_id, "image-2", 1, true).await;

    let listing = seed_failed_listing_page(
        &env,
        "https://firstview.example/women",
        "discovery timed out",
    )
    .await;
    let fetch = seed_failed_fetch(&env, "look-1", "HTTP 500").await;
    let older = seed_failed_download(&env, "image-1", "connection reset").await;
    let newer = seed_failed_download(&env, "image-2", "HTTP 503").await;

    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;

    let page = client()
        .get(api.admin_url("/api/sources/firstview/failed/listing_page"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET the failed listing pages");
    assert_eq!(page.status(), StatusCode::OK);
    let page: Value = page.json().await.expect("a failed-work page");
    assert_eq!(page["items"].as_array().expect("items").len(), 1);
    assert_eq!(page["items"][0]["id"], listing);
    assert_eq!(page["items"][0]["attempts"], 3);
    assert_eq!(page["items"][0]["last_error"], "discovery timed out");

    let page = client()
        .get(api.admin_url("/api/sources/firstview/failed/image_collection_fetch"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET the failed Fetches");
    let page: Value = page.json().await.expect("a failed-work page");
    assert_eq!(page["items"][0]["id"], fetch);
    assert_eq!(page["items"][0]["last_error"], "HTTP 500");

    let page = client()
        .get(api.admin_url("/api/sources/firstview/failed/image_download?page_size=1"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET the failed downloads");
    let page: Value = page.json().await.expect("a failed-work page");
    let items = page["items"].as_array().expect("items");
    assert_eq!(items.len(), 1);
    assert_eq!(items[0]["id"], newer, "the newest failed unit comes first");
    assert_eq!(items[0]["last_error"], "HTTP 503");
    assert_eq!(items[0]["reference"], "image-2");
    let cursor = page["next_cursor"].as_str().expect("a next cursor");
    let next = client()
        .get(api.admin_url(&format!(
            "/api/sources/firstview/failed/image_download?page_size=1&cursor={cursor}"
        )))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET the second failed-work page");
    let next: Value = next.json().await.expect("a failed-work page");
    assert_eq!(next["items"][0]["id"], older);
    assert!(next["next_cursor"].is_null(), "the last page has no cursor");

    let cookie = sign_in_ok(&api, "alice", "alice password").await;
    let html = client()
        .get(api.admin_url("/sources/firstview/failed/image_download"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the failed downloads page");
    assert_eq!(html.status(), StatusCode::OK);
    let html = html.text().await.expect("the failed-work page");
    assert!(html.contains("HTTP 503"), "the page shows the last error");
    assert!(html.contains("image-2"), "the page names the unit");
    assert!(
        html.contains("Retry all"),
        "the page has the retry-all form"
    );
}

#[tokio::test]
async fn retrying_one_unit_enqueues_one_pending_unit_and_names_it_in_the_audit_log() {
    let env = seeded_env().await;
    harness::seed_image(&env, "Chanel", "look-1", "image-1").await;
    let failed = seed_failed_fetch(&env, "look-1", "HTTP 500").await;
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;

    let retried = client()
        .post(api.admin_url(&format!(
            "/api/sources/firstview/failed/image_collection_fetch/{failed}/retry"
        )))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST the one-unit retry");
    assert_eq!(retried.status(), StatusCode::OK);
    let body: Value = retried.json().await.expect("a retry result");
    assert_eq!(body["queue"], "image_collection_fetch");
    assert_eq!(body["enqueued"], 1);
    assert_eq!(pending(&env, "image_collection_fetch_work").await, 1);

    let newest: i64 = sqlx::query_scalar(
        "SELECT id FROM image_collection_fetch_work
          WHERE state = 'queued' ORDER BY id DESC LIMIT 1",
    )
    .fetch_one(&env.pool)
    .await
    .expect("the new pending unit");
    assert!(newest > failed, "the retry is a new unit");

    let entries = audit_entries(&api, &token).await;
    let entry = entries
        .iter()
        .find(|entry| entry["kind"] == "failed_work_retried")
        .expect("the retry is in the audit log");
    assert!(
        entry["targets"]
            .as_array()
            .expect("targets")
            .iter()
            .any(|target| target["kind"] == "source" && target["label"] == "firstview")
    );
    assert!(
        entry["targets"]
            .as_array()
            .expect("targets")
            .iter()
            .any(|target| target["kind"] == "image_collection_fetch_work"
                && target["id"] == failed)
    );
    assert!(
        entry["parameters"]
            .as_array()
            .expect("parameters")
            .iter()
            .any(|parameter| parameter == "retried image_collection_fetch, enqueued 1")
    );
}

#[tokio::test]
async fn retrying_a_queue_enqueues_one_pending_unit_per_failed_item_and_a_second_retry_enqueues_none()
 {
    let env = seeded_env().await;
    harness::seed_image(&env, "Chanel", "look-1", "image-1").await;
    seed_failed_listing_page(&env, "https://firstview.example/women", "HTTP 500").await;
    seed_failed_listing_page(&env, "https://firstview.example/men", "HTTP 500").await;
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;

    let retried = client()
        .post(api.admin_url("/api/sources/firstview/failed/listing_page/retry"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST the retry-all");
    assert_eq!(retried.status(), StatusCode::OK);
    let body: Value = retried.json().await.expect("a retry result");
    assert_eq!(body["queue"], "listing_page");
    assert_eq!(body["enqueued"], 2);
    assert_eq!(pending(&env, "listing_page_work").await, 2);

    let again = client()
        .post(api.admin_url("/api/sources/firstview/failed/listing_page/retry"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST the second retry-all");
    assert_eq!(again.status(), StatusCode::OK);
    let again: Value = again.json().await.expect("a retry result");
    assert_eq!(again["enqueued"], 0);
    assert_eq!(
        pending(&env, "listing_page_work").await,
        2,
        "a pending unit is not enqueued twice"
    );

    let entries = audit_entries(&api, &token).await;
    let retries: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["kind"] == "failed_work_retried")
        .collect();
    assert_eq!(retries.len(), 2, "each action has its own entry");
    assert!(
        retries
            .iter()
            .any(|entry| entry["parameters"][0] == "retried listing_page, enqueued 2")
    );
    assert!(
        retries
            .iter()
            .any(|entry| entry["parameters"][0] == "retried listing_page, enqueued 0")
    );
    assert!(
        retries.iter().all(|entry| entry["targets"]
            .as_array()
            .expect("targets")
            .iter()
            .all(|target| target["kind"] != "listing_page_work")),
        "a retry of a whole queue names no unit"
    );
}

#[tokio::test]
async fn each_retry_action_is_refused_without_a_csrf_token_over_a_cookie_session() {
    let env = seeded_env().await;
    let image = harness::seed_image(&env, "Chanel", "look-1", "image-1").await;
    seed_failed_listing_page(&env, "https://firstview.example/women", "HTTP 500").await;
    let failed = seed_failed_download(&env, "image-1", "HTTP 500").await;
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "alice", "alice password").await;

    let page = client()
        .get(api.admin_url("/sources/firstview/failed/image_download"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the failed downloads page");
    let page = page.text().await.expect("the page");
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = page.find(FIELD).expect("a CSRF field") + FIELD.len();
    let csrf = page[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string();

    let refused = client()
        .post(api.admin_url("/sources/firstview/failed/listing_page/retry"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("POST the retry-all without a token");
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        pending(&env, "listing_page_work").await,
        0,
        "nothing was enqueued"
    );

    let refused = client()
        .post(api.admin_url(&format!(
            "/sources/firstview/failed/image_download/{failed}/retry"
        )))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("POST the one-unit retry without a token");
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(pending(&env, "image_download_work").await, 0);

    let body = serde_urlencoded::to_string([("csrf_token", csrf.as_str())]).expect("a form");
    let retried = client()
        .post(api.admin_url("/sources/firstview/failed/listing_page/retry"))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body.clone())
        .send()
        .await
        .expect("POST the retry-all with a token");
    assert_eq!(retried.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        retried
            .headers()
            .get(LOCATION)
            .and_then(|location| location.to_str().ok()),
        Some("/sources/firstview/failed/listing_page")
    );
    assert_eq!(pending(&env, "listing_page_work").await, 1);

    let retried = client()
        .post(api.admin_url(&format!(
            "/sources/firstview/failed/image_download/{failed}/retry"
        )))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST the one-unit retry with a token");
    assert_eq!(retried.status(), StatusCode::SEE_OTHER);
    assert_eq!(pending(&env, "image_download_work").await, 1);

    let _ = image;
}

#[tokio::test]
async fn the_json_endpoints_are_in_the_console_openapi_document() {
    let env = seeded_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json");
    assert_eq!(response.status(), StatusCode::OK);
    let document: Value = response.json().await.expect("the document");
    let paths = document["paths"].as_object().expect("paths");
    assert!(paths.contains_key("/api/sources/{source}/failed/{queue}"));
    assert!(paths.contains_key("/api/sources/{source}/failed/{queue}/retry"));
    assert!(paths.contains_key("/api/sources/{source}/failed/{queue}/{id}/retry"));
}

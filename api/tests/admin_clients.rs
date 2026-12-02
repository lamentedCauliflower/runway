//! The Admin Console's Clients page and JSON admin API: registering Clients,
//! issuing API keys that work at once, revoking them, and their audit entries.

mod harness;

use harness::{Api, create_admin, error_code, fresh_env};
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

fn session_cookie(response: &reqwest::Response) -> String {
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
    session_cookie(&response)
}

fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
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

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let start = text.find(start).expect("the start marker") + start.len();
    text[start..].split(end).next().expect("the end marker")
}

/// A client created for a JSON test, and its id.
async fn register_json(api: &Api, token: &str, name: &str) -> i64 {
    let response = client()
        .post(api.admin_url("/api/clients"))
        .bearer_auth(token)
        .json(&serde_json::json!({"name": name}))
        .send()
        .await
        .expect("POST /api/clients");
    assert_eq!(response.status(), StatusCode::CREATED);
    let body: Value = response.json().await.expect("a Client");
    body["id"].as_i64().expect("the Client's id")
}

async fn issue_json(api: &Api, token: &str, client_id: i64) -> Value {
    let response = client()
        .post(api.admin_url(&format!("/api/clients/{client_id}/keys")))
        .bearer_auth(token)
        .send()
        .await
        .expect("POST /api/clients/{id}/keys");
    assert_eq!(response.status(), StatusCode::CREATED);
    response.json().await.expect("an issued key")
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
async fn a_key_issued_in_the_console_works_at_once_and_answers_401_after_its_revocation() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "alice", "alice password").await;

    let (status, page) = clients_page(&api, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("Register a Client"), "the page has the form");

    let registered = client()
        .post(api.admin_url("/clients"))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(
            serde_urlencoded::to_string([
                ("name", "frontend"),
                ("csrf_token", csrf_token(&page).as_str()),
            ])
            .expect("a URL-encoded form"),
        )
        .send()
        .await
        .expect("POST /clients");
    assert_eq!(registered.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        registered
            .headers()
            .get(LOCATION)
            .and_then(|l| l.to_str().ok()),
        Some("/clients")
    );

    let (_, page) = clients_page(&api, &cookie).await;
    assert!(page.contains("frontend"), "the page lists the Client");
    let client_id: i64 = between(&page, "action=\"/clients/", "/keys\"")
        .parse()
        .expect("the Client's id");

    let issued = client()
        .post(api.admin_url(&format!("/clients/{client_id}/keys")))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(
            serde_urlencoded::to_string([("csrf_token", csrf_token(&page).as_str())])
                .expect("a URL-encoded form"),
        )
        .send()
        .await
        .expect("POST /clients/{id}/keys");
    assert_eq!(issued.status(), StatusCode::OK);
    let issued_page = issued
        .text()
        .await
        .expect("the Clients page with the new key");
    let key = between(
        &issued_page,
        "<p class=\"key\">New API key: <code>",
        "</code>",
    )
    .to_string();
    assert!(
        key.len() >= 43,
        "the key is at least 32 random bytes in base64url: {key}"
    );
    assert!(
        key.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "the key is URL-safe: {key}"
    );
    assert_eq!(
        key[..8],
        between(&issued_page, "<td><code>", "</code>")[..8],
        "the listed prefix is the key's first 8 characters"
    );
    let key_id: i64 = between(&issued_page, "action=\"/keys/", "/revoke\"")
        .parse()
        .expect("the key's id");

    let catalogue = client()
        .get(api.url("/v1/designers"))
        .bearer_auth(&key)
        .send()
        .await
        .expect("GET /v1/designers with the new key");
    assert_eq!(catalogue.status(), StatusCode::OK, "the key works at once");

    let revoked = client()
        .post(api.admin_url(&format!("/keys/{key_id}/revoke")))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(
            serde_urlencoded::to_string([("csrf_token", csrf_token(&issued_page).as_str())])
                .expect("a URL-encoded form"),
        )
        .send()
        .await
        .expect("POST /keys/{id}/revoke");
    assert_eq!(revoked.status(), StatusCode::SEE_OTHER);

    let catalogue = client()
        .get(api.url("/v1/designers"))
        .bearer_auth(&key)
        .send()
        .await
        .expect("GET /v1/designers with the revoked key");
    assert_eq!(catalogue.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_full_key_is_in_the_creation_response_only_and_later_views_show_its_prefix() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;
    let client_id = register_json(&api, &token, "frontend").await;
    let issued = issue_json(&api, &token, client_id).await;
    let key = issued["key"].as_str().expect("the full key").to_string();
    let prefix = issued["prefix"].as_str().expect("the prefix").to_string();
    assert_eq!(&key[..8], prefix);

    let response = client()
        .get(api.admin_url("/api/clients"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/clients");
    assert_eq!(response.status(), StatusCode::OK);
    let text = response.text().await.expect("the JSON Client list");
    assert!(!text.contains(&key), "the JSON list does not show the key");
    assert!(text.contains(&prefix), "the JSON list shows the prefix");
    let list: Value = serde_json::from_str(&text).expect("JSON");
    assert!(list["items"][0]["keys"][0].get("key").is_none());

    let response = client()
        .get(api.admin_url("/clients"))
        .header(COOKIE, sign_in_ok(&api, "alice", "alice password").await)
        .send()
        .await
        .expect("GET /clients");
    assert_eq!(response.status(), StatusCode::OK);
    let html = response.text().await.expect("the Clients page");
    assert!(
        !html.contains(&key),
        "the Clients page does not show the key"
    );
    assert!(html.contains(&prefix), "the Clients page shows the prefix");
}

#[tokio::test]
async fn registering_a_client_refuses_a_duplicate_or_invalid_name_with_a_clear_message() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;
    register_json(&api, &token, "frontend").await;

    let duplicate = client()
        .post(api.admin_url("/api/clients"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"name": "frontend"}))
        .send()
        .await
        .expect("POST a duplicate Client");
    assert_eq!(duplicate.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(duplicate).await, "taken_client_name");

    let invalid = client()
        .post(api.admin_url("/api/clients"))
        .bearer_auth(&token)
        .json(&serde_json::json!({"name": "Frontend App"}))
        .send()
        .await
        .expect("POST an invalid Client");
    assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    let body = invalid.text().await.expect("the error body");
    let body: Value = serde_json::from_str(&body).expect("JSON");
    assert_eq!(body["error"]["code"], "invalid_client_name");
    assert!(
        body["error"]["message"]
            .as_str()
            .expect("the message")
            .contains("invalid")
    );
}

#[tokio::test]
async fn the_audit_log_names_the_client_and_key_of_each_action() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;
    let client_id = register_json(&api, &token, "frontend").await;
    let issued = issue_json(&api, &token, client_id).await;
    let key_id = issued["id"].as_i64().expect("the key's id");
    let prefix = issued["prefix"].as_str().expect("the prefix").to_string();

    let revoked = client()
        .post(api.admin_url(&format!("/api/keys/{key_id}/revoke")))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/keys/{id}/revoke");
    assert_eq!(revoked.status(), StatusCode::NO_CONTENT);

    let page = audit(&api, &token).await;
    let entries = page["items"].as_array().expect("entries");
    let kinds: Vec<&str> = entries
        .iter()
        .map(|entry| entry["kind"].as_str().expect("a kind"))
        .collect();
    assert_eq!(
        kinds,
        ["api_key_revoked", "api_key_issued", "client_registered"]
    );

    assert_eq!(entries[2]["targets"][0]["kind"], "client");
    assert_eq!(entries[2]["targets"][0]["label"], "frontend");
    for entry in &entries[..2] {
        assert_eq!(entry["targets"][0]["kind"], "api_key");
        assert_eq!(entry["targets"][0]["label"], prefix);
    }

    // A second revocation is refused, and final.
    let again = client()
        .post(api.admin_url(&format!("/api/keys/{key_id}/revoke")))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/keys/{id}/revoke again");
    assert_eq!(again.status(), StatusCode::CONFLICT);
    assert_eq!(error_code(again).await, "already_revoked");
}

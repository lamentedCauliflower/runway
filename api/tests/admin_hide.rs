//! The Admin Console's Hide and Unhide: an Admin takes a record out of the
//! Catalogue API and puts it back, each action with its audit entry.

mod harness;

use harness::{Api, SeededImage, TestEnv, create_admin, fresh_env, seed_client, seed_image};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use reqwest::redirect::Policy;
use runway_storage::RenditionKind;
use serde_json::Value;
use sha2::{Digest, Sha256};

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

fn bytes(label: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
    bytes.extend_from_slice(format!(" {label} jpeg bytes").as_bytes());
    bytes
}

async fn store_both(env: &TestEnv, image: &SeededImage, label: &str) -> String {
    let thumbnail = bytes(&format!("{label} thumbnail"));
    env.storage
        .store_rendition(
            image.image_id,
            RenditionKind::Thumbnail,
            &thumbnail,
            512,
            341,
            "image/jpeg",
        )
        .await
        .expect("store the thumbnail Rendition");
    let full = bytes(&format!("{label} full"));
    env.storage
        .store_rendition(
            image.image_id,
            RenditionKind::Full,
            &full,
            1200,
            800,
            "image/jpeg",
        )
        .await
        .expect("store the full Rendition");
    Sha256::digest(bytes(&format!("{label} full")))
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn sign_in_token(api: &Api, login: &str, password: &str) -> String {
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

async fn sign_in_cookie(api: &Api, login: &str, password: &str) -> String {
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

fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

async fn html(api: &Api, cookie: &str, path: &str) -> String {
    let response = client()
        .get(api.admin_url(path))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET an Admin Console page");
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    response.text().await.expect("an HTML page")
}

async fn audit(api: &Api, token: &str) -> Value {
    let response = client()
        .get(api.admin_url("/api/audit"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON audit page")
}

async fn catalogue_image(api: &Api, key: &str, id: i64) -> StatusCode {
    client()
        .get(api.url(&format!("/v1/images/{id}")))
        .bearer_auth(key)
        .send()
        .await
        .expect("GET a Catalogue API Image")
        .status()
}

async fn rendition(api: &Api, sha256: &str) -> StatusCode {
    client()
        .get(api.url(&format!("/v1/renditions/{sha256}")))
        .send()
        .await
        .expect("GET a Rendition")
        .status()
}

#[tokio::test]
async fn hiding_an_image_withdraws_it_and_unhiding_brings_it_back() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    seed_client(&env, "frontend", "frontend-key").await;
    let image = seed_image(&env, "Balenciaga", "balenciaga-look", "balenciaga-image").await;
    let sha256 = store_both(&env, &image, "balenciaga").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "alice password").await;

    assert_eq!(
        catalogue_image(&api, "frontend-key", image.image_id).await,
        StatusCode::OK
    );
    assert_eq!(rendition(&api, &sha256).await, StatusCode::OK);

    let hidden = client()
        .post(api.admin_url(&format!("/api/images/{}/hide", image.image_id)))
        .bearer_auth(&token)
        .json(&serde_json::json!({"reason": "takedown request"}))
        .send()
        .await
        .expect("POST /api/images/{id}/hide");
    assert_eq!(hidden.status(), StatusCode::OK);
    let hidden: Value = hidden.json().await.expect("the Hide state");
    assert_eq!(hidden["hidden"], true);
    assert_eq!(hidden["hidden_by"], "alice");
    assert_eq!(hidden["reason"], "takedown request");

    assert_eq!(
        catalogue_image(&api, "frontend-key", image.image_id).await,
        StatusCode::NOT_FOUND,
        "the Catalogue API id is 404 at once"
    );
    assert_eq!(
        rendition(&api, &sha256).await,
        StatusCode::NOT_FOUND,
        "the Rendition URL is 404 at once"
    );

    let entries = audit(&api, &token).await;
    let hide = entries["items"]
        .as_array()
        .expect("audit entries")
        .iter()
        .find(|entry| entry["kind"] == "record_hidden")
        .unwrap_or_else(|| panic!("the hide is logged: {entries}"));
    assert_eq!(hide["admin"], "alice");
    assert_eq!(hide["targets"][0]["kind"], "image");
    assert_eq!(hide["targets"][0]["id"], image.image_id);
    assert_eq!(hide["parameters"][0], "reason takedown request");

    let again = client()
        .post(api.admin_url(&format!("/api/images/{}/hide", image.image_id)))
        .bearer_auth(&token)
        .json(&serde_json::json!({"reason": "a second reason"}))
        .send()
        .await
        .expect("hide the Image again");
    assert_eq!(again.status(), StatusCode::OK);
    let again: Value = again.json().await.expect("the current Hide state");
    assert_eq!(
        again["reason"], "takedown request",
        "hiding a Hidden record shows its current state"
    );
    let entries = audit(&api, &token).await;
    assert_eq!(
        entries["items"]
            .as_array()
            .expect("audit entries")
            .iter()
            .filter(|entry| entry["kind"] == "record_hidden")
            .count(),
        1,
        "the second hide writes no new entry"
    );

    let unhidden = client()
        .post(api.admin_url(&format!("/api/images/{}/unhide", image.image_id)))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/images/{id}/unhide");
    assert_eq!(unhidden.status(), StatusCode::OK);
    let unhidden: Value = unhidden.json().await.expect("the Unhide state");
    assert_eq!(unhidden["hidden"], false);
    assert_eq!(
        catalogue_image(&api, "frontend-key", image.image_id).await,
        StatusCode::OK,
        "the Catalogue API id is back"
    );
    assert_eq!(
        rendition(&api, &sha256).await,
        StatusCode::OK,
        "the Rendition URL is back"
    );
    let entries = audit(&api, &token).await;
    assert!(
        entries["items"]
            .as_array()
            .expect("audit entries")
            .iter()
            .any(|entry| entry["kind"] == "record_unhidden"
                && entry["targets"][0]["id"] == image.image_id),
        "the unhide is logged: {entries}"
    );

    let cookie = sign_in_cookie(&api, "alice", "alice password").await;
    let page = html(&api, &cookie, &format!("/images/{}", image.image_id)).await;
    assert!(
        page.contains("Hide"),
        "the Image page offers Hide again: {page}"
    );
    let _ = csrf_token(&page);
}

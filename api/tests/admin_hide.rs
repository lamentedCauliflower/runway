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
            runway_storage::ImageId::new(image.image_id),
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
            runway_storage::ImageId::new(image.image_id),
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

async fn post_form(
    api: &Api,
    cookie: &str,
    path: &str,
    fields: &[(&str, &str)],
) -> reqwest::Response {
    let body = serde_urlencoded::to_string(fields).expect("a URL-encoded form");
    client()
        .post(api.admin_url(path))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST an Admin Console form")
}

async fn post_json(api: &Api, token: &str, path: &str, body: Value) -> reqwest::Response {
    client()
        .post(api.admin_url(path))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .expect("POST a JSON admin API action")
}

#[tokio::test]
async fn a_hidden_designer_withdraws_its_images_and_the_console_shows_the_reason() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    seed_client(&env, "frontend", "frontend-key").await;
    let image = seed_image(&env, "Chanel", "chanel-look", "chanel-image").await;
    let sha256 = store_both(&env, &image, "chanel").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "alice password").await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;

    let page = html(&api, &cookie, &format!("/designers/{}", image.designer_id)).await;
    let csrf = csrf_token(&page);
    let hidden = post_form(
        &api,
        &cookie,
        &format!("/designers/{}/hide", image.designer_id),
        &[("csrf_token", &csrf), ("reason", "takedown request")],
    )
    .await;
    assert_eq!(hidden.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        hidden
            .headers()
            .get("location")
            .and_then(|l| l.to_str().ok()),
        Some(format!("/designers/{}", image.designer_id).as_str())
    );

    let page = html(&api, &cookie, &format!("/designers/{}", image.designer_id)).await;
    assert!(
        page.contains("takedown request"),
        "the Designer page shows the reason: {page}"
    );
    assert!(page.contains("Unhide"), "the page offers Unhide: {page}");

    assert_eq!(
        catalogue_image(&api, "frontend-key", image.image_id).await,
        StatusCode::NOT_FOUND,
        "the Image under the Hidden Designer is withdrawn"
    );
    assert_eq!(
        rendition(&api, &sha256).await,
        StatusCode::NOT_FOUND,
        "its Rendition URL is withdrawn"
    );

    let entries = audit(&api, &token).await;
    let hide = entries["items"]
        .as_array()
        .expect("audit entries")
        .iter()
        .find(|entry| entry["kind"] == "record_hidden")
        .unwrap_or_else(|| panic!("the hide is logged: {entries}"));
    assert_eq!(hide["targets"][0]["kind"], "designer");
    assert_eq!(hide["targets"][0]["id"], image.designer_id);
    assert_eq!(hide["parameters"][0], "reason takedown request");

    let unhidden = post_form(
        &api,
        &cookie,
        &format!("/designers/{}/unhide", image.designer_id),
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(unhidden.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        catalogue_image(&api, "frontend-key", image.image_id).await,
        StatusCode::OK,
        "the Image comes back with the Designer"
    );
    assert_eq!(rendition(&api, &sha256).await, StatusCode::OK);
}

#[tokio::test]
async fn every_record_kind_hides_and_unhides_with_its_audit_target_and_a_blank_reason_is_none() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Prada", "prada-look", "prada-image").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "alice password").await;

    let kinds = [
        (
            "designer",
            image.designer_id,
            format!("/api/designers/{}", image.designer_id),
        ),
        (
            "collection",
            image.collection_id,
            format!("/api/collections/{}", image.collection_id),
        ),
        (
            "image_collection",
            image.image_collection_id,
            format!("/api/image-collections/{}", image.image_collection_id),
        ),
        (
            "image",
            image.image_id,
            format!("/api/images/{}", image.image_id),
        ),
    ];
    for (kind, _id, path) in kinds {
        let hidden = post_json(&api, &token, &format!("{path}/hide"), serde_json::json!({})).await;
        assert_eq!(hidden.status(), StatusCode::OK, "hide {kind}");
        let hidden: Value = hidden.json().await.expect("the Hide state");
        assert_eq!(hidden["hidden"], true);
        assert_eq!(hidden["direct"], true);
        assert_eq!(hidden["reason"], "", "a blank reason is no reason");

        let unhidden = post_json(
            &api,
            &token,
            &format!("{path}/unhide"),
            serde_json::json!({}),
        )
        .await;
        assert_eq!(unhidden.status(), StatusCode::OK, "unhide {kind}");
        let unhidden: Value = unhidden.json().await.expect("the Unhide state");
        assert_eq!(unhidden["hidden"], false);
    }

    let entries = audit(&api, &token).await;
    let entries = entries["items"].as_array().expect("audit entries");
    for (kind, id, _) in [
        ("designer", image.designer_id, ""),
        ("collection", image.collection_id, ""),
        ("image_collection", image.image_collection_id, ""),
        ("image", image.image_id, ""),
    ] {
        for action in ["record_hidden", "record_unhidden"] {
            let entry = entries
                .iter()
                .find(|entry| {
                    entry["kind"] == action
                        && entry["targets"][0]["id"] == id
                        && entry["targets"][0]["kind"] == kind
                })
                .unwrap_or_else(|| panic!("{action} names {kind} {id}: {entries:?}"));
            assert_eq!(entry["targets"][0]["kind"], kind);
            assert_eq!(
                entry["parameters"].as_array().expect("parameters").len(),
                0,
                "a blank reason records no parameter"
            );
        }
    }

    let document: Value = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json")
        .json()
        .await
        .expect("the OpenAPI document");
    for path in [
        "/api/designers/{id}/hide",
        "/api/designers/{id}/unhide",
        "/api/collections/{id}/hide",
        "/api/collections/{id}/unhide",
        "/api/image-collections/{id}/hide",
        "/api/image-collections/{id}/unhide",
        "/api/images/{id}/hide",
        "/api/images/{id}/unhide",
    ] {
        assert!(
            document["paths"][path]["post"].is_object(),
            "the document describes POST {path}: {}",
            document["paths"]
        );
    }
}

#[tokio::test]
async fn a_merged_record_is_refused_with_the_record_to_hide_instead() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let survivor = harness::seed_designer(&env, "Maison Survivor").await;
    let merged = harness::seed_merged_designer(&env, "Maison Merged", survivor).await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "alice password").await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;

    let refused = post_json(
        &api,
        &token,
        &format!("/api/designers/{merged}/hide"),
        serde_json::json!({"reason": "takedown"}),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let refused: Value = refused.json().await.expect("the JSON refusal");
    assert_eq!(refused["error"]["code"], "hidden_not_merged");
    let message = refused["error"]["message"]
        .as_str()
        .expect("the refusal message");
    assert!(
        message.contains(&survivor.to_string()) && message.contains("instead"),
        "the refusal names the record to hide: {message}"
    );

    let page = html(&api, &cookie, &format!("/designers/{merged}")).await;
    let csrf = csrf_token(&page);
    let refused = post_form(
        &api,
        &cookie,
        &format!("/designers/{merged}/hide"),
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let body = refused.text().await.expect("the HTML refusal");
    assert!(
        body.contains("instead") && body.contains(&survivor.to_string()),
        "the Console says to hide the survivor: {body}"
    );

    let entries = audit(&api, &token).await;
    assert!(
        entries["items"]
            .as_array()
            .expect("audit entries")
            .iter()
            .all(|entry| entry["kind"] != "record_hidden"),
        "a refused hide writes no audit entry: {entries}"
    );
}

#[tokio::test]
async fn hide_and_unhide_are_refused_without_a_csrf_token_over_a_cookie_session() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Dior", "dior-look", "dior-image").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "alice password").await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;
    let page = html(&api, &cookie, &format!("/images/{}", image.image_id)).await;
    let csrf = csrf_token(&page);

    let refused = post_form(
        &api,
        &cookie,
        &format!("/images/{}/hide", image.image_id),
        &[("reason", "takedown")],
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let entries = audit(&api, &token).await;
    assert!(
        entries["items"]
            .as_array()
            .expect("audit entries")
            .iter()
            .all(|entry| entry["kind"] != "record_hidden"),
        "the refused hide writes no audit entry"
    );

    let hidden = post_form(
        &api,
        &cookie,
        &format!("/images/{}/hide", image.image_id),
        &[("csrf_token", &csrf), ("reason", "takedown")],
    )
    .await;
    assert_eq!(hidden.status(), StatusCode::SEE_OTHER);

    let refused = post_form(
        &api,
        &cookie,
        &format!("/images/{}/unhide", image.image_id),
        &[],
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    let page = html(&api, &cookie, &format!("/images/{}", image.image_id)).await;
    assert!(page.contains("Unhide"), "the Image is still Hidden: {page}");

    let unhidden = post_form(
        &api,
        &cookie,
        &format!("/images/{}/unhide", image.image_id),
        &[("csrf_token", &csrf)],
    )
    .await;
    assert_eq!(unhidden.status(), StatusCode::SEE_OTHER);
    let page = html(&api, &cookie, &format!("/images/{}", image.image_id)).await;
    assert!(page.contains("Hide"), "the Image is back: {page}");
}

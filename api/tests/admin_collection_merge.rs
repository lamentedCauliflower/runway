//! The Admin Console's manual Collection Merge: the loser's Catalogue API id
//! resolving to the survivor with both sets of Image Collections, Collections of
//! Designers already merged together, every refusal, and the `collections_merged`
//! audit entry in the Merge's one transaction.

mod harness;

use harness::{
    Api, create_admin, fresh_env, hide_collection, hide_designer, seed_client, seed_collection,
    seed_image_collection, seed_merged_designer,
};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

const KEY: &str = "runway-collection-merge-key";

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

async fn sign_in(api: &Api, login: &str, password: &str) -> String {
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

async fn merge_json(api: &Api, token: &str, survivor: i64, merged: i64) -> reqwest::Response {
    client()
        .post(api.admin_url("/api/collections/merge"))
        .bearer_auth(token)
        .json(&serde_json::json!({"survivor_id": survivor, "merged_id": merged}))
        .send()
        .await
        .expect("POST /api/collections/merge")
}

async fn audit(api: &Api, token: &str) -> Vec<Value> {
    let response = client()
        .get(api.admin_url("/api/audit?page_size=100"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON audit page");
    body["items"].as_array().expect("audit items").clone()
}

async fn get_catalogue(api: &Api, path: &str) -> Value {
    let response = client()
        .get(api.url(path))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET the Catalogue API");
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    response.json().await.expect("a JSON body")
}

async fn assert_refused(response: reqwest::Response, code: &str) -> String {
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body: Value = response.json().await.expect("a JSON error");
    assert_eq!(body["error"]["code"], code);
    body["error"]["message"]
        .as_str()
        .expect("a message")
        .to_string()
}

/// An Admin, a catalogue Client and the API started, signed in.
async fn ready() -> (harness::TestEnv, Api, String) {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    seed_client(&env, "browser", KEY).await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in(&api, "alice", "a password").await;
    (env, api, token)
}

#[tokio::test]
async fn a_merge_resolves_the_loser_to_the_survivor_with_both_image_collections() {
    let (env, api, token) = ready().await;
    let root = harness::seed_designer(&env, "Saint Laurent").await;
    let loser_designer = seed_merged_designer(&env, "Yves Saint Laurent", root).await;

    let survivor = seed_collection(
        &env,
        root,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let loser = seed_collection(
        &env,
        loser_designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let survivor_images = seed_image_collection(&env, survivor, "runway", "survivor-runway").await;
    let loser_images = seed_image_collection(&env, loser, "details", "loser-details").await;

    let response = merge_json(&api, &token, survivor, loser).await;
    let status = response.status();
    let body = response.text().await.expect("the Merge response");
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let page = get_catalogue(&api, &format!("/v1/collections/{loser}")).await;
    assert_eq!(page["id"], survivor, "the loser's id answers the survivor");
    let images: Vec<i64> = page["image_collections"]
        .as_array()
        .expect("the survivor's Image Collections")
        .iter()
        .map(|item| item["id"].as_i64().expect("an Image Collection id"))
        .collect();
    assert!(images.contains(&survivor_images));
    assert!(
        images.contains(&loser_images),
        "the loser's Image Collections join the survivor: {images:?}"
    );

    let entries = audit(&api, &token).await;
    assert_eq!(
        entries.len(),
        1,
        "one collections_merged entry: {entries:?}"
    );
    let entry = &entries[0];
    assert_eq!(entry["kind"], "collections_merged");
    let targets = entry["targets"].as_array().expect("Collection targets");
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().any(|target| {
        target["id"] == survivor
            && target["label"]
                .as_str()
                .is_some_and(|label| label.contains("survivor"))
    }));
    assert!(targets.iter().any(|target| {
        target["id"] == loser
            && target["label"]
                .as_str()
                .is_some_and(|label| label.contains("merged"))
    }));
}

#[tokio::test]
async fn every_refusal_leaves_the_catalogue_and_audit_unchanged_with_its_message() {
    let (env, api, token) = ready().await;
    let root = harness::seed_designer(&env, "House A").await;
    let other_root = harness::seed_designer(&env, "House B").await;
    let merged_designer = seed_merged_designer(&env, "House A Old", root).await;

    let survivor = seed_collection(
        &env,
        root,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let loser = seed_collection(
        &env,
        merged_designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let other_designer_collection = seed_collection(
        &env,
        other_root,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let message = assert_refused(
        merge_json(&api, &token, survivor, survivor).await,
        "merge_into_self",
    )
    .await;
    assert!(message.to_lowercase().contains("itself"), "{message}");

    let message = assert_refused(
        merge_json(&api, &token, survivor, other_designer_collection).await,
        "merge_mismatch",
    )
    .await;
    assert!(
        message.to_lowercase().contains("designer"),
        "the mismatch names the Designer: {message}"
    );

    let wrong_season = seed_collection(
        &env,
        merged_designer,
        2025,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let message = assert_refused(
        merge_json(&api, &token, survivor, wrong_season).await,
        "merge_mismatch",
    )
    .await;
    assert!(message.to_lowercase().contains("season"), "{message}");

    let wrong_category = seed_collection(
        &env,
        merged_designer,
        2026,
        "spring_summer",
        "haute_couture",
        "women",
        None,
    )
    .await;
    let message = assert_refused(
        merge_json(&api, &token, survivor, wrong_category).await,
        "merge_mismatch",
    )
    .await;
    assert!(message.to_lowercase().contains("category"), "{message}");

    let wrong_gender = seed_collection(
        &env,
        merged_designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "men",
        None,
    )
    .await;
    let message = assert_refused(
        merge_json(&api, &token, survivor, wrong_gender).await,
        "merge_mismatch",
    )
    .await;
    assert!(message.to_lowercase().contains("gender"), "{message}");

    assert_eq!(
        merge_json(&api, &token, survivor, loser).await.status(),
        StatusCode::NO_CONTENT
    );
    let message = assert_refused(
        merge_json(&api, &token, survivor, loser).await,
        "already_merged",
    )
    .await;
    assert!(
        message.to_lowercase().contains("already merged"),
        "{message}"
    );
    let message = assert_refused(
        merge_json(&api, &token, loser, survivor).await,
        "merge_cycle",
    )
    .await;
    assert!(message.to_lowercase().contains("chain"), "{message}");

    let hidden_loser_designer = seed_merged_designer(&env, "Hidden Old", root).await;
    let hidden_loser = seed_collection(
        &env,
        hidden_loser_designer,
        2024,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let hidden_survivor = seed_collection(
        &env,
        root,
        2024,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    hide_collection(&env, hidden_loser).await;
    for (survivor_side, merged_side) in [
        (hidden_survivor, hidden_loser),
        (hidden_loser, hidden_survivor),
    ] {
        let message = assert_refused(
            merge_json(&api, &token, survivor_side, merged_side).await,
            "merge_not_hidden",
        )
        .await;
        assert!(message.to_lowercase().contains("hidden"), "{message}");
    }

    let hidden_designer = harness::seed_designer(&env, "Hidden House").await;
    let under_hidden = seed_merged_designer(&env, "Under Hidden", hidden_designer).await;
    let under_collection =
        seed_collection(&env, under_hidden, 2023, "cruise", "swim", "women", None).await;
    let hidden_root_collection =
        seed_collection(&env, hidden_designer, 2023, "cruise", "swim", "women", None).await;
    hide_designer(&env, hidden_designer).await;
    let message = assert_refused(
        merge_json(&api, &token, hidden_root_collection, under_collection).await,
        "merge_not_hidden",
    )
    .await;
    assert!(message.to_lowercase().contains("hidden"), "{message}");

    // The successful Merge wrote its one entry; every refusal wrote nothing.
    let entries = audit(&api, &token).await;
    assert_eq!(
        entries.len(),
        1,
        "refusals write no audit entry: {entries:?}"
    );
    assert_eq!(entries[0]["kind"], "collections_merged");

    let still: Option<i64> =
        sqlx::query_scalar("SELECT merged_into_id FROM collection WHERE id = $1")
            .bind(loser)
            .fetch_one(&env.pool)
            .await
            .expect("read the merged Collection");
    assert_eq!(still, Some(survivor));
    let none: Option<i64> =
        sqlx::query_scalar("SELECT merged_into_id FROM collection WHERE id = $1")
            .bind(survivor)
            .fetch_one(&env.pool)
            .await
            .expect("read the survivor Collection");
    assert_eq!(none, None, "the refused Merges changed nothing");
}

#[tokio::test]
async fn the_collection_page_merges_by_hand_and_shows_a_refusal() {
    let (env, api, _token) = ready().await;
    let root = harness::seed_designer(&env, "Saint Laurent").await;
    let loser_designer = seed_merged_designer(&env, "Yves Saint Laurent", root).await;
    let current = seed_collection(
        &env,
        root,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let other = seed_collection(
        &env,
        loser_designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let page = client()
        .get(api.admin_url(&format!("/collections/{current}")))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the Collection page")
        .text()
        .await
        .expect("the page");
    let csrf = page
        .split("name=\"csrf_token\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the form's CSRF token")
        .to_string();

    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf.as_str()),
        ("other_collection_id", &other.to_string()),
        ("survivor", "other"),
    ])
    .expect("a URL-encoded Merge form");
    let response = client()
        .post(api.admin_url(&format!("/collections/{current}/merge")))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST the Merge form");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some(format!("/collections/{other}").as_str()),
        "the page shows the survivor"
    );
    let merged_into: Option<i64> =
        sqlx::query_scalar("SELECT merged_into_id FROM collection WHERE id = $1")
            .bind(current)
            .fetch_one(&env.pool)
            .await
            .expect("read the merged Collection");
    assert_eq!(merged_into, Some(other));

    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf.as_str()),
        ("other_collection_id", &current.to_string()),
        ("survivor", "current"),
    ])
    .expect("a URL-encoded Merge form");
    let response = client()
        .post(api.admin_url(&format!("/collections/{other}/merge")))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST the Merge form");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let page = response.text().await.expect("the Collection page");
    assert!(
        page.to_lowercase().contains("already merged"),
        "the page shows the refusal: {page}"
    );
}

#[tokio::test]
async fn the_admin_openapi_document_describes_the_collection_merge() {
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
    assert!(
        document["paths"]["/api/collections/merge"]["post"].is_object(),
        "the document describes POST /api/collections/merge: {}",
        document["paths"]
    );
}

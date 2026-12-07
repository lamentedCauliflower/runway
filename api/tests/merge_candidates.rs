//! The Admin Console's Merge Candidates: the similarity list, the threshold,
//! Approve with the Collection cascade, Reject that sticks, and the audit
//! entries both actions write. The HTML page and the JSON admin API call the
//! same storage.

mod harness;

use harness::{
    Api, TestEnv, create_admin, fresh_env, hide_designer, seed_collection, seed_designer,
    seed_image, seed_merged_designer,
};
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

async fn candidates(api: &Api, token: &str, query: &str) -> Vec<Value> {
    let response = client()
        .get(api.admin_url(&format!("/api/merge-candidates{query}")))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/merge-candidates");
    assert_eq!(response.status(), StatusCode::OK, "query {query}");
    let body: Value = response.json().await.expect("a JSON candidate list");
    body["items"].as_array().expect("candidate items").clone()
}

async fn approve(api: &Api, token: &str, survivor: i64, merged: i64) -> reqwest::Response {
    client()
        .post(api.admin_url("/api/merge-candidates/approve"))
        .bearer_auth(token)
        .json(&serde_json::json!({"survivor_id": survivor, "merged_id": merged}))
        .send()
        .await
        .expect("POST /api/merge-candidates/approve")
}

async fn reject(api: &Api, token: &str, designer: i64, other: i64) -> reqwest::Response {
    client()
        .post(api.admin_url("/api/merge-candidates/reject"))
        .bearer_auth(token)
        .json(&serde_json::json!({"designer_id": designer, "other_designer_id": other}))
        .send()
        .await
        .expect("POST /api/merge-candidates/reject")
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

/// The candidate naming both Designers, whichever side each is on.
fn pair(items: &[Value], a: i64, b: i64) -> Option<&Value> {
    items.iter().find(|item| {
        let designer = item["designer"]["id"].as_i64().expect("a Designer id");
        let other = item["other"]["id"].as_i64().expect("a Designer id");
        (designer == a && other == b) || (designer == b && other == a)
    })
}

async fn merged_into(env: &TestEnv, designer: i64) -> Option<i64> {
    sqlx::query_scalar("SELECT merged_into_id FROM designer WHERE id = $1")
        .bind(designer)
        .fetch_one(&env.pool)
        .await
        .expect("read the Designer's Merge pointer")
}

async fn collection_merged_into(env: &TestEnv, collection: i64) -> Option<i64> {
    sqlx::query_scalar("SELECT merged_into_id FROM collection WHERE id = $1")
        .bind(collection)
        .fetch_one(&env.pool)
        .await
        .expect("read the Collection's Merge pointer")
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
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

#[tokio::test]
async fn candidates_are_visible_surviving_designers_above_the_threshold() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    // Yves Saint Laurent's own Collection, a second one, and an Image whose
    // thumbnail the Console shows.
    let image = seed_image(&env, "Yves Saint Laurent", "ysl-ss26", "ysl-1").await;
    let yves = image.designer_id;
    seed_collection(
        &env,
        yves,
        2025,
        "fall_winter",
        "haute_couture",
        "women",
        None,
    )
    .await;
    let bytes = b"a thumbnail".to_vec();
    let thumbnail = hex(&Sha256::digest(&bytes));
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(image.image_id),
            RenditionKind::Thumbnail,
            &bytes,
            120,
            80,
            "image/jpeg",
        )
        .await
        .expect("store the thumbnail");
    let saint = seed_designer(&env, "Saint Laurent").await;
    seed_collection(
        &env,
        saint,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let merged = seed_merged_designer(&env, "Yves Saint Laurent Rive Gauche", yves).await;

    // A pair that would be a candidate, with one of them Hidden.
    let chanel = seed_designer(&env, "Chanel Couture").await;
    let hidden = seed_designer(&env, "Chanel Couture Paris").await;
    hide_designer(&env, hidden).await;

    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "a password").await;

    // The default threshold is 0.5.
    let items = candidates(&api, &token, "").await;
    let candidate = pair(&items, yves, saint).unwrap_or_else(|| {
        panic!("Yves Saint Laurent and Saint Laurent are a candidate: {items:?}")
    });
    let similarity = candidate["similarity"].as_f64().expect("a similarity");
    assert!(
        (similarity - 0.722).abs() < 0.01,
        "the similarity is the trigram similarity: {similarity}"
    );
    let yves_side = candidate["designer"]["id"]
        .as_i64()
        .and_then(|id| (id == yves).then(|| &candidate["designer"]))
        .unwrap_or_else(|| panic!("Yves Saint Laurent is one side: {candidate}"));
    assert_eq!(yves_side["name"], "Yves Saint Laurent");
    assert_eq!(yves_side["collection_count"], 2);
    assert_eq!(
        yves_side["source_names"],
        serde_json::json!(["Yves Saint Laurent"])
    );
    assert_eq!(
        yves_side["thumbnails"],
        serde_json::json!([thumbnail]),
        "the sample thumbnail is the stored one"
    );
    let saint_side = &candidate["other"];
    assert_eq!(saint_side["collection_count"], 1);
    assert!(
        items.iter().all(|item| {
            item["designer"]["id"] != hidden
                && item["other"]["id"] != hidden
                && item["designer"]["id"] != merged
                && item["other"]["id"] != merged
        }),
        "a Hidden or merged Designer never appears: {items:?}"
    );
    assert!(
        pair(&items, chanel, hidden).is_none(),
        "the Hidden Designer's pair is absent: {items:?}"
    );

    let items = candidates(&api, &token, "?threshold=0.9").await;
    assert!(
        pair(&items, yves, saint).is_none(),
        "the pair is not a candidate at 0.9: {items:?}"
    );

    // The Console's Rendition route serves the sample thumbnail.
    let response = client()
        .get(api.admin_url(&format!("/renditions/{thumbnail}")))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET the sample thumbnail");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.bytes().await.expect("the thumbnail bytes"),
        bytes.as_slice()
    );
}

#[tokio::test]
async fn approving_keeps_the_chosen_survivor_and_cascades_collections() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let yves = seed_designer(&env, "Yves Saint Laurent").await;
    let saint = seed_designer(&env, "Saint Laurent").await;
    let kept = seed_collection(
        &env,
        yves,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_collection(
        &env,
        yves,
        2025,
        "fall_winter",
        "haute_couture",
        "women",
        None,
    )
    .await;
    let cascaded = seed_collection(
        &env,
        saint,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    // A second pair, approved the other way round: the survivor is the one the
    // API names, whatever the Collection counts.
    let alpha = seed_designer(&env, "House Alpha").await;
    let alpha_two = seed_designer(&env, "House Alpha Two").await;

    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "a password").await;

    let response = approve(&api, &token, yves, saint).await;
    let status = response.status();
    assert_eq!(
        status,
        StatusCode::NO_CONTENT,
        "{}",
        response.text().await.expect("the refusal")
    );
    assert_eq!(merged_into(&env, saint).await, Some(yves));
    assert_eq!(
        collection_merged_into(&env, cascaded).await,
        Some(kept),
        "the matching Collection cascades as a manual Merge does"
    );

    let response = approve(&api, &token, alpha, alpha_two).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(merged_into(&env, alpha_two).await, Some(alpha));
    assert_eq!(merged_into(&env, alpha).await, None);

    let entries = audit(&api, &token).await;
    let approved: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["kind"] == "merge_candidate_approved")
        .collect();
    assert_eq!(
        approved.len(),
        2,
        "one merge_candidate_approved per approval: {entries:?}"
    );
    let first = approved
        .iter()
        .find(|entry| {
            entry["targets"]
                .as_array()
                .is_some_and(|targets| targets.iter().any(|target| target["id"] == saint))
        })
        .unwrap_or_else(|| panic!("the approval names Saint Laurent: {entries:?}"));
    let targets = first["targets"].as_array().expect("designer targets");
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().any(|target| {
        target["id"] == yves
            && target["label"]
                .as_str()
                .is_some_and(|label| label.contains("survivor"))
    }));
    assert!(targets.iter().any(|target| {
        target["id"] == saint
            && target["label"]
                .as_str()
                .is_some_and(|label| label.contains("merged"))
    }));
    assert_eq!(
        entries
            .iter()
            .filter(|entry| entry["kind"] == "collections_merged")
            .count(),
        1,
        "one collections_merged entry for the cascaded Collection: {entries:?}"
    );
}

#[tokio::test]
async fn a_rejected_pair_never_comes_back_in_either_order() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let yves = seed_designer(&env, "Yves Saint Laurent").await;
    let saint = seed_designer(&env, "Saint Laurent").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "a password").await;
    assert!(pair(&candidates(&api, &token, "").await, yves, saint).is_some());

    let response = reject(&api, &token, yves, saint).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(
        pair(&candidates(&api, &token, "").await, yves, saint).is_none(),
        "a rejected pair is never suggested again"
    );

    // The same pair the other way round is not an error, and writes no second
    // rejection.
    let response = reject(&api, &token, saint, yves).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(pair(&candidates(&api, &token, "").await, yves, saint).is_none());

    let entries = audit(&api, &token).await;
    let rejected: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["kind"] == "merge_candidate_rejected")
        .collect();
    assert_eq!(
        rejected.len(),
        1,
        "the unordered pair is rejected once: {entries:?}"
    );
    let targets = rejected[0]["targets"].as_array().expect("designer targets");
    let ids: Vec<i64> = targets
        .iter()
        .map(|target| target["id"].as_i64().expect("a Designer id"))
        .collect();
    assert!(ids.contains(&yves) && ids.contains(&saint));
    assert!(targets.iter().all(|target| {
        target["label"]
            .as_str()
            .is_some_and(|label| label.contains("subject"))
    }));
}

#[tokio::test]
async fn the_page_shows_the_pairs_and_its_default_survivor_is_the_larger() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let yves = seed_designer(&env, "Yves Saint Laurent").await;
    let saint = seed_designer(&env, "Saint Laurent").await;
    seed_collection(
        &env,
        yves,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_collection(
        &env,
        yves,
        2025,
        "fall_winter",
        "haute_couture",
        "women",
        None,
    )
    .await;
    seed_collection(
        &env,
        saint,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let alpha = seed_designer(&env, "House Alpha").await;
    let alpha_two = seed_designer(&env, "House Alpha Two").await;

    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let page = client()
        .get(api.admin_url("/merge-candidates"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /merge-candidates")
        .text()
        .await
        .expect("the page");
    assert!(page.contains("Yves Saint Laurent"), "{page}");
    assert!(page.contains("Saint Laurent"), "{page}");
    assert!(
        page.contains(&format!("value=\"{yves}\" checked")),
        "the Designer with more Collections is the default survivor: {page}"
    );
    assert!(
        !page.contains(&format!("value=\"{saint}\" checked")),
        "the smaller side is not the default: {page}"
    );
    let csrf = csrf_token(&page);

    let high = client()
        .get(api.admin_url("/merge-candidates?threshold=0.9"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /merge-candidates at 0.9")
        .text()
        .await
        .expect("the page");
    assert!(
        !high.contains("Yves Saint Laurent"),
        "0.9 hides the pair: {high}"
    );

    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf.as_str()),
        ("designer_id", &yves.to_string()),
        ("other_designer_id", &saint.to_string()),
        ("survivor_id", &yves.to_string()),
    ])
    .expect("a URL-encoded Approve form");
    let response = client()
        .post(api.admin_url("/merge-candidates/approve"))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /merge-candidates/approve");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some(format!("/designers/{yves}").as_str())
    );
    assert_eq!(merged_into(&env, saint).await, Some(yves));

    // Reject the second pair from the page, and it is gone.
    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf.as_str()),
        ("designer_id", &alpha.to_string()),
        ("other_designer_id", &alpha_two.to_string()),
    ])
    .expect("a URL-encoded Reject form");
    let response = client()
        .post(api.admin_url("/merge-candidates/reject"))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /merge-candidates/reject");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        response
            .headers()
            .get("location")
            .and_then(|value| value.to_str().ok()),
        Some("/merge-candidates")
    );
    let page = client()
        .get(api.admin_url("/merge-candidates"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /merge-candidates again")
        .text()
        .await
        .expect("the page");
    assert!(
        !page.contains("House Alpha Two"),
        "the rejected pair is gone: {page}"
    );
}

#[tokio::test]
async fn the_admin_openapi_document_describes_the_candidates() {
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
    for (path, method) in [
        ("/api/merge-candidates", "get"),
        ("/api/merge-candidates/approve", "post"),
        ("/api/merge-candidates/reject", "post"),
    ] {
        assert!(
            document["paths"][path][method].is_object(),
            "the document describes {method} {path}: {}",
            document["paths"]
        );
    }
}

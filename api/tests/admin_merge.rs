//! The Admin Console's manual Designer Merge: the Collection cascade, the
//! Catalogue API resolving both ids afterwards, every refusal, and the audit
//! entries the Merge writes in its one transaction.

mod harness;

use harness::{
    Api, create_admin, fresh_env, hide_designer, seed_client, seed_collection, seed_designer,
    seed_hidden_designer, seed_merged_designer,
};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

const KEY: &str = "runway-merge-key";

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
        .post(api.admin_url("/api/designers/merge"))
        .bearer_auth(token)
        .json(&serde_json::json!({"survivor_id": survivor, "merged_id": merged}))
        .send()
        .await
        .expect("POST /api/designers/merge")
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

#[tokio::test]
async fn a_merge_cascades_matching_collections_and_every_id_resolves_to_the_survivor() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    seed_client(&env, "browser", KEY).await;
    let survivor = seed_designer(&env, "Saint Laurent").await;
    let loser = seed_designer(&env, "Yves Saint Laurent").await;
    let survivor_collection = seed_collection(
        &env,
        survivor,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let cascaded = seed_collection(
        &env,
        loser,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let kept = seed_collection(
        &env,
        loser,
        2025,
        "fall_winter",
        "haute_couture",
        "women",
        None,
    )
    .await;
    let earlier_survivor = seed_merged_designer(&env, "Earlier Survivor", survivor).await;
    let earlier_survivor_collection =
        seed_collection(&env, earlier_survivor, 2024, "cruise", "swim", "men", None).await;
    let earlier_survivor_second = seed_collection(
        &env,
        earlier_survivor,
        2023,
        "prefall",
        "bridal",
        "women",
        None,
    )
    .await;
    let earlier_loser = seed_merged_designer(&env, "Earlier Loser", loser).await;
    let earlier_loser_collection =
        seed_collection(&env, earlier_loser, 2024, "cruise", "swim", "men", None).await;
    let loser_third = seed_collection(&env, loser, 2023, "prefall", "bridal", "women", None).await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in(&api, "alice", "a password").await;

    let response = merge_json(&api, &token, survivor, loser).await;
    let status = response.status();
    let body = response.text().await.expect("the Merge response");
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");

    let loser_page = get_catalogue(&api, &format!("/v1/designers/{loser}")).await;
    assert_eq!(
        loser_page["id"], survivor,
        "the loser's id answers the survivor"
    );
    assert_eq!(loser_page["name"], "Saint Laurent");
    let ids: Vec<i64> = loser_page["collections"]
        .as_array()
        .expect("the survivor's Collections")
        .iter()
        .map(|item| item["id"].as_i64().expect("a Collection id"))
        .collect();
    assert!(ids.contains(&survivor_collection));
    assert!(
        ids.contains(&kept),
        "the loser's other Collection stays with it"
    );
    assert!(
        !ids.contains(&cascaded),
        "the matching Collection was merged"
    );

    let old = get_catalogue(&api, &format!("/v1/collections/{cascaded}")).await;
    assert_eq!(
        old["id"], survivor_collection,
        "the old Collection id resolves"
    );
    let old = get_catalogue(&api, &format!("/v1/collections/{earlier_loser_collection}")).await;
    assert_eq!(
        old["id"], earlier_survivor_collection,
        "a Collection of a Designer already merged into the loser cascades"
    );
    let old = get_catalogue(&api, &format!("/v1/collections/{loser_third}")).await;
    assert_eq!(
        old["id"], earlier_survivor_second,
        "a Collection of a Designer already merged into the survivor is matched"
    );

    let entries = audit(&api, &token).await;
    assert_eq!(
        entries.len(),
        4,
        "one Designer Merge and three cascaded Collection Merges: {entries:?}"
    );
    let designers = entries
        .iter()
        .find(|entry| entry["kind"] == "designers_merged")
        .unwrap_or_else(|| panic!("designers_merged in {entries:?}"));
    let targets = designers["targets"].as_array().expect("designer targets");
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().any(|target| {
        target["id"] == survivor
            && target["label"]
                .as_str()
                .is_some_and(|l| l.contains("survivor"))
    }));
    assert!(targets.iter().any(|target| {
        target["id"] == loser
            && target["label"]
                .as_str()
                .is_some_and(|l| l.contains("merged"))
    }));

    let collections: Vec<&Value> = entries
        .iter()
        .filter(|entry| entry["kind"] == "collections_merged")
        .collect();
    assert_eq!(
        collections.len(),
        3,
        "one collections_merged entry per cascaded Collection: {entries:?}"
    );
    let targets: Vec<i64> = collections
        .iter()
        .flat_map(|entry| {
            entry["targets"]
                .as_array()
                .expect("Collection targets")
                .iter()
                .map(|target| target["id"].as_i64().expect("a Collection id"))
        })
        .collect();
    for id in [
        survivor_collection,
        cascaded,
        earlier_survivor_collection,
        earlier_loser_collection,
        earlier_survivor_second,
        loser_third,
    ] {
        assert!(
            targets.contains(&id),
            "audit names Collection {id}: {entries:?}"
        );
    }
}

#[tokio::test]
async fn every_refusal_leaves_the_catalogue_and_audit_unchanged_with_its_message() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let a = seed_designer(&env, "House A").await;
    let b = seed_designer(&env, "House B").await;
    let hidden = seed_hidden_designer(&env, "Hidden House").await;
    let already_survivor = seed_designer(&env, "Existing Survivor").await;
    let already_merged = seed_merged_designer(&env, "Already Merged", already_survivor).await;
    let cycle_loser = seed_designer(&env, "Cycle Loser").await;
    let cycle_child = seed_merged_designer(&env, "Cycle Child", cycle_loser).await;
    let under_survivor = seed_designer(&env, "Under Survivor").await;
    let under = seed_merged_designer(&env, "Under Hidden", under_survivor).await;
    hide_designer(&env, under_survivor).await;

    let api = Api::start(&env, &[]).await;
    let token = sign_in(&api, "alice", "a password").await;

    let message = assert_refused(merge_json(&api, &token, a, a).await, "merge_into_self").await;
    assert!(message.to_lowercase().contains("itself"), "{message}");

    let message = assert_refused(
        merge_json(&api, &token, already_survivor, already_merged).await,
        "already_merged",
    )
    .await;
    assert!(
        message.to_lowercase().contains("already merged"),
        "{message}"
    );

    let message = assert_refused(
        merge_json(&api, &token, cycle_child, cycle_loser).await,
        "merge_cycle",
    )
    .await;
    assert!(message.to_lowercase().contains("chain"), "{message}");

    for (survivor, merged) in [(a, hidden), (hidden, b)] {
        let message = assert_refused(
            merge_json(&api, &token, survivor, merged).await,
            "merge_not_hidden",
        )
        .await;
        assert!(message.to_lowercase().contains("hidden"), "{message}");
    }
    let message =
        assert_refused(merge_json(&api, &token, under, b).await, "merge_not_hidden").await;
    assert!(message.to_lowercase().contains("hidden"), "{message}");

    let entries = audit(&api, &token).await;
    assert!(
        entries.is_empty(),
        "a refusal writes no audit entry: {entries:?}"
    );
    let still_merged: Option<i64> =
        sqlx::query_scalar("SELECT merged_into_id FROM designer WHERE id = $1")
            .bind(already_merged)
            .fetch_one(&env.pool)
            .await
            .expect("read the already-merged Designer");
    assert_eq!(still_merged, Some(already_survivor));
    let none: Option<i64> = sqlx::query_scalar("SELECT merged_into_id FROM designer WHERE id = $1")
        .bind(a)
        .fetch_one(&env.pool)
        .await
        .expect("read the first Designer");
    assert_eq!(none, None, "the refused Merge changed nothing");

    let cookie = sign_in_cookie(&api, "alice", "a password").await;
    let csrf = client()
        .get(api.admin_url(&format!("/designers/{a}")))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the Designer page")
        .text()
        .await
        .expect("the page");
    let csrf = csrf
        .split("name=\"csrf_token\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the form's CSRF token");
    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf),
        ("other_designer_id", &hidden.to_string()),
        ("survivor", "current"),
    ])
    .expect("a URL-encoded Merge form");
    let response = client()
        .post(api.admin_url(&format!("/designers/{a}/merge")))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST the Merge form");
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let page = response.text().await.expect("the Designer page");
    assert!(
        page.to_lowercase().contains("hidden"),
        "the page shows the refusal: {page}"
    );
}

/// The CSRF token a Designer page's Merge form carries.
async fn designer_page_csrf(api: &Api, cookie: &str, designer: i64) -> String {
    let page = client()
        .get(api.admin_url(&format!("/designers/{designer}")))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET the Designer page")
        .text()
        .await
        .expect("the page");
    page.split("name=\"csrf_token\" value=\"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("the form's CSRF token")
        .to_string()
}

#[tokio::test]
async fn the_designer_page_merges_by_hand_and_chooses_the_survivor() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let current = seed_designer(&env, "Current House").await;
    let other = seed_designer(&env, "Other House").await;
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;
    let csrf = designer_page_csrf(&api, &cookie, current).await;

    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf.as_str()),
        ("other_designer_id", &other.to_string()),
        ("survivor", "other"),
    ])
    .expect("a URL-encoded Merge form");
    let response = client()
        .post(api.admin_url(&format!("/designers/{current}/merge")))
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
        Some(format!("/designers/{other}").as_str()),
        "the page shows the survivor"
    );

    let merged_into: Option<i64> =
        sqlx::query_scalar("SELECT merged_into_id FROM designer WHERE id = $1")
            .bind(current)
            .fetch_one(&env.pool)
            .await
            .expect("read the merged Designer");
    assert_eq!(merged_into, Some(other));
}

#[tokio::test]
async fn the_admin_openapi_document_describes_the_merge() {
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
        document["paths"]["/api/designers/merge"]["post"].is_object(),
        "the document describes POST /api/designers/merge: {}",
        document["paths"]
    );
}

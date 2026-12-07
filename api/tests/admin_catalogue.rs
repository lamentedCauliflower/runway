//! The Admin Console's catalogue browse: a typo-tolerant Designer search,
//! walking Designer to Image through the HTML pages and the JSON admin API,
//! Hidden and merged records marked with their reason, paging, and the
//! Console's own Rendition route.

mod harness;

use harness::{
    Api, SeededImage, TestEnv, create_admin, fresh_env, hide_designer, hide_image, seed_collection,
    seed_designer, seed_image, seed_image_at, seed_merged_designer,
};
use reqwest::StatusCode;
use reqwest::header::{CACHE_CONTROL, CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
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

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn store_both(env: &TestEnv, image: &SeededImage, label: &str) {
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

async fn json(api: &Api, token: &str, path: &str) -> Value {
    let response = client()
        .get(api.admin_url(path))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET the JSON admin API");
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    response.json().await.expect("a JSON body")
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

#[tokio::test]
async fn a_misspelt_designer_search_walks_to_an_image_and_its_thumbnail() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Balenciaga", "balenciaga-look", "balenciaga-image").await;
    store_both(&env, &image, "balenciaga").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in(&api, "alice", "a password").await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let page = json(&api, &token, "/api/designers?q=balenciag").await;
    let found = page["items"]
        .as_array()
        .expect("a list of Designers")
        .iter()
        .find(|item| item["id"] == image.designer_id)
        .unwrap_or_else(|| panic!("the misspelt search finds the Designer: {page}"));
    assert_eq!(found["name"], "Balenciaga");

    let designer = json(
        &api,
        &token,
        &format!("/api/designers/{}", image.designer_id),
    )
    .await;
    let collections = designer["collections"]
        .as_array()
        .expect("the Designer's Collections");
    assert!(
        collections
            .iter()
            .any(|item| item["id"] == image.collection_id),
        "the Designer page lists its Collection: {designer}"
    );

    let collection = json(
        &api,
        &token,
        &format!("/api/collections/{}", image.collection_id),
    )
    .await;
    let image_collections = collection["image_collections"]
        .as_array()
        .expect("the Collection's Image Collections");
    assert!(
        image_collections
            .iter()
            .any(|item| item["id"] == image.image_collection_id),
        "the Collection page lists its Image Collection: {collection}"
    );

    let image_collection = json(
        &api,
        &token,
        &format!("/api/image-collections/{}", image.image_collection_id),
    )
    .await;
    let images = image_collection["images"]
        .as_array()
        .expect("the Image Collection's Images");
    assert!(
        images.iter().any(|item| item["id"] == image.image_id),
        "the Image Collection page lists its Image: {image_collection}"
    );

    let image_detail = json(&api, &token, &format!("/api/images/{}", image.image_id)).await;
    let thumbnail = image_detail["image"]["thumbnail"]["sha256"]
        .as_str()
        .expect("the thumbnail's sha256");
    let full = image_detail["image"]["full"]["sha256"]
        .as_str()
        .expect("the full Rendition's sha256");
    assert_eq!(image_detail["image"]["position"], 0);
    assert_eq!(image_detail["image"]["listed"], true);

    let thumbnail_response = client()
        .get(api.admin_url(&format!("/renditions/{thumbnail}")))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the thumbnail from the Console");
    assert_eq!(thumbnail_response.status(), StatusCode::OK);
    assert_eq!(thumbnail_response.headers()[CONTENT_TYPE], "image/jpeg");
    assert_eq!(thumbnail_response.headers()[CACHE_CONTROL], "private");
    assert_eq!(
        thumbnail_response
            .bytes()
            .await
            .expect("the thumbnail bytes")
            .as_ref(),
        bytes("balenciaga thumbnail").as_slice()
    );

    let full_response = client()
        .get(api.admin_url(&format!("/renditions/{full}")))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the full Rendition from the Console");
    assert_eq!(full_response.status(), StatusCode::OK);

    let home = html(&api, &cookie, "/").await;
    assert!(
        home.contains("href=\"/designers\""),
        "the home page links to the catalogue: {home}"
    );
    let designers_html = html(&api, &cookie, "/designers?q=balenciag").await;
    assert!(designers_html.contains("Balenciaga"));
    let designer_html = html(&api, &cookie, &format!("/designers/{}", image.designer_id)).await;
    assert!(designer_html.contains("Spring / Summer 2026"));
    let collection_html = html(
        &api,
        &cookie,
        &format!("/collections/{}", image.collection_id),
    )
    .await;
    assert!(collection_html.contains("runway"));
    let image_collection_html = html(
        &api,
        &cookie,
        &format!("/image-collections/{}", image.image_collection_id),
    )
    .await;
    assert!(
        image_collection_html.contains(&format!("/renditions/{thumbnail}")),
        "the Image Collection page loads its thumbnails from the Console: {image_collection_html}"
    );
    let image_html = html(&api, &cookie, &format!("/images/{}", image.image_id)).await;
    assert!(image_html.contains(&format!("/renditions/{full}")));
}

#[tokio::test]
async fn hidden_and_merged_records_are_listed_and_marked_with_the_hidden_reason() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let survivor = seed_designer(&env, "Maison Survivor").await;
    let merged = seed_merged_designer(&env, "Maison Merged", survivor).await;
    let hidden = seed_designer(&env, "Maison Hidden").await;
    let collection = seed_collection(
        &env,
        hidden,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image = seed_image(
        &env,
        "Maison Also Hidden",
        "also-hidden-look",
        "also-hidden-image",
    )
    .await;
    seed_collection(&env, hidden, 2025, "fall_winter", "swim", "women", None).await;
    store_both(&env, &image, "also-hidden").await;

    hide_designer(&env, hidden).await;
    sqlx::query(
        "INSERT INTO designer_hidden_reason (designer_id, reason)
         VALUES ($1, 'takedown request')",
    )
    .bind(hidden)
    .execute(&env.pool)
    .await
    .expect("record the hide reason");
    hide_image(&env, image.image_id).await;
    sqlx::query(
        "INSERT INTO image_hidden_reason (image_id, reason)
         VALUES ($1, 'duplicate photograph')",
    )
    .bind(image.image_id)
    .execute(&env.pool)
    .await
    .expect("record the Image's hide reason");
    let api = Api::start(&env, &[]).await;
    let token = sign_in(&api, "alice", "a password").await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let page = json(&api, &token, "/api/designers?page_size=100").await;
    let items = page["items"].as_array().expect("a list of Designers");
    let merged_item = items
        .iter()
        .find(|item| item["id"] == merged)
        .unwrap_or_else(|| panic!("the merged Designer is listed: {page}"));
    assert_eq!(merged_item["merged_into"], survivor);
    let hidden_item = items
        .iter()
        .find(|item| item["id"] == hidden)
        .unwrap_or_else(|| panic!("the Hidden Designer is listed: {page}"));
    assert_eq!(hidden_item["hidden"]["hidden"], true);
    assert_eq!(hidden_item["hidden"]["hidden_by"], "tester");
    assert_eq!(hidden_item["hidden"]["reason"], "takedown request");

    let collection_detail = json(&api, &token, &format!("/api/collections/{collection}")).await;
    assert_eq!(collection_detail["collection"]["hidden"]["hidden"], true);
    assert_eq!(
        collection_detail["collection"]["hidden"]["reason"],
        "takedown request"
    );

    let images = json(
        &api,
        &token,
        &format!("/api/image-collections/{}", image.image_collection_id),
    )
    .await;
    let image_item = images["images"]
        .as_array()
        .expect("the Image Collection's Images")
        .iter()
        .find(|item| item["id"] == image.image_id)
        .unwrap_or_else(|| panic!("the Hidden Image is listed: {images}"));
    assert_eq!(image_item["hidden"]["hidden"], true);
    assert_eq!(image_item["hidden"]["reason"], "duplicate photograph");

    let designers_html = html(&api, &cookie, "/designers?page_size=100").await;
    assert!(designers_html.contains("Maison Merged"));
    assert!(designers_html.contains("takedown request"));
    let image_html = html(&api, &cookie, &format!("/images/{}", image.image_id)).await;
    assert!(image_html.contains("duplicate photograph"));
}

#[tokio::test]
async fn the_console_rendition_route_needs_a_session_and_serves_a_hidden_object_privately() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Prada", "prada-look", "prada-image").await;
    store_both(&env, &image, "prada").await;
    hide_image(&env, image.image_id).await;
    let thumbnail = hex(&Sha256::digest(bytes("prada thumbnail")));
    let api = Api::start(&env, &[]).await;

    let anonymous = client()
        .get(api.admin_url(&format!("/renditions/{thumbnail}")))
        .send()
        .await
        .expect("GET a Rendition with no session");
    assert_eq!(anonymous.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        anonymous
            .headers()
            .get(LOCATION)
            .and_then(|l| l.to_str().ok()),
        Some("/sign-in")
    );

    let cookie = sign_in_cookie(&api, "alice", "a password").await;
    let served = client()
        .get(api.admin_url(&format!("/renditions/{thumbnail}")))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET a Hidden Image's Rendition as an Admin");
    assert_eq!(served.status(), StatusCode::OK);
    assert_eq!(served.headers()[CACHE_CONTROL], "private");
    assert_eq!(
        served.bytes().await.expect("the hidden thumbnail").as_ref(),
        bytes("prada thumbnail").as_slice()
    );

    let unknown = client()
        .get(api.admin_url(&format!("/renditions/{}", "00".repeat(32))))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET an unknown object");
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn every_list_pages_without_repeating_or_skipping_a_record() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "a password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Chanel", "chanel-look", "chanel-image-0").await;
    store_both(&env, &image, "chanel-0").await;
    seed_designer(&env, "Dior").await;
    let mut image_ids = vec![image.image_id];
    for position in 1..5 {
        let id = seed_image_at(
            &env,
            image.image_collection_id,
            &format!("chanel-image-{position}"),
            position,
            true,
        )
        .await;
        let seeded = SeededImage {
            designer_id: image.designer_id,
            collection_id: image.collection_id,
            image_collection_id: image.image_collection_id,
            image_id: id,
        };
        store_both(&env, &seeded, &format!("chanel-{position}")).await;
        image_ids.push(id);
    }
    let api = Api::start(&env, &[]).await;
    let token = sign_in(&api, "alice", "a password").await;

    let mut seen = Vec::new();
    let mut path = format!(
        "/api/image-collections/{}?page_size=2",
        image.image_collection_id
    );
    for _ in 0..10 {
        let page = json(&api, &token, &path).await;
        for item in page["images"].as_array().expect("an Images page") {
            seen.push(item["id"].as_i64().expect("an Image id"));
        }
        match page["next_cursor"].as_str() {
            Some(cursor) => {
                path = format!(
                    "/api/image-collections/{}?page_size=2&cursor={cursor}",
                    image.image_collection_id
                );
            }
            None => break,
        }
    }
    assert_eq!(
        seen, image_ids,
        "every Image exactly once, in position order"
    );

    let first = json(&api, &token, "/api/designers?page_size=1").await;
    assert!(
        first["next_cursor"].is_string(),
        "a page that is not the last has a next cursor: {first}"
    );
}

#[tokio::test]
async fn the_admin_openapi_document_describes_the_catalogue_reads() {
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
        "/api/designers",
        "/api/designers/{id}",
        "/api/collections/{id}",
        "/api/image-collections/{id}",
        "/api/images/{id}",
    ] {
        assert!(
            document["paths"][path]["get"].is_object(),
            "the document describes GET {path}: {}",
            document["paths"]
        );
    }
}

//! The Admin Console's Find box: a Rendition URL or sha256 lists the Images
//! that use the object, a Catalogue API URL or a kind and an id opens the
//! record's page, and the JSON lookup answers the same records.

mod harness;

use harness::{
    Api, SeededImage, TestEnv, create_admin, error_code, fresh_env, hide_designer, hide_image,
    seed_client, seed_designer, seed_image, seed_image_at,
};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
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

async fn store_thumbnail(env: &TestEnv, image: &SeededImage, label: &str) {
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(image.image_id),
            RenditionKind::Thumbnail,
            &bytes(label),
            512,
            341,
            "image/jpeg",
        )
        .await
        .expect("store the thumbnail Rendition");
}

async fn store_shared_full(env: &TestEnv, image: &SeededImage, label: &str) -> String {
    let full = bytes(label);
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
    hex(&Sha256::digest(&full))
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

fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

fn find_url(api: &Api, path: &str, query: &str) -> String {
    api.admin_url(&format!(
        "{path}?{}",
        serde_urlencoded::to_string([("q", query)]).expect("a URL-encoded Find query")
    ))
}

async fn find(api: &Api, cookie: &str, query: &str) -> reqwest::Response {
    client()
        .get(find_url(api, "/find", query))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET /find")
}

async fn find_json(api: &Api, token: &str, query: &str) -> Value {
    let response = client()
        .get(find_url(api, "/api/find", query))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/find");
    assert_eq!(response.status(), StatusCode::OK, "GET /api/find?q={query}");
    response.json().await.expect("a JSON Find result")
}

async fn hide_from_its_image_page(api: &Api, cookie: &str, image_id: i64) {
    let page = client()
        .get(api.admin_url(&format!("/images/{image_id}")))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET the Image page");
    assert_eq!(page.status(), StatusCode::OK);
    let page = page.text().await.expect("the Image page");
    let body = serde_urlencoded::to_string([
        ("csrf_token", csrf_token(&page)),
        ("reason", "takedown request".to_string()),
    ])
    .expect("a URL-encoded Hide form");
    let hidden = client()
        .post(api.admin_url(&format!("/images/{image_id}/hide")))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST the Image's Hide form");
    assert_eq!(hidden.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn a_rendition_url_lists_every_image_with_the_object_and_hiding_them_withdraws_it() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    seed_client(&env, "frontend", "frontend-key").await;
    let first = seed_image(&env, "Balenciaga", "balenciaga-look", "balenciaga-image").await;
    let second = seed_image(&env, "Prada", "prada-look", "prada-image").await;
    store_thumbnail(&env, &first, "first thumbnail").await;
    store_thumbnail(&env, &second, "second thumbnail").await;
    let shared = store_shared_full(&env, &first, "the shared full image").await;
    assert_eq!(
        store_shared_full(&env, &second, "the shared full image").await,
        shared
    );
    let first_thumbnail = hex(&Sha256::digest(bytes("first thumbnail")));
    let second_thumbnail = hex(&Sha256::digest(bytes("second thumbnail")));
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;
    let token = sign_in_token(&api, "alice", "alice password").await;

    let response = find(
        &api,
        &cookie,
        &format!("{}/v1/renditions/{shared}", api.base_url),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = response.text().await.expect("the Find page");
    assert!(
        page.contains(&format!("href=\"/images/{}\"", first.image_id))
            && page.contains(&format!("href=\"/images/{}\"", second.image_id)),
        "Find lists both Images with the object: {page}"
    );
    assert!(
        page.contains(&format!("/renditions/{first_thumbnail}"))
            && page.contains(&format!("/renditions/{second_thumbnail}")),
        "each Image links its thumbnail: {page}"
    );
    for id in [first.image_id, second.image_id] {
        assert_eq!(
            page.matches(&format!("href=\"/images/{id}\"")).count(),
            1,
            "each Image is one link: {page}"
        );
    }

    let result = find_json(&api, &token, &shared).await;
    assert_eq!(result["sha256"], shared.as_str());
    let ids: Vec<i64> = result["images"]
        .as_array()
        .expect("the Images with the object")
        .iter()
        .map(|image| image["id"].as_i64().expect("an Image id"))
        .collect();
    assert!(ids.contains(&first.image_id) && ids.contains(&second.image_id));

    let rendition_url = api.url(&format!("/v1/renditions/{shared}"));
    hide_from_its_image_page(&api, &cookie, first.image_id).await;
    assert_eq!(
        client()
            .get(&rendition_url)
            .send()
            .await
            .expect("GET the shared Rendition")
            .status(),
        StatusCode::OK,
        "the second visible Image still shares the object"
    );
    hide_from_its_image_page(&api, &cookie, second.image_id).await;
    assert_eq!(
        client()
            .get(&rendition_url)
            .send()
            .await
            .expect("GET the withdrawn Rendition")
            .status(),
        StatusCode::NOT_FOUND,
        "hiding every Image with the object withdraws its URL"
    );
}

#[tokio::test]
async fn every_catalogue_url_and_kind_opens_a_hidden_or_merged_record_page() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Balenciaga", "balenciaga-look", "balenciaga-image").await;
    let merged = harness::seed_merged_designer(&env, "Balenciaga Paris", image.designer_id).await;
    let hidden_designer = seed_designer(&env, "Hidden House").await;
    hide_designer(&env, hidden_designer).await;
    hide_image(&env, image.image_id).await;
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;

    let cases = [
        (
            format!("{}/v1/designers/{}", api.base_url, image.designer_id),
            format!("/designers/{}", image.designer_id),
        ),
        (
            format!("{}/v1/collections/{}", api.base_url, image.collection_id),
            format!("/collections/{}", image.collection_id),
        ),
        (
            format!(
                "{}/v1/image-collections/{}/images",
                api.base_url, image.image_collection_id
            ),
            format!("/image-collections/{}", image.image_collection_id),
        ),
        (
            format!("{}/v1/images/{}", api.base_url, image.image_id),
            format!("/images/{}", image.image_id),
        ),
        (
            format!("/v1/designers/{merged}"),
            format!("/designers/{merged}"),
        ),
        (
            format!("/v1/designers/{hidden_designer}"),
            format!("/designers/{hidden_designer}"),
        ),
        (
            format!("designer {}", image.designer_id),
            format!("/designers/{}", image.designer_id),
        ),
        (
            format!("collection {}", image.collection_id),
            format!("/collections/{}", image.collection_id),
        ),
        (
            format!("image-collection {}", image.image_collection_id),
            format!("/image-collections/{}", image.image_collection_id),
        ),
        (
            format!("image {}", image.image_id),
            format!("/images/{}", image.image_id),
        ),
        (
            format!("images/{}", image.image_id),
            format!("/images/{}", image.image_id),
        ),
    ];
    for (query, expected) in cases {
        let response = find(&api, &cookie, &query).await;
        assert_eq!(
            response.status(),
            StatusCode::SEE_OTHER,
            "Find {query:?} opens a record"
        );
        assert_eq!(
            response
                .headers()
                .get(LOCATION)
                .and_then(|location| location.to_str().ok()),
            Some(expected.as_str()),
            "Find {query:?}"
        );
    }

    let home = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET the home page");
    assert_eq!(home.status(), StatusCode::OK);
    let home = home.text().await.expect("the home page");
    assert!(
        home.contains("action=\"/find\""),
        "every page's navigation has the Find box: {home}"
    );
    assert_eq!(
        home.matches("href=\"/designers\"").count(),
        1,
        "the base navigation does not repeat the page's own links: {home}"
    );
}

#[tokio::test]
async fn an_unknown_id_an_unknown_sha256_and_unparsable_input_say_so() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;
    let token = sign_in_token(&api, "alice", "alice password").await;

    let unknown_sha = "0".repeat(64);
    let cases = [
        ("/v1/images/999999".to_string(), "No image has id 999999"),
        (
            "/v1/designers/not-an-id".to_string(),
            "does not name a record",
        ),
        (
            format!("/v1/renditions/{unknown_sha}"),
            "No Rendition has that sha256",
        ),
        (
            format!("/v1/renditions/{}", "z".repeat(64)),
            "does not name a record",
        ),
        ("what is this".to_string(), "does not name a record"),
        ("12345".to_string(), "Say which kind"),
    ];
    for (query, message) in cases {
        let response = find(&api, &cookie, &query).await;
        assert!(
            response.status() == StatusCode::BAD_REQUEST
                || response.status() == StatusCode::NOT_FOUND,
            "Find {query:?} says the lookup failed: {}",
            response.status()
        );
        let page = response.text().await.expect("the Find page");
        assert!(
            page.contains(message),
            "Find {query:?} says {message:?}: {page}"
        );
        assert!(
            page.contains("action=\"/find\""),
            "the message is on the Find page: {page}"
        );

        let response = client()
            .get(find_url(&api, "/api/find", &query))
            .bearer_auth(&token)
            .send()
            .await
            .expect("GET /api/find");
        let code = error_code(response).await;
        assert!(
            code == "not_found" || code == "invalid_query",
            "the JSON lookup has a stable code: {code}"
        );
    }
}

#[tokio::test]
async fn the_json_lookup_returns_the_record_and_is_in_the_admin_openapi_document() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let image = seed_image(&env, "Chanel", "chanel-look", "chanel-image").await;
    store_thumbnail(&env, &image, "chanel thumbnail").await;
    let full = store_shared_full(&env, &image, "chanel full").await;
    let api = Api::start(&env, &[]).await;
    let token = sign_in_token(&api, "alice", "alice password").await;

    let by_url = find_json(
        &api,
        &token,
        &format!("{}/v1/images/{}", api.base_url, image.image_id),
    )
    .await;
    assert_eq!(by_url["record"]["kind"], "image");
    assert_eq!(by_url["record"]["id"], image.image_id);
    assert_eq!(
        by_url["record"]["path"],
        format!("/images/{}", image.image_id)
    );

    let by_sha = find_json(&api, &token, &full).await;
    assert_eq!(by_sha["record"], Value::Null);
    assert_eq!(by_sha["sha256"], full.as_str());
    assert_eq!(by_sha["images"][0]["id"], image.image_id);

    let document = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json");
    assert_eq!(document.status(), StatusCode::OK);
    let document: Value = document.json().await.expect("the OpenAPI document");
    assert!(
        document["paths"]["/api/find"]["get"].is_object(),
        "the JSON lookup is documented: {document}"
    );
}

#[tokio::test]
async fn an_unlisted_image_with_the_object_is_listed() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let listed = seed_image(&env, "Balenciaga", "balenciaga-look", "balenciaga-image").await;
    let unlisted =
        seed_image_at(&env, listed.image_collection_id, "unlisted-image", 9, false).await;
    let shared = store_shared_full(&env, &listed, "the shared full image").await;
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(unlisted),
            RenditionKind::Full,
            &bytes("the shared full image"),
            1200,
            800,
            "image/jpeg",
        )
        .await
        .expect("store the unlisted Image's full Rendition");
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_cookie(&api, "alice", "alice password").await;

    let response = find(&api, &cookie, &format!("/v1/renditions/{shared}")).await;
    assert_eq!(response.status(), StatusCode::OK);
    let page = response.text().await.expect("the Find page");
    assert!(
        page.contains(&format!("href=\"/images/{unlisted}\"")),
        "an unlisted Image with the object is listed too: {page}"
    );
}

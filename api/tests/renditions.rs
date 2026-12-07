//! `GET /v1/renditions/{sha256}`: the stored bytes without an API key, their
//! Content-Type, immutable caching and ETag, 304 on a matching If-None-Match,
//! and 404 for an object no visible Image uses, an unknown digest or a
//! malformed one.

mod harness;

use harness::{
    Api, TestEnv, error_code, fresh_env, hide_collection, hide_designer, hide_image,
    hide_image_collection, seed_image,
};
use reqwest::StatusCode;
use reqwest::header;
use runway_storage::RenditionKind;
use serde_json::Value;
use sha2::{Digest, Sha256};

const CONTENT_TYPE: &str = "image/jpeg";

fn bytes(label: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
    bytes.extend_from_slice(format!(" {label} jpeg bytes").as_bytes());
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Seed one Image and store its full Rendition, returning the Image and the
/// sha256 hex that names the stored object.
async fn store_rendition(
    env: &TestEnv,
    designer: &str,
    image_collection_ref: &str,
    image_ref: &str,
    label: &str,
) -> (harness::SeededImage, String) {
    let image = seed_image(env, designer, image_collection_ref, image_ref).await;
    let bytes = bytes(label);
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(image.image_id),
            RenditionKind::Full,
            &bytes,
            1200,
            800,
            CONTENT_TYPE,
        )
        .await
        .expect("store the Rendition");
    (image, hex(&Sha256::digest(&bytes)))
}

fn url(sha256: &str) -> String {
    format!("/v1/renditions/{sha256}")
}

async fn assert_not_found(api: &Api, sha256: &str) {
    let response = reqwest::Client::new()
        .get(api.url(&url(sha256)))
        .send()
        .await
        .expect("GET a Rendition that may not be served");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        response
            .headers()
            .get(header::CACHE_CONTROL)
            .expect("a 404 is not cached"),
        "no-store"
    );
    assert_eq!(error_code(response).await, "not_found");
}

#[tokio::test]
async fn a_stored_rendition_answers_its_bytes_and_cache_headers_without_a_key() {
    let env = fresh_env().await;
    let (_, sha256) = store_rendition(
        &env,
        "Chanel",
        "chanel-look-1",
        "chanel-image-1",
        "the full image",
    )
    .await;
    let api = Api::start(&env, &[]).await;

    let response = reqwest::Client::new()
        .get(api.url(&url(&sha256)))
        .send()
        .await
        .expect("GET a visible Rendition with no key");
    assert_eq!(response.status(), StatusCode::OK);
    let headers = response.headers();
    assert_eq!(
        headers
            .get(header::CONTENT_TYPE)
            .expect("the stored Content-Type"),
        CONTENT_TYPE
    );
    assert_eq!(
        headers
            .get(header::CACHE_CONTROL)
            .expect("a year of immutable caching"),
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        headers
            .get(header::ETAG)
            .expect("a strong ETag of the quoted sha256")
            .to_str()
            .expect("a header value"),
        format!("\"{sha256}\"")
    );
    assert_eq!(
        response.bytes().await.expect("the stored bytes").as_ref(),
        bytes("the full image").as_slice(),
        "exactly the stored bytes"
    );
}

#[tokio::test]
async fn a_matching_if_none_match_answers_304() {
    let env = fresh_env().await;
    let (_, sha256) = store_rendition(
        &env,
        "Dior",
        "dior-look-1",
        "dior-image-1",
        "a cached image",
    )
    .await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    let first = client
        .get(api.url(&url(&sha256)))
        .send()
        .await
        .expect("GET the Rendition once");
    assert_eq!(first.status(), StatusCode::OK);
    let etag = first
        .headers()
        .get(header::ETAG)
        .expect("an ETag")
        .to_str()
        .expect("a header value")
        .to_string();

    let cached = client
        .get(api.url(&url(&sha256)))
        .header(header::IF_NONE_MATCH, &etag)
        .send()
        .await
        .expect("GET with a matching If-None-Match");
    assert_eq!(cached.status(), StatusCode::NOT_MODIFIED);
    assert!(
        cached.bytes().await.expect("the 304 body").is_empty(),
        "a 304 carries no body"
    );
}

#[tokio::test]
async fn a_hidden_image_answers_404_but_an_object_a_visible_image_shares_is_served() {
    let env = fresh_env().await;
    let (seen, sha256) = store_rendition(
        &env,
        "Gucci",
        "gucci-look-1",
        "gucci-image-1",
        "a shared image",
    )
    .await;
    let (kept, _) = store_rendition(
        &env,
        "Prada",
        "prada-look-1",
        "prada-image-1",
        "a shared image",
    )
    .await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    assert_eq!(
        client
            .get(api.url(&url(&sha256)))
            .send()
            .await
            .expect("GET a shared object")
            .status(),
        StatusCode::OK
    );

    hide_image(&env, seen.image_id).await;
    assert_eq!(
        client
            .get(api.url(&url(&sha256)))
            .send()
            .await
            .expect("GET an object another visible Image still uses")
            .status(),
        StatusCode::OK,
        "one hidden Image does not hide an object another visible Image uses"
    );

    hide_image(&env, kept.image_id).await;
    assert_not_found(&api, &sha256).await;
}

#[tokio::test]
async fn hiding_anything_above_the_image_answers_404() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;

    let (image_collection, image_collection_sha) = store_rendition(
        &env,
        "Valentino",
        "valentino-look-1",
        "valentino-image-1",
        "an image collection's image",
    )
    .await;
    hide_image_collection(&env, image_collection.image_collection_id).await;
    assert_not_found(&api, &image_collection_sha).await;

    let (collection, collection_sha) = store_rendition(
        &env,
        "Balenciaga",
        "balenciaga-look-1",
        "balenciaga-image-1",
        "a collection's image",
    )
    .await;
    hide_collection(&env, collection.collection_id).await;
    assert_not_found(&api, &collection_sha).await;

    let (designer, designer_sha) = store_rendition(
        &env,
        "Zara",
        "zara-look-1",
        "zara-image-1",
        "a designer's image",
    )
    .await;
    hide_designer(&env, designer.designer_id).await;
    assert_not_found(&api, &designer_sha).await;
}

#[tokio::test]
async fn an_unknown_or_malformed_sha256_answers_404_without_storing_it_in_a_cache() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    let unknown = "00".repeat(32);
    assert_not_found(&api, &unknown).await;

    for malformed in [
        "not-a-sha256".to_string(),
        "a".repeat(63),
        "a".repeat(65),
        "g".repeat(64),
    ] {
        let response = client
            .get(api.url(&url(&malformed)))
            .send()
            .await
            .expect("GET a malformed sha256");
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "{malformed:?} answers 404"
        );
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .expect("a 404 is not cached"),
            "no-store"
        );
        assert_eq!(error_code(response).await, "not_found");
    }
}

#[tokio::test]
async fn the_openapi_document_describes_the_endpoint_without_a_bearer() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;

    let document: Value = reqwest::Client::new()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json")
        .json()
        .await
        .expect("the OpenAPI document");
    let operation = &document["paths"]["/v1/renditions/{sha256}"]["get"];
    assert!(
        operation.is_object(),
        "the document describes GET /v1/renditions/{{sha256}}: {}",
        document["paths"]
    );
    let parameters = operation["parameters"]
        .as_array()
        .expect("the operation declares its path parameter");
    assert!(
        parameters
            .iter()
            .any(|parameter| parameter["name"] == "sha256" && parameter["in"] == "path"),
        "the sha256 path parameter is declared: {parameters:?}"
    );
    for status in ["200", "304", "404", "500"] {
        assert!(
            !operation["responses"][status].is_null(),
            "the document declares the {status} response: {}",
            operation["responses"]
        );
    }
    let security = operation["security"]
        .as_array()
        .expect("the operation overrides the document's bearer requirement");
    assert!(
        !security.is_empty()
            && security
                .iter()
                .all(|requirement| requirement.as_object().is_some_and(|r| r.is_empty())),
        "the operation needs no bearer: {security:?}"
    );
}

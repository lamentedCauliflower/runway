//! `GET /v1/image-collections/{id}/images` and `GET /v1/images/{id}`: an Image
//! Collection's Images in position order, paged by cursor, each with its
//! Collection, its Image Collection and both Renditions; Hidden and unknown
//! records 404; and the OpenAPI document declares both routes and the shape.

mod harness;

use std::collections::HashSet;

use harness::{
    Api, TestEnv, error_code, fresh_env, hide_collection, hide_designer, hide_image,
    hide_image_collection, seed_city, seed_client, seed_collection, seed_designer, seed_image_at,
    seed_image_collection,
};
use reqwest::StatusCode;
use runway_storage::RenditionKind;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const KEY: &str = "runway-test-key-images";
const CONTENT_TYPE: &str = "image/jpeg";
const THUMBNAIL: (i32, i32) = (320, 480);
const FULL: (i32, i32) = (1600, 2400);

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn bytes(label: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
    bytes.extend_from_slice(format!(" {label} jpeg bytes").as_bytes());
    bytes
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// One Image with the Renditions the test stored for it.
struct StoredImage {
    id: i64,
    thumbnail: Option<(String, i64)>,
    full: (String, i64),
}

/// Seed an Image of `image_collection` and store its full Rendition, and a
/// thumbnail too unless `thumbnail` is false. The tuple holds the sha256 hex
/// and the stored byte size.
async fn seed_stored_image(
    env: &TestEnv,
    image_collection: i64,
    reference: &str,
    position: i32,
    listed: bool,
    thumbnail: bool,
) -> StoredImage {
    let id = seed_image_at(env, image_collection, reference, position, listed).await;
    let full_bytes = bytes(&format!("{reference} full"));
    let full_sha = hex(&Sha256::digest(&full_bytes));
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(id),
            RenditionKind::Full,
            &full_bytes,
            FULL.0,
            FULL.1,
            CONTENT_TYPE,
        )
        .await
        .expect("store the full Rendition");
    let thumbnail = if thumbnail {
        let bytes = bytes(&format!("{reference} thumbnail"));
        let sha = hex(&Sha256::digest(&bytes));
        env.storage
            .store_rendition(
                runway_storage::ImageId::new(id),
                RenditionKind::Thumbnail,
                &bytes,
                THUMBNAIL.0,
                THUMBNAIL.1,
                CONTENT_TYPE,
            )
            .await
            .expect("store the thumbnail Rendition");
        Some((sha, bytes.len() as i64))
    } else {
        None
    };
    StoredImage {
        id,
        thumbnail,
        full: (full_sha, full_bytes.len() as i64),
    }
}

fn rendition(url_base: &str, sha256: &str, size: (i32, i32), byte_size: i64) -> Value {
    json!({
        "url": format!("{url_base}/v1/renditions/{sha256}"),
        "width": size.0,
        "height": size.1,
        "byte_size": byte_size,
        "content_type": CONTENT_TYPE,
    })
}

impl StoredImage {
    fn thumbnail_json(&self, api: &Api) -> Value {
        let (sha256, byte_size) = self
            .thumbnail
            .as_ref()
            .expect("the test stored a thumbnail");
        rendition(&api.base_url, sha256, THUMBNAIL, *byte_size)
    }

    fn full_json(&self, api: &Api) -> Value {
        rendition(&api.base_url, &self.full.0, FULL, self.full.1)
    }
}

async fn image_page(
    api: &Api,
    image_collection: i64,
    page_size: i64,
    cursor: Option<&str>,
) -> Value {
    let mut url = format!("/v1/image-collections/{image_collection}/images?page_size={page_size}");
    if let Some(cursor) = cursor {
        url.push_str("&cursor=");
        url.push_str(cursor);
    }
    let response = client()
        .get(api.url(&url))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET an Image Collection's Images");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "GET an Image Collection's Images answers 200"
    );
    response.json().await.expect("a JSON page of Images")
}

async fn paged_ids(api: &Api, image_collection: i64, page_size: i64) -> Vec<i64> {
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..100 {
        let page = image_page(api, image_collection, page_size, cursor.as_deref()).await;
        seen.extend(
            page["items"]
                .as_array()
                .expect("a list of items")
                .iter()
                .map(|item| item["id"].as_i64().expect("an id")),
        );
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    seen
}

async fn get_image(api: &Api, id: i64) -> reqwest::Response {
    client()
        .get(api.url(&format!("/v1/images/{id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images/{id}")
}

async fn assert_image_not_found(api: &Api, id: i64) {
    let response = get_image(api, id).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND, "Image {id}");
    assert_eq!(error_code(response).await, "not_found", "Image {id}");
}

#[tokio::test]
async fn images_come_in_position_order_paged_with_their_collection_and_renditions() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let collection = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let image_collection = seed_image_collection(&env, collection, "details", "details-1").await;

    // Inserted out of order, so only the position can put them in order.
    let third = seed_stored_image(&env, image_collection, "image-3", 2, true, true).await;
    let first = seed_stored_image(&env, image_collection, "image-1", 0, true, true).await;
    let second = seed_stored_image(&env, image_collection, "image-2", 1, true, true).await;

    let api = Api::start(&env, &[]).await;

    let seen = paged_ids(&api, image_collection, 2).await;
    assert_eq!(
        seen,
        vec![first.id, second.id, third.id],
        "position order, paged with no repeats or gaps"
    );
    let unique: HashSet<i64> = seen.iter().copied().collect();
    assert_eq!(unique.len(), seen.len(), "no Image repeats");

    let page = image_page(&api, image_collection, 25, None).await;
    assert!(page["next_cursor"].is_null(), "one page holds them all");
    assert_eq!(
        page["items"][1],
        json!({
            "id": second.id,
            "position": 1,
            "image_collection": {"id": image_collection, "kind": "details"},
            "collection": {
                "id": collection,
                "designer": {"id": chanel, "name": "Chanel"},
                "season": {"year": 2027, "term": "spring_summer"},
                "category": "ready_to_wear",
                "gender": "women",
                "city": {"id": paris, "name": "Paris", "country": "France"},
            },
            "renditions": {
                "thumbnail": second.thumbnail_json(&api),
                "full": second.full_json(&api),
            },
        }),
        "an Image carries its Collection, Image Collection and both Renditions"
    );

    let response = get_image(&api, second.id).await;
    assert_eq!(response.status(), StatusCode::OK);
    let one: Value = response.json().await.expect("a JSON Image");
    assert_eq!(
        one, page["items"][1],
        "GET one Image returns the same Image shape"
    );
}

#[tokio::test]
async fn an_image_needs_both_renditions_and_an_unlisted_image_still_shows() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let collection = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection = seed_image_collection(&env, collection, "runway", "runway-1").await;

    let unlisted = seed_stored_image(&env, image_collection, "unlisted", 0, false, true).await;
    let full_only = seed_stored_image(&env, image_collection, "full-only", 1, true, false).await;
    let listed = seed_stored_image(&env, image_collection, "listed", 2, true, true).await;

    let api = Api::start(&env, &[]).await;

    assert_eq!(
        paged_ids(&api, image_collection, 25).await,
        vec![unlisted.id, listed.id],
        "a full-only Image is absent and an unlisted one is present"
    );
    assert_eq!(
        get_image(&api, unlisted.id).await.status(),
        StatusCode::OK,
        "an unlisted Image still answers by id"
    );
    assert_image_not_found(&api, full_only.id).await;
}

#[tokio::test]
async fn hidden_and_unknown_images_and_image_collections_answer_404() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;

    let visible_designer = seed_designer(&env, "Chanel").await;
    let visible_collection = seed_collection(
        &env,
        visible_designer,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let visible_collection_images =
        seed_image_collection(&env, visible_collection, "runway", "runway-1").await;
    let visible =
        seed_stored_image(&env, visible_collection_images, "visible", 0, true, true).await;
    let hidden_image = seed_stored_image(
        &env,
        visible_collection_images,
        "hidden-image",
        1,
        true,
        true,
    )
    .await;
    hide_image(&env, hidden_image.id).await;

    let hidden_image_collection =
        seed_image_collection(&env, visible_collection, "details", "details-1").await;
    let under_hidden_image_collection = seed_stored_image(
        &env,
        hidden_image_collection,
        "under-hidden-set",
        0,
        true,
        true,
    )
    .await;
    hide_image_collection(&env, hidden_image_collection).await;

    let hidden_collection = seed_collection(
        &env,
        visible_designer,
        2026,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let under_hidden_collection =
        seed_image_collection(&env, hidden_collection, "lookbook", "lookbook-1").await;
    let under_hidden_collection_image = seed_stored_image(
        &env,
        under_hidden_collection,
        "under-hidden-collection",
        0,
        true,
        true,
    )
    .await;
    hide_collection(&env, hidden_collection).await;

    let hidden_designer = seed_designer(&env, "Hidden House").await;
    let under_hidden_designer = seed_collection(
        &env,
        hidden_designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let under_hidden_designer_images =
        seed_image_collection(&env, under_hidden_designer, "backstage", "backstage-1").await;
    let under_hidden_designer_image = seed_stored_image(
        &env,
        under_hidden_designer_images,
        "under-hidden-house",
        0,
        true,
        true,
    )
    .await;
    hide_designer(&env, hidden_designer).await;

    let api = Api::start(&env, &[]).await;

    assert_eq!(
        paged_ids(&api, visible_collection_images, 25).await,
        vec![visible.id],
        "a Hidden Image is absent from the list"
    );
    for image in [
        hidden_image.id,
        under_hidden_image_collection.id,
        under_hidden_collection_image.id,
        under_hidden_designer_image.id,
    ] {
        assert_image_not_found(&api, image).await;
    }

    for image_collection in [
        hidden_image_collection,
        under_hidden_collection,
        under_hidden_designer_images,
        999_999,
    ] {
        let response = client()
            .get(api.url(&format!("/v1/image-collections/{image_collection}/images")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET an Image Collection's Images");
        assert_eq!(
            response.status(),
            StatusCode::NOT_FOUND,
            "Image Collection {image_collection}"
        );
        assert_eq!(
            error_code(response).await,
            "not_found",
            "Image Collection {image_collection}"
        );
    }

    for path in [
        "/v1/images/999999",
        "/v1/images/abc",
        "/v1/image-collections/abc/images",
    ] {
        let response = client()
            .get(api.url(path))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET an id that names no record");
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{path}");
        assert_eq!(error_code(response).await, "not_found", "{path}");
    }
}

#[tokio::test]
async fn the_document_declares_the_image_routes_and_shape() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let document: Value = response.json().await.expect("the document is JSON");

    let list = &document["paths"]["/v1/image-collections/{id}/images"]["get"];
    assert!(!list.is_null(), "the document declares the Images list");
    let parameters = list["parameters"]
        .as_array()
        .expect("the list declares its query parameters");
    for name in ["page_size", "cursor"] {
        assert!(
            parameters
                .iter()
                .any(|p| p["name"] == name && p["in"] == "query"),
            "the list declares the {name} query parameter: {parameters:?}"
        );
    }
    for status in ["200", "400", "401", "404", "500"] {
        assert!(
            !list["responses"][status].is_null(),
            "the list declares the {status} response"
        );
    }

    let one = &document["paths"]["/v1/images/{id}"]["get"];
    assert!(!one.is_null(), "the document declares one Image");
    for status in ["200", "401", "404", "500"] {
        assert!(
            !one["responses"][status].is_null(),
            "the detail declares the {status} response"
        );
    }

    let schemas = &document["components"]["schemas"];
    let item = &schemas["ImageItem"];
    assert_eq!(
        item["properties"]["renditions"]["$ref"], "#/components/schemas/ImageRenditions",
        "an Image carries both Renditions"
    );
    let renditions = &schemas["ImageRenditions"];
    for kind in ["thumbnail", "full"] {
        assert!(
            !renditions["properties"][kind].is_null(),
            "the shape has a {kind} Rendition"
        );
    }
    let rendition = &schemas["ImageRendition"];
    for field in ["url", "width", "height", "byte_size", "content_type"] {
        assert!(
            !rendition["properties"][field].is_null(),
            "a Rendition carries {field}"
        );
    }
}

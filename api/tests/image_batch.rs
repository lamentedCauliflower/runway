//! `GET /v1/images/batch?ids=…`: up to 100 Images by id, the visible ones in
//! request order and every other id in `missing`; and the OpenAPI document
//! declares the route.

mod harness;

use harness::{
    Api, TestEnv, error_code, fresh_env, hide_collection, hide_designer, hide_image,
    hide_image_collection, seed_client, seed_collection, seed_designer, seed_image_at,
    seed_image_collection,
};
use reqwest::StatusCode;
use runway_storage::RenditionKind;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const KEY: &str = "runway-test-key-image-batch";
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

/// One Image with the sha256 and byte size of both Renditions the test stored.
struct StoredImage {
    id: i64,
    position: i32,
    thumbnail: (String, i64),
    full: (String, i64),
}

/// Seed an Image of `image_collection` with both Renditions.
async fn seed_stored_image(
    env: &TestEnv,
    image_collection: i64,
    reference: &str,
    position: i32,
) -> StoredImage {
    let id = seed_image_at(env, image_collection, reference, position, true).await;
    let thumbnail_bytes = bytes(&format!("{reference} thumbnail"));
    let thumbnail_sha = hex(&Sha256::digest(&thumbnail_bytes));
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(id),
            RenditionKind::Thumbnail,
            &thumbnail_bytes,
            THUMBNAIL.0,
            THUMBNAIL.1,
            CONTENT_TYPE,
        )
        .await
        .expect("store the thumbnail Rendition");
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
    StoredImage {
        id,
        position,
        thumbnail: (thumbnail_sha, thumbnail_bytes.len() as i64),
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
    fn image_json(
        &self,
        api: &Api,
        image_collection: i64,
        kind: &str,
        collection: &Value,
    ) -> Value {
        json!({
            "id": self.id,
            "position": self.position,
            "image_collection": {"id": image_collection, "kind": kind},
            "collection": collection,
            "renditions": {
                "thumbnail": rendition(&api.base_url, &self.thumbnail.0, THUMBNAIL, self.thumbnail.1),
                "full": rendition(&api.base_url, &self.full.0, FULL, self.full.1),
            },
        })
    }
}

fn collection_json(
    collection: i64,
    designer: i64,
    designer_name: &str,
    year: i16,
    term: &str,
) -> Value {
    json!({
        "id": collection,
        "designer": {"id": designer, "name": designer_name},
        "season": {"year": year, "term": term},
        "category": "ready_to_wear",
        "gender": "women",
        "city": null,
    })
}

async fn get_batch(api: &Api, ids: &str) -> reqwest::Response {
    client()
        .get(api.url(&format!("/v1/images/batch?ids={ids}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images/batch")
}

#[tokio::test]
async fn a_batch_returns_the_visible_images_in_request_order_and_the_rest_as_missing() {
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
    let first = seed_stored_image(&env, image_collection, "first", 0).await;
    let second = seed_stored_image(&env, image_collection, "second", 1).await;
    let hidden = seed_stored_image(&env, image_collection, "hidden", 2).await;
    hide_image(&env, hidden.id).await;

    let hidden_image_collection =
        seed_image_collection(&env, collection, "details", "details-1").await;
    let under_hidden_image_collection =
        seed_stored_image(&env, hidden_image_collection, "under-hidden-set", 0).await;
    hide_image_collection(&env, hidden_image_collection).await;

    let hidden_collection = seed_collection(
        &env,
        chanel,
        2026,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let under_hidden_collection =
        seed_image_collection(&env, hidden_collection, "lookbook", "lookbook-1").await;
    let under_hidden_collection_image =
        seed_stored_image(&env, under_hidden_collection, "under-hidden-collection", 0).await;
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
    let under_hidden_designer_image =
        seed_stored_image(&env, under_hidden_designer_images, "under-hidden-house", 0).await;
    hide_designer(&env, hidden_designer).await;

    let api = Api::start(&env, &[]).await;
    let visible_collection = collection_json(collection, chanel, "Chanel", 2027, "spring_summer");

    let response = get_batch(
        &api,
        &format!(
            "{},999999,{},{},{},{},{}",
            second.id,
            under_hidden_designer_image.id,
            first.id,
            hidden.id,
            under_hidden_image_collection.id,
            under_hidden_collection_image.id
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON batch");

    assert_eq!(
        body["items"],
        json!([
            second.image_json(&api, image_collection, "runway", &visible_collection),
            first.image_json(&api, image_collection, "runway", &visible_collection),
        ]),
        "only the visible Images, in the order asked"
    );
    assert_eq!(
        body["missing"],
        json!([
            999_999,
            under_hidden_designer_image.id,
            hidden.id,
            under_hidden_image_collection.id,
            under_hidden_collection_image.id,
        ]),
        "every Hidden, under-Hidden and unknown id, in the order asked"
    );
}

#[tokio::test]
async fn more_than_100_ids_or_none_or_a_non_number_answers_400() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let api = Api::start(&env, &[]).await;

    let too_many = (1..=101)
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");
    for ids in [too_many.as_str(), "", "1,abc", "1,2.5"] {
        let response = get_batch(&api, ids).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "ids={ids:?}");
        assert_eq!(error_code(response).await, "invalid_ids", "ids={ids:?}");
    }

    let response = client()
        .get(api.url("/v1/images/batch"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images/batch without ids");
    assert_eq!(
        response.status(),
        StatusCode::BAD_REQUEST,
        "no ids at all answers 400"
    );
    assert_eq!(error_code(response).await, "invalid_ids");
}

#[tokio::test]
async fn a_repeated_id_appears_once_in_the_order_it_first_was_asked() {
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
    let image = seed_stored_image(&env, image_collection, "one", 0).await;

    let api = Api::start(&env, &[]).await;
    let response = get_batch(&api, &format!("{0},{0},999999,{0}", image.id)).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON batch");

    let collection = collection_json(collection, chanel, "Chanel", 2027, "spring_summer");
    assert_eq!(
        body["items"],
        json!([image.image_json(&api, image_collection, "runway", &collection)])
    );
    assert_eq!(body["missing"], json!([999_999]));
}

#[tokio::test]
async fn the_document_declares_the_batch_route_and_shape() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let document: Value = response.json().await.expect("the document is JSON");

    let batch = &document["paths"]["/v1/images/batch"]["get"];
    assert!(!batch.is_null(), "the document declares the batch route");
    let parameters = batch["parameters"]
        .as_array()
        .expect("the batch declares its query parameters");
    assert!(
        parameters
            .iter()
            .any(|p| p["name"] == "ids" && p["in"] == "query"),
        "the batch declares the ids query parameter: {parameters:?}"
    );
    for status in ["200", "400", "401", "500"] {
        assert!(
            !batch["responses"][status].is_null(),
            "the batch declares the {status} response"
        );
    }

    let schemas = &document["components"]["schemas"];
    assert_eq!(
        schemas["ImageBatch"]["properties"]["items"]["items"]["$ref"],
        "#/components/schemas/ImageItem"
    );
    assert_eq!(
        schemas["ImageBatch"]["properties"]["missing"]["items"]["type"],
        "integer"
    );
}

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

/// The Image Collection's first page, with the `Server-Timing` header's
/// statement count and the ids of its items.
async fn first_page_statements(api: &Api, image_collection: i64) -> (u64, Vec<i64>) {
    let response = client()
        .get(api.url(&format!("/v1/image-collections/{image_collection}/images")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET an Image Collection's Images");
    assert_eq!(response.status(), StatusCode::OK);
    let timing = response
        .headers()
        .get("server-timing")
        .expect("Server-Timing")
        .to_str()
        .expect("ASCII")
        .to_string();
    let statements = timing
        .split("desc=\"")
        .nth(1)
        .and_then(|rest| rest.split(' ').next())
        .and_then(|count| count.parse().ok())
        .unwrap_or_else(|| panic!("{timing:?} names its statements"));
    let page: Value = response.json().await.expect("a JSON page of Images");
    let ids = page["items"]
        .as_array()
        .expect("a list of items")
        .iter()
        .map(|item| item["id"].as_i64().expect("an id"))
        .collect();
    (statements, ids)
}

#[tokio::test]
async fn a_page_is_one_statement_and_an_empty_one_is_not_a_404() {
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
    let empty = seed_image_collection(&env, collection, "details", "details-1").await;
    let only_incomplete = seed_image_collection(&env, collection, "lookbook", "lookbook-1").await;
    seed_stored_image(&env, only_incomplete, "full-only", 0, true, false).await;
    let first = seed_stored_image(&env, image_collection, "image-1", 0, true, true).await;
    let second = seed_stored_image(&env, image_collection, "image-2", 1, true, true).await;

    let api = Api::start(&env, &[]).await;

    // The first statement with an enum column on a connection looks the enum
    // types up, which adds a statement: warm the connection first.
    first_page_statements(&api, image_collection).await;
    let (statements, ids) = first_page_statements(&api, image_collection).await;
    assert_eq!(ids, vec![first.id, second.id]);
    assert_eq!(
        statements, 2,
        "the API key check and one statement for the page"
    );

    // Visible, with no servable Image: an empty page, not a 404.
    for id in [empty, only_incomplete] {
        let page = image_page(&api, id, 25, None).await;
        assert_eq!(page, json!({"items": [], "next_cursor": null}), "{id}");
    }

    // A cursor that has run past the last Image is an empty page too.
    let page = image_page(&api, image_collection, 1, None).await;
    let cursor = page["next_cursor"].as_str().expect("a second page follows");
    let page = image_page(&api, image_collection, 1, Some(cursor)).await;
    assert_eq!(page["items"][0]["id"], second.id);
    assert!(page["next_cursor"].is_null());
    hide_image(&env, second.id).await;
    let page = image_page(&api, image_collection, 1, Some(cursor)).await;
    assert_eq!(page, json!({"items": [], "next_cursor": null}));
}

#[tokio::test]
async fn a_hide_unhide_merge_unmerge_or_rename_shows_in_the_next_list() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let dior = seed_designer(&env, "Dior").await;
    let spring = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let autumn = seed_collection(
        &env,
        dior,
        2026,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection = seed_image_collection(&env, spring, "runway", "runway-1").await;
    let first = seed_stored_image(&env, image_collection, "image-1", 0, true, true).await;
    let second = seed_stored_image(&env, image_collection, "image-2", 1, true, true).await;
    let api = Api::start(&env, &[]).await;

    let item = |page: &Value| {
        let collection = &page["items"][0]["collection"];
        (
            collection["id"].as_i64().expect("a Collection id"),
            collection["designer"]["name"]
                .as_str()
                .expect("a Designer name")
                .to_string(),
            collection["season"]["year"].as_i64().expect("a year"),
        )
    };
    let page = image_page(&api, image_collection, 25, None).await;
    assert_eq!(item(&page), (spring, "Chanel".to_string(), 2027));

    // A rename.
    sqlx::query("UPDATE designer SET name = 'Chanel No. 5' WHERE id = $1")
        .bind(chanel)
        .execute(&env.pool)
        .await
        .expect("rename the Designer");
    let page = image_page(&api, image_collection, 25, None).await;
    assert_eq!(item(&page), (spring, "Chanel No. 5".to_string(), 2027));

    // A Merge shows its survivor's Collection, Designer and Season; an Unmerge
    // takes it back.
    sqlx::query("UPDATE collection SET merged_into_id = $1 WHERE id = $2")
        .bind(autumn)
        .bind(spring)
        .execute(&env.pool)
        .await
        .expect("merge the Collection");
    let page = image_page(&api, image_collection, 25, None).await;
    assert_eq!(item(&page), (autumn, "Dior".to_string(), 2026));
    sqlx::query("UPDATE collection SET merged_into_id = NULL WHERE id = $1")
        .bind(spring)
        .execute(&env.pool)
        .await
        .expect("unmerge the Collection");
    let page = image_page(&api, image_collection, 25, None).await;
    assert_eq!(item(&page), (spring, "Chanel No. 5".to_string(), 2027));

    // A Hide of one Image, then of the Image Collection, then their Unhides.
    hide_image(&env, first.id).await;
    assert_eq!(paged_ids(&api, image_collection, 25).await, vec![second.id]);
    sqlx::query("DELETE FROM image_hidden WHERE image_id = $1")
        .bind(first.id)
        .execute(&env.pool)
        .await
        .expect("unhide the Image");
    assert_eq!(
        paged_ids(&api, image_collection, 25).await,
        vec![first.id, second.id]
    );
    hide_image_collection(&env, image_collection).await;
    let response = client()
        .get(api.url(&format!("/v1/image-collections/{image_collection}/images")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET a Hidden Image Collection's Images");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    sqlx::query("DELETE FROM image_collection_hidden WHERE image_collection_id = $1")
        .bind(image_collection)
        .execute(&env.pool)
        .await
        .expect("unhide the Image Collection");
    assert_eq!(
        paged_ids(&api, image_collection, 25).await,
        vec![first.id, second.id]
    );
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

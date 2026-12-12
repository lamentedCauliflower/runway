//! The Cover on every listed Collection and on `/v1/collections/{id}`: a full
//! Image item, `null` when the Collection has no visible Image, read for a
//! whole page in one batch; the Image items' own Collections keep no `cover`.

mod harness;

use harness::{
    Api, TestEnv, error_code, fresh_env, hide_collection, hide_designer, hide_image,
    hide_image_collection, seed_client, seed_collection, seed_designer, seed_image_at,
    seed_image_collection, seed_merged_collection,
};
use reqwest::StatusCode;
use runway_storage::{ImageId, RenditionKind};
use serde_json::Value;

const KEY: &str = "runway-test-key-covers";

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

fn bytes(label: &str) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
    bytes.extend_from_slice(format!(" {label} jpeg bytes").as_bytes());
    bytes
}

/// Store both Renditions, so the Image is servable and can be a Cover.
async fn store(env: &TestEnv, image_id: i64, label: &str) {
    for (kind, size) in [
        (RenditionKind::Thumbnail, (320, 480)),
        (RenditionKind::Full, (1600, 2400)),
    ] {
        let bytes = bytes(&format!("{label} {kind:?}"));
        env.storage
            .store_rendition(
                ImageId::new(image_id),
                kind,
                &bytes,
                size.0,
                size.1,
                "image/jpeg",
            )
            .await
            .expect("store a Rendition");
    }
}

/// A seed of a Designer and a Collection, so a test can name them.
async fn collection(env: &TestEnv) -> i64 {
    let designer = seed_designer(env, "Chanel").await;
    seed_collection(
        env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await
}

async fn page(api: &Api, query: &str) -> Value {
    let url = if query.is_empty() {
        api.url("/v1/collections")
    } else {
        format!("{}?{query}", api.url("/v1/collections"))
    };
    let response = client()
        .get(url)
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/collections");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON page")
}

async fn collection_detail(api: &Api, id: i64) -> Value {
    let response = client()
        .get(api.url(&format!("/v1/collections/{id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/collections/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON Collection")
}

async fn image(api: &Api, id: i64) -> Value {
    let response = client()
        .get(api.url(&format!("/v1/images/{id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON Image")
}

fn item<'a>(page: &'a Value, id: i64) -> &'a Value {
    let list = page["items"]
        .as_array()
        .or_else(|| page["collections"].as_array())
        .expect("a list of items");
    list.iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("Collection {id} is listed: {page}"))
}

#[tokio::test]
async fn a_collection_cover_is_its_first_servable_image() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let designer = seed_designer(&env, "Chanel").await;
    let a = seed_collection(
        &env,
        designer,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let b = seed_collection(
        &env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let empty = seed_collection(
        &env,
        designer,
        2025,
        "cruise",
        "haute_couture",
        "women",
        None,
    )
    .await;
    let incomplete = seed_collection(&env, designer, 2024, "prefall", "swim", "women", None).await;

    // A's details Image Collection is created first, but its runway Image wins.
    let details = seed_image_collection(&env, a, "details", "details-a").await;
    let d0 = seed_image_at(&env, details, "details-a-0", 0, true).await;
    store(&env, d0, "details-a-0").await;
    let runway = seed_image_collection(&env, a, "runway", "runway-a").await;
    let r0 = seed_image_at(&env, runway, "runway-a-0", 0, true).await;
    store(&env, r0, "runway-a-0").await;
    let r1 = seed_image_at(&env, runway, "runway-a-1", 1, true).await;
    store(&env, r1, "runway-a-1").await;

    let lookbook = seed_image_collection(&env, b, "lookbook", "lookbook-b").await;
    let l0 = seed_image_at(&env, lookbook, "lookbook-b-0", 0, true).await;
    store(&env, l0, "lookbook-b-0").await;
    let l1 = seed_image_at(&env, lookbook, "lookbook-b-1", 1, true).await;
    store(&env, l1, "lookbook-b-1").await;

    // Only a thumbnail: no full Rendition, so never a Cover.
    let incomplete_runway = seed_image_collection(&env, incomplete, "runway", "runway-d").await;
    let only_thumbnail = seed_image_at(&env, incomplete_runway, "runway-d-0", 0, true).await;
    let thumbnail = bytes("runway-d-0");
    env.storage
        .store_rendition(
            ImageId::new(only_thumbnail),
            RenditionKind::Thumbnail,
            &thumbnail,
            320,
            480,
            "image/jpeg",
        )
        .await
        .expect("store a thumbnail");

    let api = Api::start(&env, &[]).await;

    let listed = page(&api, &format!("designer={designer}")).await;
    assert_eq!(
        item(&listed, a)["cover"]["id"],
        r0,
        "the first runway Image, over an earlier details Image"
    );
    assert_eq!(
        item(&listed, b)["cover"]["id"],
        l0,
        "the first Image of any kind"
    );
    assert_eq!(
        item(&listed, empty)["cover"],
        Value::Null,
        "no visible Image"
    );
    assert_eq!(
        item(&listed, incomplete)["cover"],
        Value::Null,
        "an Image without both Renditions is no Cover"
    );

    let cover = image(&api, r0).await;
    assert_eq!(
        item(&listed, a)["cover"],
        cover,
        "the Cover is the item /v1/images/{{id}} returns"
    );
    assert_eq!(
        collection_detail(&api, a).await["cover"],
        cover,
        "the detail carries the same Cover"
    );

    let response = client()
        .get(api.url(&format!("/v1/designers/{designer}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/designers/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    let designer_page: Value = response.json().await.expect("a JSON Designer");
    assert_eq!(
        item(&designer_page, a)["cover"],
        cover,
        "the Designer's Collections carry the same Cover"
    );
    assert_eq!(
        item(&designer_page, empty)["cover"],
        Value::Null,
        "a Collection with no Image has a null Cover here too"
    );
}

#[tokio::test]
async fn hiding_takes_the_cover_off_at_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let designer = seed_designer(&env, "Chanel").await;
    let collection_id = seed_collection(
        &env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let runway = seed_image_collection(&env, collection_id, "runway", "runway-1").await;
    let r0 = seed_image_at(&env, runway, "runway-1-0", 0, true).await;
    store(&env, r0, "runway-1-0").await;
    let r1 = seed_image_at(&env, runway, "runway-1-1", 1, true).await;
    store(&env, r1, "runway-1-1").await;
    let details = seed_image_collection(&env, collection_id, "details", "details-1").await;
    let d0 = seed_image_at(&env, details, "details-1-0", 0, true).await;
    store(&env, d0, "details-1-0").await;

    let api = Api::start(&env, &[]).await;
    let query = format!("designer={designer}");
    assert_eq!(
        item(&page(&api, &query).await, collection_id)["cover"]["id"],
        r0
    );

    hide_image(&env, r0).await;
    assert_eq!(
        item(&page(&api, &query).await, collection_id)["cover"]["id"],
        r1,
        "hiding the Cover shows the next runway Image"
    );

    hide_image_collection(&env, runway).await;
    assert_eq!(
        item(&page(&api, &query).await, collection_id)["cover"]["id"],
        d0,
        "hiding its Image Collection shows the next Image of any kind"
    );
    assert_eq!(
        collection_detail(&api, collection_id).await["cover"]["id"],
        d0,
        "the detail moves with it"
    );

    hide_image(&env, d0).await;
    assert_eq!(
        item(&page(&api, &query).await, collection_id)["cover"],
        Value::Null,
        "no visible Image is left"
    );
    assert_eq!(
        collection_detail(&api, collection_id).await["cover"],
        Value::Null
    );

    hide_collection(&env, collection_id).await;
    assert!(
        page(&api, &query).await["items"]
            .as_array()
            .expect("a list")
            .iter()
            .all(|item| item["id"] != collection_id),
        "a Hidden Collection is absent"
    );
    let response = client()
        .get(api.url(&format!("/v1/collections/{collection_id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET the Hidden Collection");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(error_code(response).await, "not_found");

    hide_designer(&env, designer).await;
    assert!(
        page(&api, &query).await["items"]
            .as_array()
            .expect("a list")
            .is_empty(),
        "a Hidden Designer's Collections are absent"
    );
    let response = client()
        .get(api.url(&format!("/v1/designers/{designer}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET the Hidden Designer");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_survivors_cover_includes_the_collections_merged_into_it() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let designer = seed_designer(&env, "Chanel").await;
    let survivor = seed_collection(
        &env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let details = seed_image_collection(&env, survivor, "details", "details-s").await;
    let d0 = seed_image_at(&env, details, "details-s-0", 0, true).await;
    store(&env, d0, "details-s-0").await;

    let merged = seed_merged_collection(&env, designer, survivor).await;
    let runway = seed_image_collection(&env, merged, "runway", "runway-m").await;
    let m0 = seed_image_at(&env, runway, "runway-m-0", 0, true).await;
    store(&env, m0, "runway-m-0").await;

    let api = Api::start(&env, &[]).await;
    assert_eq!(
        item(&page(&api, &format!("designer={designer}")).await, survivor)["cover"]["id"],
        m0,
        "a runway Image of a merged Collection beats the survivor's details Image"
    );
    assert_eq!(
        collection_detail(&api, survivor).await["cover"]["id"],
        m0,
        "the detail's Cover walks the merged tree too"
    );
}

#[tokio::test]
async fn image_items_carry_no_cover_on_their_collection() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let collection_id = collection(&env).await;
    let runway = seed_image_collection(&env, collection_id, "runway", "runway-i").await;
    let image_id = seed_image_at(&env, runway, "runway-i-0", 0, true).await;
    store(&env, image_id, "runway-i-0").await;

    let api = Api::start(&env, &[]).await;

    let feed: Value = client()
        .get(api.url("/v1/images?page_size=100"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images")
        .json()
        .await
        .expect("a JSON page");
    assert!(feed["items"][0]["collection"].get("cover").is_none());

    assert!(
        image(&api, image_id).await["collection"]
            .get("cover")
            .is_none()
    );

    let batch: Value = client()
        .get(api.url(&format!("/v1/images/batch?ids={image_id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images/batch")
        .json()
        .await
        .expect("a JSON batch");
    assert!(batch["items"][0]["collection"].get("cover").is_none());

    let listing: Value = client()
        .get(api.url(&format!("/v1/image-collections/{runway}/images")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/image-collections/{id}/images")
        .json()
        .await
        .expect("a JSON page");
    assert!(listing["items"][0]["collection"].get("cover").is_none());
}

#[tokio::test]
async fn the_document_declares_cover_as_required_and_nullable() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let document: Value = response.json().await.expect("the document is JSON");
    let schemas = &document["components"]["schemas"];

    for name in ["CollectionWithCover", "CollectionDetail"] {
        let required = schemas[name]["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{name} declares its required fields"));
        assert!(
            required.iter().any(|field| field == "cover"),
            "{name} requires cover: {required:?}"
        );
        let cover = &schemas[name]["properties"]["cover"];
        let cover = cover.to_string();
        assert!(
            cover.contains("ImageItem"),
            "{name}'s cover references the Image item schema: {cover}"
        );
        assert!(
            cover.contains("null"),
            "{name}'s cover is nullable: {cover}"
        );
    }

    assert!(
        schemas["CollectionItem"]["properties"]
            .get("cover")
            .is_none(),
        "the Collection inside an Image item has no cover"
    );
    assert_eq!(
        schemas["CollectionList"]["properties"]["items"]["items"]["$ref"],
        "#/components/schemas/CollectionWithCover"
    );
    assert_eq!(
        schemas["DesignerDetail"]["properties"]["collections"]["items"]["$ref"],
        "#/components/schemas/CollectionWithCover"
    );
}

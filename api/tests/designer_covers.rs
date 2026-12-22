//! The Cover on every listed Designer and on `/v1/designers/{id}`: a full
//! Image item, `null` when the Designer has no visible Collection with one,
//! read for a whole page in one batch; the Designers inside Collection and
//! Image items keep no `cover`.

mod harness;

use harness::{
    Api, TestEnv, designer_search_page, designers_page, fresh_env, hide_collection, hide_image,
    hide_image_collection, seed_city, seed_client, seed_collection, seed_designer, seed_image_at,
    seed_image_collection, seed_merged_designer,
};
use reqwest::StatusCode;
use runway_storage::{ImageId, RenditionKind};
use serde_json::Value;

const KEY: &str = "runway-test-key-designer-covers";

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

/// A Collection of `designer` with one image, stored and returned.
async fn collection_with_image(
    env: &TestEnv,
    designer: i64,
    season_year: i16,
    season_term: &str,
    reference: &str,
) -> (i64, i64) {
    let collection = seed_collection(
        env,
        designer,
        season_year,
        season_term,
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection = seed_image_collection(env, collection, "runway", reference).await;
    let image = seed_image_at(env, image_collection, reference, 0, true).await;
    store(env, image, reference).await;
    (collection, image)
}

async fn designer_detail(api: &Api, id: i64) -> Value {
    let response = client()
        .get(api.url(&format!("/v1/designers/{id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/designers/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON Designer")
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

fn item(page: &Value, id: i64) -> &Value {
    page["items"]
        .as_array()
        .expect("a list of items")
        .iter()
        .find(|item| item["id"] == id)
        .unwrap_or_else(|| panic!("Designer {id} is listed: {page}"))
}

#[tokio::test]
async fn a_designer_cover_is_its_newest_collection_that_has_one() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let empty_newest = seed_collection(
        &env,
        chanel,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let (with_cover, image_id) =
        collection_with_image(&env, chanel, 2026, "spring_summer", "chanel-2026").await;
    let (older, older_image) =
        collection_with_image(&env, chanel, 2025, "cruise", "chanel-2025").await;
    let plain = seed_designer(&env, "Plain House").await;
    let api = Api::start(&env, &[]).await;

    let listed = designers_page(&client(), &api, KEY, 100, None).await;
    assert_eq!(
        item(&listed, chanel)["cover"]["id"],
        image_id,
        "the newest Collection with a Cover wins over the newer one without: {empty_newest}, {with_cover}, {older}"
    );
    assert_eq!(
        item(&listed, plain)["cover"],
        Value::Null,
        "a Designer with no Collection has no Cover"
    );

    let searched = designer_search_page(&client(), &api, KEY, "chanel", 100, None).await;
    assert_eq!(
        item(&searched, chanel)["cover"]["id"],
        image_id,
        "search results carry the same Cover"
    );
    assert_eq!(
        item(&searched, plain)["cover"],
        Value::Null,
        "a Designer with no Collection has no Cover in search either"
    );

    let cover = image(&api, image_id).await;
    let detail = designer_detail(&api, chanel).await;
    assert_eq!(
        detail["cover"], cover,
        "the detail's Cover is the item /v1/images/{{id}} returns"
    );
    assert_eq!(
        detail["cover"]["id"], image_id,
        "the older Collection's Image does not win: {older_image}"
    );
    assert_eq!(
        designer_detail(&api, plain).await["cover"],
        Value::Null,
        "the detail of a Designer with no Collection has a null Cover"
    );
}

#[tokio::test]
async fn a_designer_detail_reads_its_covers_in_one_statement() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let (newer, newer_image) =
        collection_with_image(&env, chanel, 2026, "spring_summer", "chanel-2026").await;
    let (older, older_image) =
        collection_with_image(&env, chanel, 2025, "cruise", "chanel-2025").await;
    let api = Api::start(&env, &[]).await;

    // A new connection's first request counts one more statement than the
    // later ones, so count the second request.
    let mut response = None;
    for _ in 0..2 {
        response = Some(
            client()
                .get(api.url(&format!("/v1/designers/{chanel}")))
                .bearer_auth(KEY)
                .send()
                .await
                .expect("GET /v1/designers/{id}"),
        );
    }
    let response = response.expect("a response");
    assert_eq!(response.status(), StatusCode::OK);
    let timing = response
        .headers()
        .get("server-timing")
        .expect("a Server-Timing header")
        .to_str()
        .expect("ASCII")
        .to_string();
    // The API key check, and one statement for the Designer, its Collections
    // and their Cover items.
    assert!(
        timing.contains("desc=\"2 statements\""),
        "two statements: {timing}"
    );
    let detail: Value = response.json().await.expect("a JSON Designer");
    let collections = detail["collections"].as_array().expect("the Collections");
    assert_eq!(collections.len(), 2);
    for (collection, (id, image_id)) in collections
        .iter()
        .zip([(newer, newer_image), (older, older_image)])
    {
        assert_eq!(collection["id"], id);
        assert_eq!(
            collection["cover"],
            image(&api, image_id).await,
            "a Collection's Cover is the item /v1/images/{{id}} returns"
        );
    }
    assert_eq!(detail["cover"], collections[0]["cover"]);
}

#[tokio::test]
async fn a_collection_with_a_cover_keeps_its_city_and_hiding_it_removes_it_at_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let london = seed_city(&env, "United Kingdom", "London").await;
    // One Collection with a City and a Cover, one with a City and no Cover.
    let covered = seed_collection(
        &env,
        chanel,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let image_collection = seed_image_collection(&env, covered, "runway", "chanel-city").await;
    let image = seed_image_at(&env, image_collection, "chanel-city", 0, true).await;
    store(&env, image, "chanel-city").await;
    let bare = seed_collection(
        &env,
        chanel,
        2025,
        "cruise",
        "ready_to_wear",
        "women",
        Some(london),
    )
    .await;
    let api = Api::start(&env, &[]).await;

    let detail = designer_detail(&api, chanel).await;
    let collections = detail["collections"].as_array().expect("the Collections");
    assert_eq!(collections.len(), 2);
    assert_eq!(collections[0]["id"], covered);
    assert_eq!(collections[0]["city"]["name"], "Paris");
    assert_eq!(collections[0]["cover"]["id"], image);
    assert_eq!(collections[1]["id"], bare);
    assert_eq!(collections[1]["city"]["name"], "London");
    assert_eq!(collections[1]["cover"], Value::Null);

    hide_collection(&env, covered).await;
    let detail = designer_detail(&api, chanel).await;
    let ids: Vec<&Value> = detail["collections"]
        .as_array()
        .expect("the Collections")
        .iter()
        .map(|collection| &collection["id"])
        .collect();
    assert_eq!(
        ids,
        [&Value::from(bare)],
        "a Hidden Collection with a Cover is gone"
    );
    assert_eq!(detail["cover"], Value::Null);
}

#[tokio::test]
async fn a_cover_item_follows_its_images_at_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let collection = seed_collection(
        &env,
        chanel,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection = seed_image_collection(&env, collection, "runway", "chanel-items").await;
    let first = seed_image_at(&env, image_collection, "chanel-items-0", 0, true).await;
    let second = seed_image_at(&env, image_collection, "chanel-items-1", 1, true).await;
    store(&env, first, "chanel-items-0").await;
    let api = Api::start(&env, &[]).await;

    // The second Image has no Renditions yet, so the first is the Cover; the
    // item is the one /v1/images/{id} returns.
    let detail = designer_detail(&api, chanel).await;
    assert_eq!(detail["collections"][0]["cover"]["id"], first);
    assert_eq!(detail["collections"][0]["cover"], image(&api, first).await);

    // A Rendition stored again shows in the Cover's item at the next request.
    store(&env, first, "chanel-items-0 again").await;
    let detail = designer_detail(&api, chanel).await;
    assert_eq!(detail["collections"][0]["cover"], image(&api, first).await);

    // Hiding the Cover Image passes the Cover to the next Image that has both
    // Renditions, and Hiding that one leaves the Collection with no Cover.
    store(&env, second, "chanel-items-1").await;
    hide_image(&env, first).await;
    let detail = designer_detail(&api, chanel).await;
    assert_eq!(detail["collections"][0]["cover"]["id"], second);
    assert_eq!(detail["collections"][0]["cover"], image(&api, second).await);
    hide_image(&env, second).await;
    let detail = designer_detail(&api, chanel).await;
    assert_eq!(detail["collections"][0]["cover"], Value::Null);
    assert_eq!(detail["cover"], Value::Null);
}

#[tokio::test]
async fn a_survivors_cover_counts_the_collections_of_merged_designers() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let survivor = seed_designer(&env, "Chanel").await;
    let (_, survivor_image) =
        collection_with_image(&env, survivor, 2026, "spring_summer", "survivor").await;
    let merged = seed_merged_designer(&env, "Chanel Paris", survivor).await;
    let (_, merged_image) =
        collection_with_image(&env, merged, 2028, "fall_winter", "merged-newer").await;
    let older_merged = seed_merged_designer(&env, "Coco Chanel", survivor).await;
    collection_with_image(&env, older_merged, 2027, "fall_winter", "merged-older").await;
    let api = Api::start(&env, &[]).await;

    let listed = designers_page(&client(), &api, KEY, 100, None).await;
    assert_eq!(
        item(&listed, survivor)["cover"]["id"],
        merged_image,
        "a newer Collection of a merged Designer wins over the survivor's: {survivor_image}"
    );

    assert_eq!(
        designer_detail(&api, survivor).await["cover"]["id"],
        merged_image,
        "the detail counts the Collections of merged Designers too"
    );
    assert_eq!(
        designer_detail(&api, merged).await["cover"]["id"],
        merged_image,
        "a merged id answers with its survivor's Cover"
    );
}

#[tokio::test]
async fn hiding_takes_the_cover_off_at_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let designer = seed_designer(&env, "Chanel").await;
    let (newest, newest_image) =
        collection_with_image(&env, designer, 2027, "fall_winter", "newest").await;

    let middle = seed_collection(
        &env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let runway = seed_image_collection(&env, middle, "runway", "middle-runway").await;
    let middle_image = seed_image_at(&env, runway, "middle-runway", 0, true).await;
    store(&env, middle_image, "middle-runway").await;
    let details = seed_image_collection(&env, middle, "details", "middle-details").await;
    let later_image = seed_image_at(&env, details, "middle-details", 1, true).await;
    store(&env, later_image, "middle-details").await;

    let (oldest, oldest_image) =
        collection_with_image(&env, designer, 2025, "cruise", "oldest").await;

    let api = Api::start(&env, &[]).await;
    let listed = designers_page(&client(), &api, KEY, 100, None).await;
    assert_eq!(item(&listed, designer)["cover"]["id"], newest_image);

    hide_collection(&env, newest).await;
    assert_eq!(
        item(
            &designers_page(&client(), &api, KEY, 100, None).await,
            designer
        )["cover"]["id"],
        middle_image,
        "hiding the newest Collection shows the next Collection's Cover"
    );

    hide_image(&env, middle_image).await;
    assert_eq!(
        designer_detail(&api, designer).await["cover"]["id"],
        later_image,
        "hiding the Cover Image shows the next Image of that Collection"
    );

    hide_image_collection(&env, details).await;
    assert_eq!(
        item(
            &designers_page(&client(), &api, KEY, 100, None).await,
            designer
        )["cover"]["id"],
        oldest_image,
        "hiding its Image Collection shows the next Collection's Cover"
    );

    hide_image(&env, oldest_image).await;
    assert_eq!(
        designer_detail(&api, designer).await["cover"],
        Value::Null,
        "no visible Collection has a Cover"
    );
    assert_eq!(
        item(
            &designers_page(&client(), &api, KEY, 100, None).await,
            designer
        )["cover"],
        Value::Null
    );

    hide_collection(&env, middle).await;
    hide_collection(&env, oldest).await;
    assert_eq!(
        designer_detail(&api, designer).await["cover"],
        Value::Null,
        "hiding every Collection leaves a null Cover"
    );
}

#[tokio::test]
async fn designers_inside_collection_and_image_items_carry_no_cover() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let designer = seed_designer(&env, "Chanel").await;
    let (collection, image_id) =
        collection_with_image(&env, designer, 2026, "spring_summer", "embedded").await;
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
    assert!(
        feed["items"][0]["collection"]["designer"]
            .get("cover")
            .is_none(),
        "the Designer inside an Image item has no cover"
    );

    assert!(
        image(&api, image_id).await["collection"]["designer"]
            .get("cover")
            .is_none(),
        "the Designer inside one Image has no cover"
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
    assert!(
        batch["items"][0]["collection"]["designer"]
            .get("cover")
            .is_none()
    );

    let collection_detail: Value = client()
        .get(api.url(&format!("/v1/collections/{collection}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/collections/{id}")
        .json()
        .await
        .expect("a JSON Collection");
    assert!(
        collection_detail["designer"].get("cover").is_none(),
        "the Designer inside a Collection item has no cover"
    );

    let designer_page = designer_detail(&api, designer).await;
    assert_eq!(
        designer_page["cover"]["id"], image_id,
        "the Designer detail itself carries its Cover: {designer_page}"
    );
    assert!(
        designer_page["collections"][0]["designer"]
            .get("cover")
            .is_none(),
        "the Designer embedded in each of its Collections has no cover"
    );
}

#[tokio::test]
async fn the_document_declares_designer_cover_as_required_and_nullable() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let document: Value = response.json().await.expect("the document is JSON");
    let schemas = &document["components"]["schemas"];

    for name in ["DesignerWithCover", "DesignerDetail"] {
        let required = schemas[name]["required"]
            .as_array()
            .unwrap_or_else(|| panic!("{name} declares its required fields"));
        assert!(
            required.iter().any(|field| field == "cover"),
            "{name} requires cover: {required:?}"
        );
        let cover = schemas[name]["properties"]["cover"].to_string();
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
        schemas["DesignerItem"]["properties"].get("cover").is_none(),
        "the Designer inside a Collection or Image item has no cover"
    );
    assert_eq!(
        schemas["DesignerList"]["properties"]["items"]["items"]["$ref"],
        "#/components/schemas/DesignerWithCover"
    );
}

//! `GET /v1/images`: the Image feed, newest Season first by default or
//! shuffled from a seed, with the Collection filters and Image Collection
//! kind, paged by cursor; Hidden and incomplete Images absent; the OpenAPI
//! document declares it.

mod harness;

use std::collections::HashSet;

use harness::{
    Api, error_code, fresh_env, hide_collection, hide_designer, hide_image, hide_image_collection,
    seed_city, seed_client, seed_collection, seed_designer, seed_image_at, seed_image_collection,
    seed_merged_collection, seed_merged_designer,
};
use reqwest::StatusCode;
use runway_storage::RenditionKind;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const KEY: &str = "runway-test-key-feed";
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

/// Seed an Image at `position` with both Renditions stored, unless `thumbnail`
/// is false.
async fn seed_stored_image(
    env: &harness::TestEnv,
    image_collection: i64,
    reference: &str,
    position: i32,
    listed: bool,
    thumbnail: bool,
) -> i64 {
    let id = seed_image_at(env, image_collection, reference, position, listed).await;
    let full = bytes(&format!("{reference} full"));
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(id),
            RenditionKind::Full,
            &full,
            FULL.0,
            FULL.1,
            CONTENT_TYPE,
        )
        .await
        .expect("store the full Rendition");
    if thumbnail {
        let thumbnail = bytes(&format!("{reference} thumbnail"));
        env.storage
            .store_rendition(
                runway_storage::ImageId::new(id),
                RenditionKind::Thumbnail,
                &thumbnail,
                THUMBNAIL.0,
                THUMBNAIL.1,
                CONTENT_TYPE,
            )
            .await
            .expect("store the thumbnail Rendition");
    }
    id
}

async fn feed_page(api: &Api, query: &str, page_size: i64, cursor: Option<&str>) -> Value {
    let mut url = format!("/v1/images?page_size={page_size}");
    if !query.is_empty() {
        url.push('&');
        url.push_str(query);
    }
    if let Some(cursor) = cursor {
        url.push_str("&cursor=");
        url.push_str(cursor);
    }
    let response = client()
        .get(api.url(&url))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET the Image feed");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "GET the Image feed answers 200: {query}"
    );
    response.json().await.expect("a JSON page of Images")
}

fn ids(page: &Value) -> Vec<i64> {
    page["items"]
        .as_array()
        .expect("a list of items")
        .iter()
        .map(|item| item["id"].as_i64().expect("an id"))
        .collect()
}

/// Every Image the feed returns when paged through with `page_size`.
async fn paged_ids(api: &Api, query: &str, page_size: i64) -> Vec<i64> {
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..100 {
        let page = feed_page(api, query, page_size, cursor.as_deref()).await;
        seen.extend(ids(&page));
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    seen
}

/// The image SHA the feed's URL names, for the shape assertion.
fn sha_from_url(url: &str) -> &str {
    url.rsplit('/').next().expect("the URL names a sha256")
}

#[tokio::test]
async fn the_newest_feed_walks_collections_newest_season_then_images_in_position_order() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let dior = seed_designer(&env, "Dior").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let milan = seed_city(&env, "Italy", "Milan").await;

    let older = seed_collection(
        &env,
        chanel,
        2024,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let middle = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "swim",
        "women",
        Some(paris),
    )
    .await;
    let newest = seed_collection(
        &env,
        dior,
        2027,
        "fall_winter",
        "haute_couture",
        "women",
        Some(milan),
    )
    .await;

    let older_runway = seed_image_collection(&env, older, "runway", "older-runway").await;
    let newest_details = seed_image_collection(&env, newest, "details", "newest-details").await;
    let middle_runway = seed_image_collection(&env, middle, "runway", "middle-runway").await;
    let newest_runway = seed_image_collection(&env, newest, "runway", "newest-runway").await;

    // Inserted out of position order, so only the position can order them.
    let newest_third = seed_stored_image(&env, newest_runway, "newest-3", 2, true, true).await;
    let older_first = seed_stored_image(&env, older_runway, "older-1", 0, true, true).await;
    let newest_first = seed_stored_image(&env, newest_runway, "newest-1", 0, true, true).await;
    let middle_first = seed_stored_image(&env, middle_runway, "middle-1", 0, true, true).await;
    let newest_second = seed_stored_image(&env, newest_runway, "newest-2", 1, true, true).await;
    let details_first = seed_stored_image(&env, newest_details, "details-1", 0, true, true).await;
    // An unlisted Image with both Renditions is still part of the feed.
    let details_unlisted =
        seed_stored_image(&env, newest_details, "details-unlisted", 1, false, true).await;

    let expected = vec![
        details_first,
        details_unlisted,
        newest_first,
        newest_second,
        newest_third,
        middle_first,
        older_first,
    ];

    let api = Api::start(&env, &[]).await;
    let seen = paged_ids(&api, "", 2).await;
    assert_eq!(
        seen, expected,
        "newest Season first, then Image Collections by id, then positions"
    );
    let unique: HashSet<i64> = seen.iter().copied().collect();
    assert_eq!(unique.len(), seen.len(), "no Image repeats");

    let page = feed_page(&api, "", 25, None).await;
    assert!(page["next_cursor"].is_null(), "one page holds them all");
    let first = &page["items"][0];
    assert_eq!(
        first,
        &json!({
            "id": details_first,
            "position": 0,
            "image_collection": {"id": newest_details, "kind": "details"},
            "collection": {
                "id": newest,
                "designer": {"id": dior, "name": "Dior"},
                "season": {"year": 2027, "term": "fall_winter"},
                "category": "haute_couture",
                "gender": "women",
                "city": {"id": milan, "name": "Milan", "country": "Italy"},
            },
            "renditions": {
                "thumbnail": {
                    "url": format!(
                        "{}/v1/renditions/{}",
                        api.base_url,
                        hex(&Sha256::digest(bytes("details-1 thumbnail")))
                    ),
                    "width": THUMBNAIL.0,
                    "height": THUMBNAIL.1,
                    "byte_size": bytes("details-1 thumbnail").len() as i64,
                    "content_type": CONTENT_TYPE,
                },
                "full": {
                    "url": format!(
                        "{}/v1/renditions/{}",
                        api.base_url,
                        hex(&Sha256::digest(bytes("details-1 full")))
                    ),
                    "width": FULL.0,
                    "height": FULL.1,
                    "byte_size": bytes("details-1 full").len() as i64,
                    "content_type": CONTENT_TYPE,
                },
            },
        }),
        "the feed returns the Image shape of the Image Collection ticket"
    );
    assert_eq!(
        sha_from_url(first["renditions"]["full"]["url"].as_str().expect("a URL")),
        hex(&Sha256::digest(bytes("details-1 full"))),
        "the Rendition URL is the sha256 of the stored bytes"
    );
}

#[tokio::test]
async fn the_shuffled_feed_is_stable_for_a_seed_and_visits_every_image_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let first = seed_collection(
        &env,
        chanel,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let second = seed_collection(
        &env,
        chanel,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let first_images = seed_image_collection(&env, first, "runway", "first-runway").await;
    let second_images = seed_image_collection(&env, second, "details", "second-details").await;

    let mut all = Vec::new();
    for index in 0..12 {
        all.push(
            seed_stored_image(
                &env,
                if index % 2 == 0 {
                    first_images
                } else {
                    second_images
                },
                &format!("shuffle-{index}"),
                index / 2,
                true,
                true,
            )
            .await,
        );
    }

    let api = Api::start(&env, &[]).await;
    let walked = paged_ids(&api, "order=shuffle&seed=7", 3).await;
    let again = paged_ids(&api, "order=shuffle&seed=7", 3).await;
    assert_eq!(walked, again, "one seed gives identical pages");
    assert_eq!(walked.len(), all.len(), "the walk ends after every Image");
    let unique: HashSet<i64> = walked.iter().copied().collect();
    assert_eq!(unique.len(), walked.len(), "no Image repeats");
    assert_eq!(
        unique,
        all.iter().copied().collect::<HashSet<_>>(),
        "the walk returns every visible Image exactly once"
    );

    let different = ids(&feed_page(&api, "order=shuffle&seed=8", 3, None).await);
    let same_seed = ids(&feed_page(&api, "order=shuffle&seed=7", 3, None).await);
    assert_ne!(
        different, same_seed,
        "another seed starts at a different place"
    );
}

#[tokio::test]
async fn the_shuffled_feed_visits_every_image_once_at_page_size_one() {
    // The walk has two regions, above the seed's start key and, after
    // wrapping, below it. A page that ends exactly on the boundary between
    // them must resume at the first row of the wrapped region; deriving the
    // continuation from the last returned row instead skips that region.
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let collection = seed_collection(
        &env,
        chanel,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection = seed_image_collection(&env, collection, "runway", "one-by-one").await;

    let mut all = Vec::new();
    for index in 0..10 {
        all.push(
            seed_stored_image(
                &env,
                image_collection,
                &format!("one-by-one-{index}"),
                index,
                true,
                true,
            )
            .await,
        );
    }

    let api = Api::start(&env, &[]).await;
    for (seed, page_size) in [(20, 1), (20, 3), (3, 1)] {
        let query = format!("order=shuffle&seed={seed}");
        let walked = paged_ids(&api, &query, page_size).await;
        assert_eq!(
            walked.len(),
            all.len(),
            "the walk ends after every Image: {query} at {page_size}"
        );
        assert_eq!(
            walked.iter().copied().collect::<HashSet<_>>(),
            all.iter().copied().collect::<HashSet<_>>(),
            "the walk returns every visible Image exactly once: {query} at {page_size}"
        );
    }
}

#[tokio::test]
async fn every_filter_narrows_the_feed_in_both_orders() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let dior = seed_designer(&env, "Dior").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let milan = seed_city(&env, "Italy", "Milan").await;

    let chanel_spring = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let chanel_fall = seed_collection(
        &env,
        chanel,
        2027,
        "fall_winter",
        "haute_couture",
        "men",
        Some(milan),
    )
    .await;
    let dior_spring = seed_collection(
        &env,
        dior,
        2026,
        "spring_summer",
        "swim",
        "women",
        Some(paris),
    )
    .await;

    let chanel_spring_runway =
        seed_image_collection(&env, chanel_spring, "runway", "chanel-spring-runway").await;
    let chanel_spring_details =
        seed_image_collection(&env, chanel_spring, "details", "chanel-spring-details").await;
    let chanel_fall_runway =
        seed_image_collection(&env, chanel_fall, "runway", "chanel-fall-runway").await;
    let dior_spring_runway =
        seed_image_collection(&env, dior_spring, "runway", "dior-spring-runway").await;

    let chanel_spring_image =
        seed_stored_image(&env, chanel_spring_runway, "chanel-spring", 0, true, true).await;
    let chanel_details_image =
        seed_stored_image(&env, chanel_spring_details, "chanel-details", 0, true, true).await;
    let chanel_fall_image =
        seed_stored_image(&env, chanel_fall_runway, "chanel-fall", 0, true, true).await;
    let dior_image =
        seed_stored_image(&env, dior_spring_runway, "dior-spring", 0, true, true).await;

    let api = Api::start(&env, &[]).await;
    let all = [
        chanel_spring_image,
        chanel_details_image,
        chanel_fall_image,
        dior_image,
    ];

    for order in ["", "order=newest", "order=shuffle&seed=11"] {
        let seen = paged_ids(&api, order, 2).await;
        assert_eq!(
            seen.iter().copied().collect::<HashSet<_>>(),
            all.iter().copied().collect::<HashSet<_>>(),
            "the unfiltered feed holds every Image: {order}"
        );

        for (filter, expected) in [
            (
                format!("designer={chanel}"),
                vec![chanel_spring_image, chanel_details_image, chanel_fall_image],
            ),
            (
                "season_year=2027".to_string(),
                vec![chanel_spring_image, chanel_details_image, chanel_fall_image],
            ),
            (
                "season_term=fall_winter".to_string(),
                vec![chanel_fall_image],
            ),
            (
                "category=haute_couture".to_string(),
                vec![chanel_fall_image],
            ),
            ("gender=men".to_string(), vec![chanel_fall_image]),
            (
                format!("city={paris}"),
                vec![chanel_spring_image, chanel_details_image, dior_image],
            ),
            ("kind=details".to_string(), vec![chanel_details_image]),
            (
                format!(
                    "designer={chanel}&season_year=2027&season_term=fall_winter&category=haute_couture&gender=men&city={milan}&kind=runway"
                ),
                vec![chanel_fall_image],
            ),
        ] {
            let query = if order.is_empty() {
                filter.clone()
            } else {
                format!("{order}&{filter}")
            };
            let seen = paged_ids(&api, &query, 2).await;
            let unique: HashSet<i64> = seen.iter().copied().collect();
            assert_eq!(unique.len(), seen.len(), "no Image repeats: {query}");
            assert_eq!(
                unique,
                expected.iter().copied().collect::<HashSet<_>>(),
                "{query}"
            );
        }
    }
}

#[tokio::test]
async fn hidden_and_incomplete_images_never_appear_in_either_order() {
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
    let visible_images =
        seed_image_collection(&env, visible_collection, "runway", "visible-runway").await;
    let visible = seed_stored_image(&env, visible_images, "visible", 0, true, true).await;
    let hidden_image = seed_stored_image(&env, visible_images, "hidden-image", 1, true, true).await;
    hide_image(&env, hidden_image).await;
    let missing_thumbnail =
        seed_stored_image(&env, visible_images, "missing-thumbnail", 2, true, false).await;

    let hidden_image_collection =
        seed_image_collection(&env, visible_collection, "details", "hidden-details").await;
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
    let under_hidden_collection_images =
        seed_image_collection(&env, hidden_collection, "lookbook", "hidden-lookbook").await;
    let under_hidden_collection = seed_stored_image(
        &env,
        under_hidden_collection_images,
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
        seed_image_collection(&env, under_hidden_designer, "backstage", "hidden-backstage").await;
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
    for order in ["", "order=shuffle&seed=3"] {
        let seen = paged_ids(&api, order, 2).await;
        assert_eq!(seen, vec![visible], "only the visible Image: {order}");
        for absent in [
            hidden_image,
            missing_thumbnail,
            under_hidden_image_collection,
            under_hidden_collection,
            under_hidden_designer_image,
        ] {
            assert!(!seen.contains(&absent), "Image {absent} is absent: {order}");
        }
    }
}

#[tokio::test]
async fn merged_collections_and_designers_resolve_to_their_survivors_in_both_orders() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let coco = seed_merged_designer(&env, "Coco", chanel).await;
    let paris = seed_city(&env, "France", "Paris").await;
    let survivor = seed_collection(
        &env,
        chanel,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let older = seed_collection(
        &env,
        chanel,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    // A Collection of the merged Designer, merged into the survivor: its
    // Images are the survivor's, after the survivor's own Image Collection.
    let merged = seed_merged_collection(&env, coco, survivor).await;
    let survivor_runway = seed_image_collection(&env, survivor, "runway", "survivor-runway").await;
    let merged_details = seed_image_collection(&env, merged, "details", "merged-details").await;
    let older_runway = seed_image_collection(&env, older, "runway", "older-runway").await;
    let survivor_first =
        seed_stored_image(&env, survivor_runway, "survivor-0", 0, true, true).await;
    let survivor_second =
        seed_stored_image(&env, survivor_runway, "survivor-1", 1, true, true).await;
    let merged_first = seed_stored_image(&env, merged_details, "merged-0", 0, true, true).await;
    let merged_second = seed_stored_image(&env, merged_details, "merged-1", 1, true, true).await;
    let older_first = seed_stored_image(&env, older_runway, "older-0", 0, true, true).await;
    let expected = vec![
        survivor_first,
        survivor_second,
        merged_first,
        merged_second,
        older_first,
    ];

    let api = Api::start(&env, &[]).await;
    for query in [
        "",
        &format!("designer={chanel}"),
        &format!("designer={coco}"),
    ] {
        assert_eq!(
            paged_ids(&api, query, 2).await,
            expected,
            "the merged Collection's Images follow the survivor's own: {query:?}"
        );
        let shuffle = if query.is_empty() {
            "order=shuffle&seed=5".to_string()
        } else {
            format!("order=shuffle&seed=5&{query}")
        };
        let mut shuffled = paged_ids(&api, &shuffle, 2).await;
        shuffled.sort_unstable();
        let mut all = expected.clone();
        all.sort_unstable();
        assert_eq!(shuffled, all, "the shuffle visits each once: {query:?}");
    }

    let city = format!("city={paris}");
    let in_paris = paged_ids(&api, &city, 2).await;
    assert_eq!(in_paris, expected[..4], "the survivor's City counts");

    for query in ["", "order=shuffle&seed=5"] {
        let page = feed_page(&api, query, 25, None).await;
        let item = page["items"]
            .as_array()
            .expect("a list of items")
            .iter()
            .find(|item| item["id"] == merged_first)
            .expect("the merged Collection's Image is listed");
        assert_eq!(
            item["image_collection"],
            json!({"id": merged_details, "kind": "details"}),
            "{query:?}"
        );
        assert_eq!(
            item["collection"],
            json!({
                "id": survivor,
                "designer": {"id": chanel, "name": "Chanel"},
                "season": {"year": 2027, "term": "fall_winter"},
                "category": "ready_to_wear",
                "gender": "women",
                "city": {"id": paris, "name": "Paris", "country": "France"},
            }),
            "the item shows the survivor Collection and Designer: {query:?}"
        );
    }
}

#[tokio::test]
async fn the_feed_follows_every_change_to_what_it_shows() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let designer = seed_designer(&env, "Chanel").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let collection = seed_collection(
        &env,
        designer,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let runway = seed_image_collection(&env, collection, "runway", "runway").await;
    let first = seed_stored_image(&env, runway, "first", 0, true, true).await;
    let second = seed_stored_image(&env, runway, "second", 1, true, true).await;
    // Short of its thumbnail, so it is not in the feed yet.
    let third = seed_stored_image(&env, runway, "third", 2, true, false).await;

    let api = Api::start(&env, &[]).await;
    let names = |page: &Value| -> Vec<(String, String)> {
        page["items"]
            .as_array()
            .expect("a list of items")
            .iter()
            .map(|item| {
                (
                    item["collection"]["designer"]["name"]
                        .as_str()
                        .expect("a Designer name")
                        .to_string(),
                    item["collection"]["city"]["name"]
                        .as_str()
                        .expect("a City name")
                        .to_string(),
                )
            })
            .collect()
    };
    for query in ["", "order=shuffle&seed=3"] {
        let mut seen = paged_ids(&api, query, 2).await;
        seen.sort_unstable();
        assert_eq!(
            seen,
            vec![first, second],
            "the incomplete Image is absent: {query:?}"
        );
    }

    // A rename of the Designer and of the City shows at once.
    sqlx::query("UPDATE designer SET name = 'Coco Chanel' WHERE id = $1")
        .bind(designer)
        .execute(&env.pool)
        .await
        .expect("rename the Designer");
    sqlx::query("UPDATE city SET name = 'Paris 8e' WHERE id = $1")
        .bind(paris)
        .execute(&env.pool)
        .await
        .expect("rename the City");
    for query in ["", "order=shuffle&seed=3"] {
        let page = feed_page(&api, query, 25, None).await;
        assert_eq!(
            names(&page),
            vec![("Coco Chanel".to_string(), "Paris 8e".to_string()); 2],
            "{query:?}"
        );
    }

    // The thumbnail arrives: the Image joins the feed in position order.
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(third),
            RenditionKind::Thumbnail,
            &bytes("third thumbnail"),
            THUMBNAIL.0,
            THUMBNAIL.1,
            CONTENT_TYPE,
        )
        .await
        .expect("store the missing thumbnail");
    assert_eq!(paged_ids(&api, "", 2).await, vec![first, second, third]);

    // A new position moves it; the cursor of a page still resumes after it.
    sqlx::query("UPDATE image SET position = 5 WHERE id = $1")
        .bind(second)
        .execute(&env.pool)
        .await
        .expect("move the Image");
    assert_eq!(paged_ids(&api, "", 2).await, vec![first, third, second]);

    // Hiding the Image Collection withdraws its Images; unhiding offers them back.
    hide_image_collection(&env, runway).await;
    assert!(paged_ids(&api, "", 2).await.is_empty());
    sqlx::query("DELETE FROM image_collection_hidden WHERE image_collection_id = $1")
        .bind(runway)
        .execute(&env.pool)
        .await
        .expect("unhide the Image Collection");
    assert_eq!(paged_ids(&api, "", 2).await, vec![first, third, second]);

    // The City filter follows the City being cleared.
    let in_paris = format!("city={paris}");
    assert_eq!(paged_ids(&api, &in_paris, 2).await.len(), 3);
    sqlx::query("DELETE FROM collection_city WHERE collection_id = $1")
        .bind(collection)
        .execute(&env.pool)
        .await
        .expect("clear the City");
    assert!(paged_ids(&api, &in_paris, 2).await.is_empty());
}

#[tokio::test]
async fn the_document_declares_the_image_feed() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let document: Value = response.json().await.expect("the document is JSON");

    let feed = &document["paths"]["/v1/images"]["get"];
    assert!(!feed.is_null(), "the document declares the Image feed");
    let parameters = feed["parameters"]
        .as_array()
        .expect("the feed declares its query parameters");
    for name in [
        "order",
        "seed",
        "page_size",
        "cursor",
        "designer",
        "season_year",
        "season_term",
        "category",
        "gender",
        "city",
        "kind",
    ] {
        assert!(
            parameters
                .iter()
                .any(|p| p["name"] == name && p["in"] == "query"),
            "the feed declares the {name} query parameter: {parameters:?}"
        );
    }
    for status in ["200", "400", "401", "500"] {
        assert!(
            !feed["responses"][status].is_null(),
            "the feed declares the {status} response"
        );
    }
    assert_eq!(
        feed["responses"]["200"]["content"]["application/json"]["schema"]["$ref"],
        "#/components/schemas/ImageList",
        "the feed returns a page of the Image shape"
    );
}

#[tokio::test]
async fn a_bad_order_seed_or_cursor_answers_400_with_the_json_error_shape() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let api = Api::start(&env, &[]).await;

    for (query, code) in [
        ("order=sideways", "invalid_order"),
        ("order=shuffle", "invalid_seed"),
        ("order=shuffle&seed=abc", "invalid_seed"),
        ("order=shuffle&seed=-1", "invalid_seed"),
        ("cursor=not-a-cursor", "invalid_cursor"),
        ("designer=abc", "invalid_filter"),
        ("kind=portrait", "invalid_filter"),
    ] {
        let response = client()
            .get(api.url(&format!("/v1/images?{query}")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET the Image feed with a bad value");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{query}");
        assert_eq!(error_code(response).await, code, "{query}");
    }
}

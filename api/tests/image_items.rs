//! Image item, Cover and Rendition URL serialisation: exact bytes, field
//! order, a null Cover, an Image without a City, a public URL with and without
//! a trailing slash, and an empty page.

mod harness;

use harness::{
    Api, TestEnv, fresh_env, seed_client, seed_collection, seed_designer, seed_image_at,
    seed_image_collection,
};
use reqwest::StatusCode;
use runway_storage::{ImageId, RenditionKind};
use sha2::{Digest, Sha256};

const KEY: &str = "runway-test-key-image-items";
const CONTENT_TYPE: &str = "image/jpeg";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn store_renditions(env: &TestEnv, image_id: i64, label: &str) -> (String, i64, String, i64) {
    let mut stored = Vec::new();
    for (kind, width, height) in [
        (RenditionKind::Thumbnail, 320, 480),
        (RenditionKind::Full, 1600, 2400),
    ] {
        let bytes = format!("{label} {kind:?} jpeg bytes").into_bytes();
        let sha = hex(&Sha256::digest(&bytes));
        let size = bytes.len() as i64;
        env.storage
            .store_rendition(
                ImageId::new(image_id),
                kind,
                &bytes,
                width,
                height,
                CONTENT_TYPE,
            )
            .await
            .expect("store a Rendition");
        stored.push((sha, size, width, height));
    }
    let full = stored.pop().expect("the full Rendition");
    let thumbnail = stored.pop().expect("the thumbnail Rendition");
    assert_eq!(
        (thumbnail.2, thumbnail.3),
        (320, 480),
        "thumbnail dimensions",
    );
    assert_eq!((full.2, full.3), (1600, 2400), "full dimensions");
    (thumbnail.0, thumbnail.1, full.0, full.1)
}

async fn seeded_image(env: &TestEnv) -> (i64, i64, i64, i64) {
    let designer = seed_designer(env, "Chanel").await;
    let collection = seed_collection(
        env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection = seed_image_collection(env, collection, "runway", "runway-1").await;
    let image = seed_image_at(env, image_collection, "runway-1-0", 0, true).await;
    (designer, collection, image_collection, image)
}

#[tokio::test]
async fn an_image_without_a_city_is_byte_for_byte_the_expected_json() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let (designer, collection, image_collection, image) = seeded_image(&env).await;
    let (thumbnail_sha, thumbnail_size, full_sha, full_size) =
        store_renditions(&env, image, "no-city").await;
    let api = Api::start(&env, &[]).await;

    let response = reqwest::Client::new()
        .get(api.url(&format!("/v1/images/{image}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/images/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.text().await.expect("the response body");
    let base = &api.base_url;
    let expected = format!(
        "{{\"id\":{image},\"position\":0,\"image_collection\":{{\"id\":{image_collection},\"kind\":\"runway\"}},"
    ) + &format!(
        "\"collection\":{{\"id\":{collection},\"designer\":{{\"id\":{designer},\"name\":\"Chanel\"}},"
    ) + "\"season\":{\"year\":2026,\"term\":\"spring_summer\"},\"category\":\"ready_to_wear\",\"gender\":\"women\",\"city\":null}},"
        + &format!(
            "\"renditions\":{{\"thumbnail\":{{\"url\":\"{base}/v1/renditions/{thumbnail_sha}\",\"width\":320,\"height\":480,\"byte_size\":{thumbnail_size},\"content_type\":\"image/jpeg\"}},"
        )
        + &format!(
            "\"full\":{{\"url\":\"{base}/v1/renditions/{full_sha}\",\"width\":1600,\"height\":2400,\"byte_size\":{full_size},\"content_type\":\"image/jpeg\"}}}}}}",
        );
    assert_eq!(body, expected, "field order and every byte stay the same");
}

#[tokio::test]
async fn a_null_cover_is_serialised_as_null() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let plain = seed_designer(&env, "Plain House").await;
    let api = Api::start(&env, &[]).await;

    let response = reqwest::Client::new()
        .get(api.url("/v1/designers"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/designers");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.text().await.expect("the response body"),
        format!(
            "{{\"items\":[{{\"id\":{plain},\"name\":\"Plain House\",\"cover\":null}}],\"next_cursor\":null}}"
        )
    );
}

#[tokio::test]
async fn a_public_url_with_a_trailing_slash_gives_the_same_urls() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let (_, _, _, image) = seeded_image(&env).await;
    let (thumbnail_sha, _, _, _) = store_renditions(&env, image, "slash").await;
    let bare = Api::start(&env, &[]).await;
    let slashed = Api::start_with_public_url(&env, &[], |url| format!("{url}/")).await;
    let client = reqwest::Client::new();

    let body = |api: &Api| {
        let client = client.clone();
        let url = api.url(&format!("/v1/images/{image}"));
        async move {
            let response = client
                .get(url)
                .bearer_auth(KEY)
                .send()
                .await
                .expect("GET /v1/images/{id}");
            assert_eq!(response.status(), StatusCode::OK);
            response.text().await.expect("the response body")
        }
    };
    let bare_body = body(&bare).await;
    let slashed_body = body(&slashed).await;
    assert_eq!(
        slashed_body.replace(&slashed.base_url, "BASE"),
        bare_body.replace(&bare.base_url, "BASE"),
        "a trailing slash on the public URL changes nothing"
    );
    for (api, body) in [(&bare, &bare_body), (&slashed, &slashed_body)] {
        assert!(
            body.contains(&format!(
                "\"url\":\"{}/v1/renditions/{thumbnail_sha}\"",
                api.base_url
            )),
            "the Rendition URL has one slash: {body}"
        );
    }
}

#[tokio::test]
async fn an_empty_page_is_an_empty_items_list_and_a_null_cursor() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    for path in ["/v1/images", "/v1/designers", "/v1/collections"] {
        let response = client
            .get(api.url(path))
            .bearer_auth(KEY)
            .send()
            .await
            .unwrap_or_else(|_| panic!("GET {path}"));
        assert_eq!(response.status(), StatusCode::OK, "GET {path}");
        assert_eq!(
            response.text().await.expect("the response body"),
            "{\"items\":[],\"next_cursor\":null}",
            "GET {path} serialises an empty page"
        );
    }
}

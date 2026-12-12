//! `GET /v1/seasons`: the Seasons that have a visible Collection, newest first,
//! unpaged, with the API key, and declared in the OpenAPI document.

mod harness;

use harness::{
    Api, error_code, fresh_env, seed_client, seed_collection, seed_designer,
    seed_hidden_collection, seed_hidden_designer, seed_merged_collection,
};
use reqwest::StatusCode;
use serde_json::Value;

const KEY: &str = "runway-test-key-seasons";

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn seasons(api: &Api) -> Value {
    let response = client()
        .get(api.url("/v1/seasons"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/seasons");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "GET /v1/seasons answers 200"
    );
    response.json().await.expect("a JSON list of Seasons")
}

#[tokio::test]
async fn the_visible_seasons_are_newest_first_and_each_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let dior = seed_designer(&env, "Dior").await;

    seed_collection(
        &env,
        chanel,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    // The same Season twice, for two Designers, is still one item.
    seed_collection(
        &env,
        chanel,
        2025,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_collection(&env, dior, 2025, "fall_winter", "swim", "men", None).await;
    seed_collection(
        &env,
        chanel,
        2025,
        "prefall",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_collection(
        &env,
        chanel,
        2025,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_collection(&env, chanel, 2025, "cruise", "ready_to_wear", "women", None).await;
    seed_collection(
        &env,
        chanel,
        2025,
        "year_only",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_collection(
        &env,
        dior,
        2024,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let api = Api::start(&env, &[]).await;
    let page = seasons(&api).await;

    assert_eq!(
        page["items"],
        serde_json::json!([
            {"year": 2026, "term": "spring_summer"},
            {"year": 2025, "term": "fall_winter"},
            {"year": 2025, "term": "prefall"},
            {"year": 2025, "term": "spring_summer"},
            {"year": 2025, "term": "cruise"},
            {"year": 2025, "term": "year_only"},
            {"year": 2024, "term": "spring_summer"},
        ]),
        "newest first: year, then term in the schema's order, descending"
    );
    assert!(page["next_cursor"].is_null(), "the list is unpaged");
}

#[tokio::test]
async fn a_hidden_merged_or_hidden_designers_season_is_absent_and_unhiding_restores_it() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;

    let hidden = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_hidden_collection(&env, hidden).await;

    let hidden_designer = seed_hidden_designer(&env, "Hidden House").await;
    seed_collection(
        &env,
        hidden_designer,
        2026,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let survivor = seed_collection(
        &env,
        chanel,
        2025,
        "prefall",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    // A merged Collection's Season, 1999, must not be listed.
    seed_merged_collection(&env, chanel, survivor).await;

    let last = seed_collection(&env, chanel, 2024, "cruise", "ready_to_wear", "women", None).await;
    seed_hidden_collection(&env, last).await;

    let api = Api::start(&env, &[]).await;
    assert_eq!(
        seasons(&api).await["items"],
        serde_json::json!([{"year": 2025, "term": "prefall"}]),
        "only the Season of a visible Collection"
    );

    sqlx::query("DELETE FROM collection_hidden WHERE collection_id = $1")
        .bind(last)
        .execute(&env.pool)
        .await
        .expect("unhide the Collection");

    assert_eq!(
        seasons(&api).await["items"],
        serde_json::json!([
            {"year": 2025, "term": "prefall"},
            {"year": 2024, "term": "cruise"},
        ]),
        "unhiding a Season's last visible Collection brings it back"
    );
}

#[tokio::test]
async fn without_a_valid_api_key_the_list_answers_401() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;

    for key in [None, Some("not-a-key")] {
        let mut request = client().get(api.url("/v1/seasons"));
        if let Some(key) = key {
            request = request.bearer_auth(key);
        }
        let response = request.send().await.expect("GET /v1/seasons without a key");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(error_code(response).await, "unauthorized");
    }
}

#[tokio::test]
async fn the_document_declares_the_seasons_route_and_its_body() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    assert_eq!(response.status(), StatusCode::OK);
    let document: Value = response.json().await.expect("the document is JSON");

    let operation = &document["paths"]["/v1/seasons"]["get"];
    assert!(!operation.is_null(), "the document declares /v1/seasons");
    for status in ["200", "401", "500"] {
        assert!(
            !operation["responses"][status].is_null(),
            "the path declares the {status} response"
        );
    }

    let list = &document["components"]["schemas"]["SeasonList"];
    assert_eq!(
        list["properties"]["items"]["type"], "array",
        "the 200 body holds a list of Seasons"
    );
    assert_eq!(
        list["properties"]["items"]["items"]["$ref"], "#/components/schemas/SeasonItem",
        "each item is the API's Season item"
    );
    assert!(
        !list["properties"]["next_cursor"].is_null(),
        "the body carries next_cursor"
    );
}

//! `GET /v1/designers?q=` and `GET /v1/designers/{id}`: typo-tolerant search,
//! one Designer with its Collections, a merged id resolving to its survivor,
//! Hidden records absent, and the JSON errors.

mod harness;

use harness::{
    Api, designer_search_page, error_code, fresh_env, hide_collection, hide_designer, seed_city,
    seed_client, seed_collection, seed_designer, seed_hidden_designer, seed_merged_collection,
    seed_merged_designer,
};
use reqwest::StatusCode;
use serde_json::{Value, json};

const KEY: &str = "runway-test-key-2";

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

#[tokio::test]
async fn a_misspelt_query_finds_the_designer_first() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    seed_designer(&env, "Adele").await;
    seed_designer(&env, "Dior").await;
    seed_designer(&env, "Gucci").await;
    let api = Api::start(&env, &[]).await;

    let page = designer_search_page(&client(), &api, KEY, "chanell", 25, None).await;
    assert_eq!(
        page["items"][0],
        json!({"id": chanel, "name": "Chanel", "cover": null}),
        "the closest name comes first: {page}"
    );
    assert!(
        page["next_cursor"].is_null(),
        "one page holds every Designer: {page}"
    );
}

#[tokio::test]
async fn a_search_is_paged_by_cursor_without_repeats_or_gaps() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let mut seeded = Vec::new();
    for name in ["Chanel", "Channel", "Chanel Paris", "Coco Chanel", "Dior"] {
        seeded.push(seed_designer(&env, name).await);
    }
    let api = Api::start(&env, &[]).await;
    let client = client();

    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..10 {
        let page = designer_search_page(&client, &api, KEY, "chanel", 2, cursor.as_deref()).await;
        for item in page["items"].as_array().expect("a list of items") {
            seen.push(item["id"].as_i64().expect("an id"));
        }
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }

    let unique: std::collections::HashSet<i64> = seen.iter().copied().collect();
    assert_eq!(
        unique,
        seeded.iter().copied().collect(),
        "every Designer once: {seen:?}"
    );
    assert_eq!(seen.len(), seeded.len(), "no Designer repeats: {seen:?}");

    let response = client
        .get(api.url("/v1/designers?q=chanel&cursor=not-a-cursor"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("a search with a bad cursor");
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(error_code(response).await, "invalid_cursor");
}

#[tokio::test]
async fn a_designer_comes_with_its_visible_collections_newest_season_first() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let fall = seed_collection(
        &env,
        chanel,
        2024,
        "fall_winter",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let spring = seed_collection(
        &env,
        chanel,
        2024,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let older = seed_collection(&env, chanel, 1999, "cruise", "haute_couture", "men", None).await;
    let hidden = seed_collection(
        &env,
        chanel,
        2025,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    hide_collection(&env, hidden).await;

    let merged = seed_merged_designer(&env, "Chanel Paris", chanel).await;
    let merged_collection = seed_collection(
        &env,
        merged,
        2022,
        "prefall",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let api = Api::start(&env, &[]).await;
    let body = designer_detail(&client(), &api, &chanel.to_string()).await;
    assert_eq!(
        body,
        json!({
            "id": chanel,
            "name": "Chanel",
            "cover": null,
            "collections": [
                {
                    "id": fall,
                    "designer": {"id": chanel, "name": "Chanel"},
                    "season": {"year": 2024, "term": "fall_winter"},
                    "category": "ready_to_wear",
                    "gender": "women",
                    "city": {"id": paris, "name": "Paris", "country": "France"},
                    "cover": null,
                },
                {
                    "id": spring,
                    "designer": {"id": chanel, "name": "Chanel"},
                    "season": {"year": 2024, "term": "spring_summer"},
                    "category": "ready_to_wear",
                    "gender": "women",
                    "city": null,
                    "cover": null,
                },
                {
                    "id": merged_collection,
                    "designer": {"id": chanel, "name": "Chanel"},
                    "season": {"year": 2022, "term": "prefall"},
                    "category": "ready_to_wear",
                    "gender": "women",
                    "city": null,
                    "cover": null,
                },
                {
                    "id": older,
                    "designer": {"id": chanel, "name": "Chanel"},
                    "season": {"year": 1999, "term": "cruise"},
                    "category": "haute_couture",
                    "gender": "men",
                    "city": null,
                    "cover": null,
                },
            ],
        })
    );
}

#[tokio::test]
async fn a_merged_designers_id_answers_with_its_survivor() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let survivor = seed_designer(&env, "Chanel").await;
    let survivor_collection = seed_collection(
        &env,
        survivor,
        2024,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let merged = seed_merged_designer(&env, "Chanel Paris", survivor).await;
    let merged_collection = seed_collection(
        &env,
        merged,
        2023,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let api = Api::start(&env, &[]).await;

    let body = designer_detail(&client(), &api, &merged.to_string()).await;
    assert_eq!(body["id"], survivor, "the survivor's id is in the body");
    assert_eq!(body["name"], "Chanel");
    let ids: Vec<i64> = body["collections"]
        .as_array()
        .expect("the Collections")
        .iter()
        .map(|collection| collection["id"].as_i64().expect("a Collection id"))
        .collect();
    assert_eq!(ids, [survivor_collection, merged_collection]);
}

#[tokio::test]
async fn a_rename_of_the_survivor_shows_on_the_next_request_through_every_merged_id() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let survivor = seed_designer(&env, "Chanel").await;
    let merged = seed_merged_designer(&env, "Chanel Paris", survivor).await;
    let deeper = seed_merged_designer(&env, "Chanel Rive Gauche", merged).await;
    let api = Api::start(&env, &[]).await;
    let client = client();
    let name = |id: i64| {
        let (client, api) = (&client, &api);
        async move { designer_detail(client, api, &id.to_string()).await["name"].clone() }
    };
    assert_eq!(name(deeper).await, "Chanel");

    sqlx::query("UPDATE designer SET name = 'House of Chanel' WHERE id = $1")
        .bind(survivor)
        .execute(&env.pool)
        .await
        .expect("rename the survivor");
    for id in [survivor, merged, deeper] {
        assert_eq!(name(id).await, "House of Chanel", "id {id}");
    }

    // A merged Designer's own name is never shown.
    sqlx::query("UPDATE designer SET name = 'Elsewhere' WHERE id = $1")
        .bind(merged)
        .execute(&env.pool)
        .await
        .expect("rename the merged Designer");
    assert_eq!(name(deeper).await, "House of Chanel");
}

#[tokio::test]
async fn a_rename_that_overlaps_a_merge_leaves_no_stale_name() {
    let env = fresh_env().await;
    let survivor = seed_designer(&env, "Chanel").await;
    let other = seed_designer(&env, "Chanel Paris").await;

    // The Merge is open and holds its tree's lock; the rename starts, and its
    // trigger must wait for the Merge instead of missing the rows it wrote.
    let mut merge = env.pool.begin().await.expect("begin the Merge");
    sqlx::query("UPDATE designer SET merged_into_id = $1 WHERE id = $2")
        .bind(survivor)
        .bind(other)
        .execute(&mut *merge)
        .await
        .expect("merge the Designer");
    let pool = env.pool.clone();
    let rename = tokio::spawn(async move {
        sqlx::query("UPDATE designer SET name = 'House of Chanel' WHERE id = $1")
            .bind(survivor)
            .execute(&pool)
            .await
            .expect("rename the survivor");
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    merge.commit().await.expect("commit the Merge");
    rename.await.expect("the rename finishes");

    let name: String = sqlx::query_scalar(
        "SELECT survivor_name::text FROM visible_designer WHERE designer_id = $1",
    )
    .bind(other)
    .fetch_one(&env.pool)
    .await
    .expect("the merged Designer's row");
    assert_eq!(name, "House of Chanel");
}

/// The ids of the Collections in a Designer's detail, in order.
fn collection_ids(body: &Value) -> Vec<i64> {
    body["collections"]
        .as_array()
        .expect("the Collections")
        .iter()
        .map(|collection| collection["id"].as_i64().expect("a Collection id"))
        .collect()
}

#[tokio::test]
async fn a_deep_merge_chain_and_a_merged_collection_answer_through_the_survivors() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let survivor = seed_designer(&env, "Chanel").await;
    let middle = seed_merged_designer(&env, "Chanel Paris", survivor).await;
    let leaf = seed_merged_designer(&env, "Chanel Paris Atelier", middle).await;
    let other = seed_designer(&env, "Other House").await;
    let own = seed_collection(
        &env,
        survivor,
        2024,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let leaf_collection = seed_collection(
        &env,
        leaf,
        2023,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    // A Collection of the leaf merged into another Designer's Collection is
    // listed through its survivor, which is the row that Designer's page shows.
    let elsewhere = seed_collection(
        &env,
        other,
        2021,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let merged_away = seed_merged_collection(&env, leaf, elsewhere).await;
    let api = Api::start(&env, &[]).await;
    let client = client();

    for id in [survivor, middle, leaf] {
        let body = designer_detail(&client, &api, &id.to_string()).await;
        assert_eq!(body["id"], survivor, "id {id} answers with the survivor");
        assert_eq!(
            collection_ids(&body),
            [own, leaf_collection, elsewhere],
            "id {id}"
        );
    }
    // The Collection merged away is never listed; its survivor is, once.
    assert!(
        !collection_ids(&designer_detail(&client, &api, &leaf.to_string()).await)
            .contains(&merged_away)
    );
    // The other Designer lists its own Collection, and not the leaf's.
    let body = designer_detail(&client, &api, &other.to_string()).await;
    assert_eq!(collection_ids(&body), [elsewhere]);
}

#[tokio::test]
async fn a_hide_unhide_merge_and_unmerge_take_effect_on_the_next_request() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let survivor = seed_designer(&env, "Chanel").await;
    let other = seed_designer(&env, "Other House").await;
    let own = seed_collection(
        &env,
        survivor,
        2024,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let theirs = seed_collection(
        &env,
        other,
        2020,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let api = Api::start(&env, &[]).await;
    let client = client();
    let ids = |id: i64| {
        let (client, api) = (&client, &api);
        async move { collection_ids(&designer_detail(client, api, &id.to_string()).await) }
    };

    assert_eq!(ids(survivor).await, [own]);

    // A Merge brings the other Designer's Collections in, and its id answers
    // with the survivor.
    sqlx::query("UPDATE designer SET merged_into_id = $1 WHERE id = $2")
        .bind(survivor)
        .bind(other)
        .execute(&env.pool)
        .await
        .expect("merge the Designer");
    assert_eq!(ids(survivor).await, [own, theirs]);
    assert_eq!(ids(other).await, [own, theirs]);

    // An Unmerge takes them out again.
    sqlx::query("UPDATE designer SET merged_into_id = NULL WHERE id = $1")
        .bind(other)
        .execute(&env.pool)
        .await
        .expect("unmerge the Designer");
    assert_eq!(ids(survivor).await, [own]);
    assert_eq!(ids(other).await, [theirs]);

    // A Hide of one Collection drops only it; an Unhide brings it back.
    hide_collection(&env, own).await;
    assert_eq!(ids(survivor).await, Vec::<i64>::new());
    sqlx::query("DELETE FROM collection_hidden WHERE collection_id = $1")
        .bind(own)
        .execute(&env.pool)
        .await
        .expect("unhide the Collection");
    assert_eq!(ids(survivor).await, [own]);

    // A Hide of the Designer is a 404, and an Unhide answers again.
    hide_designer(&env, survivor).await;
    let response = client
        .get(api.url(&format!("/v1/designers/{survivor}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/designers/{id}");
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    sqlx::query("DELETE FROM designer_hidden WHERE designer_id = $1")
        .bind(survivor)
        .execute(&env.pool)
        .await
        .expect("unhide the Designer");
    assert_eq!(ids(survivor).await, [own]);
}

#[tokio::test]
async fn a_designer_with_no_collection_answers() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let bare = seed_designer(&env, "Bare House").await;
    let api = Api::start(&env, &[]).await;

    // A new connection's first request counts one more statement than the
    // later ones, so count the second request.
    let mut response = None;
    for _ in 0..2 {
        response = Some(
            client()
                .get(api.url(&format!("/v1/designers/{bare}")))
                .bearer_auth(KEY)
                .send()
                .await
                .expect("GET /v1/designers/{id}"),
        );
    }
    let response = response.expect("a response");
    assert_eq!(response.status(), StatusCode::OK);
    // The API key check and one statement for the Designer and its
    // Collections.
    let timing = response
        .headers()
        .get("server-timing")
        .expect("a Server-Timing header")
        .to_str()
        .expect("ASCII")
        .to_string();
    assert!(
        timing.contains("desc=\"2 statements\""),
        "two statements: {timing}"
    );
    let body: Value = response.json().await.expect("the Designer as JSON");
    assert_eq!(
        body,
        json!({"id": bare, "name": "Bare House", "cover": null, "collections": []})
    );
}

#[tokio::test]
async fn an_unknown_a_hidden_or_a_merged_into_hidden_id_answers_404() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let hidden = seed_hidden_designer(&env, "Hidden House").await;
    let survivor = seed_designer(&env, "Survivor House").await;
    let merged_into_hidden = seed_merged_designer(&env, "Merged House", survivor).await;
    hide_designer(&env, survivor).await;
    let api = Api::start(&env, &[]).await;
    let client = client();

    for id in [
        "999999".to_string(),
        hidden.to_string(),
        merged_into_hidden.to_string(),
        "not-a-number".to_string(),
    ] {
        let response = client
            .get(api.url(&format!("/v1/designers/{id}")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET /v1/designers/{id}");
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "id {id}");
        assert_eq!(error_code(response).await, "not_found", "id {id}");
    }
}

#[tokio::test]
async fn the_designer_detail_needs_a_key() {
    let env = fresh_env().await;
    let designer = seed_designer(&env, "Chanel").await;
    let api = Api::start(&env, &[]).await;

    let response = client()
        .get(api.url(&format!("/v1/designers/{designer}")))
        .send()
        .await
        .expect("a request with no key");
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(error_code(response).await, "unauthorized");
}

#[tokio::test]
async fn the_openapi_document_declares_search_and_one_designer() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let document: Value = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json")
        .json()
        .await
        .expect("the document is JSON");

    let search = &document["paths"]["/v1/designers"]["get"];
    let parameters = search["parameters"]
        .as_array()
        .expect("the search declares its query parameters");
    for name in ["q", "page_size", "cursor"] {
        assert!(
            parameters
                .iter()
                .any(|p| p["name"] == name && p["in"] == "query"),
            "the document declares the {name} query parameter: {parameters:?}"
        );
    }
    for status in ["200", "400", "401", "500"] {
        assert!(
            !search["responses"][status].is_null(),
            "the search declares the {status} response: {}",
            search["responses"]
        );
    }

    let one = &document["paths"]["/v1/designers/{id}"]["get"];
    let parameters = one["parameters"]
        .as_array()
        .expect("the detail declares its parameters");
    assert!(
        parameters
            .iter()
            .any(|p| p["name"] == "id" && p["in"] == "path"),
        "the detail declares the id path parameter: {parameters:?}"
    );
    for status in ["200", "401", "404", "500"] {
        assert!(
            !one["responses"][status].is_null(),
            "the detail declares the {status} response: {}",
            one["responses"]
        );
    }
}

async fn designer_detail(client: &reqwest::Client, api: &Api, id: &str) -> Value {
    let response = client
        .get(api.url(&format!("/v1/designers/{id}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/designers/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("the Designer as JSON")
}

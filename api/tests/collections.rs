//! `GET /v1/collections`, `GET /v1/cities` and `GET /v1/collections/{id}`:
//! newest Season first, the filters, keyset paging, Cities, one Collection with
//! its Image Collections, Merge and Hidden rules, and the OpenAPI document.

mod harness;

use std::collections::HashSet;

use harness::{
    Api, error_code, fresh_env, seed_city, seed_client, seed_collection, seed_designer,
    seed_hidden_collection, seed_hidden_designer, seed_hidden_image_collection,
    seed_image_collection, seed_merged_collection, seed_merged_designer,
};
use reqwest::StatusCode;
use serde_json::Value;

const KEY: &str = "runway-test-key-collections";

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

async fn collections_page(api: &Api, query: &str) -> Value {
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
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "GET /v1/collections answers 200"
    );
    response.json().await.expect("a JSON page of Collections")
}

fn ids(page: &Value) -> Vec<i64> {
    page["items"]
        .as_array()
        .expect("a list of items")
        .iter()
        .map(|item| item["id"].as_i64().expect("an id"))
        .collect()
}

/// Every id the list holds when paged through with `page_size`.
async fn paged_ids(api: &Api, query: &str, page_size: i64) -> Vec<i64> {
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..100 {
        let mut url = format!("/v1/collections?page_size={page_size}");
        if !query.is_empty() {
            url.push('&');
            url.push_str(query);
        }
        if let Some(cursor) = &cursor {
            url.push_str(&format!("&cursor={cursor}"));
        }
        let response = client()
            .get(api.url(&url))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET /v1/collections");
        assert_eq!(response.status(), StatusCode::OK);
        let page: Value = response.json().await.expect("a JSON page");
        seen.extend(ids(&page));
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    seen
}

#[tokio::test]
async fn the_list_is_newest_season_first_with_every_filter() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let dior = seed_designer(&env, "Dior").await;
    let paris = seed_city(&env, "France", "Paris").await;
    let milan = seed_city(&env, "Italy", "Milan").await;
    let london = seed_city(&env, "United Kingdom", "London").await;

    let older = seed_collection(
        &env,
        chanel,
        2019,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let fall = seed_collection(
        &env,
        dior,
        2020,
        "fall_winter",
        "haute_couture",
        "women",
        Some(milan),
    )
    .await;
    let swim = seed_collection(
        &env,
        chanel,
        2020,
        "spring_summer",
        "swim",
        "women",
        Some(milan),
    )
    .await;
    let mens = seed_collection(
        &env,
        dior,
        2027,
        "spring_summer",
        "ready_to_wear",
        "men",
        Some(london),
    )
    .await;
    let prefall = seed_collection(
        &env,
        chanel,
        2027,
        "prefall",
        "bridal",
        "women",
        Some(paris),
    )
    .await;
    let latest = seed_collection(
        &env,
        dior,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let api = Api::start(&env, &[]).await;

    let page = collections_page(&api, "").await;
    assert_eq!(
        ids(&page),
        vec![latest, prefall, mens, fall, swim, older],
        "newest Season first: year, then term, then id, descending"
    );
    assert!(page["next_cursor"].is_null(), "one page holds them all");
    assert_eq!(
        page["items"][1],
        serde_json::json!({
            "id": prefall,
            "designer": {"id": chanel, "name": "Chanel"},
            "season": {"year": 2027, "term": "prefall"},
            "category": "bridal",
            "gender": "women",
            "city": {"id": paris, "name": "Paris", "country": "France"},
            "cover": null,
        }),
        "an item carries its Designer, Season, Category, Gender, City and a null Cover"
    );
    assert_eq!(
        page["items"][0]["city"],
        Value::Null,
        "a Collection with no City answers null"
    );

    for (query, expected) in [
        (format!("designer={chanel}"), vec![prefall, swim, older]),
        ("season_year=2027".to_string(), vec![latest, prefall, mens]),
        (
            "season_term=spring_summer".to_string(),
            vec![mens, swim, older],
        ),
        (
            "category=ready_to_wear".to_string(),
            vec![latest, mens, older],
        ),
        ("gender=men".to_string(), vec![mens]),
        (format!("city={milan}"), vec![fall, swim]),
        (
            format!(
                "designer={chanel}&season_year=2027&season_term=prefall\
                 &category=bridal&gender=women&city={paris}"
            ),
            vec![prefall],
        ),
    ] {
        assert_eq!(
            ids(&collections_page(&api, &query).await),
            expected,
            "{query}"
        );
    }

    assert!(
        ids(&collections_page(&api, "season_year=2001").await).is_empty(),
        "a Season with no Collections is an empty list"
    );
}

#[tokio::test]
async fn paging_returns_each_listed_collection_once() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let mut seeded = Vec::new();
    for (year, term) in [
        (2018, "fall_winter"),
        (2019, "spring_summer"),
        (2020, "cruise"),
        (2021, "prefall"),
        (2022, "year_only"),
        (2023, "fall_winter"),
        (2024, "spring_summer"),
    ] {
        seeded
            .push(seed_collection(&env, chanel, year, term, "ready_to_wear", "women", None).await);
    }
    seeded.reverse();

    let hidden = seed_collection(
        &env,
        chanel,
        2025,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    seed_hidden_collection(&env, hidden).await;
    let merged = seed_merged_collection(&env, chanel, seeded[0]).await;

    let api = Api::start(&env, &[]).await;
    let seen = paged_ids(&api, "", 2).await;
    assert_eq!(seen, seeded, "every listed Collection once, in order");
    let unique: HashSet<i64> = seen.iter().copied().collect();
    assert_eq!(unique.len(), seen.len(), "no Collection repeats");
    assert!(!unique.contains(&hidden), "a Hidden Collection is absent");
    assert!(!unique.contains(&merged), "a merged Collection is absent");
}

#[tokio::test]
async fn a_hidden_designer_hides_its_collections_and_a_merge_resolves_the_designer() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let hidden_designer = seed_hidden_designer(&env, "Hidden House").await;
    let under_hidden = seed_collection(
        &env,
        hidden_designer,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let survivor = seed_designer(&env, "Archive House").await;
    let merged_designer = seed_merged_designer(&env, "Merged House", survivor).await;
    let of_merged = seed_collection(
        &env,
        merged_designer,
        2026,
        "fall_winter",
        "haute_couture",
        "women",
        None,
    )
    .await;

    let api = Api::start(&env, &[]).await;

    let page = collections_page(&api, "").await;
    assert_eq!(ids(&page), vec![of_merged], "only the visible Collection");
    assert!(
        !ids(&page).contains(&under_hidden),
        "a Collection under a Hidden Designer is absent"
    );
    assert_eq!(
        page["items"][0]["designer"],
        serde_json::json!({"id": survivor, "name": "Archive House"}),
        "the Designer resolves through the Merge"
    );

    assert_eq!(
        ids(&collections_page(&api, &format!("designer={survivor}")).await),
        vec![of_merged],
        "the survivor's id counts the Collections merged into it"
    );
    assert_eq!(
        ids(&collections_page(&api, &format!("designer={merged_designer}")).await),
        vec![of_merged],
        "the merged Designer's id resolves to the survivor"
    );
    assert!(
        ids(&collections_page(&api, &format!("designer={hidden_designer}")).await).is_empty(),
        "a Hidden Designer's id matches nothing"
    );
}

#[tokio::test]
async fn one_collection_comes_with_its_visible_image_collections() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let survivor = seed_collection(
        &env,
        chanel,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let runway = seed_image_collection(&env, survivor, "runway", "runway-1").await;
    let details = seed_image_collection(&env, survivor, "details", "details-1").await;
    let hidden = seed_image_collection(&env, survivor, "lookbook", "lookbook-1").await;
    seed_hidden_image_collection(&env, hidden).await;
    let merged = seed_merged_collection(&env, chanel, survivor).await;
    let backstage = seed_image_collection(&env, merged, "backstage", "backstage-1").await;

    let api = Api::start(&env, &[]).await;

    let response = client()
        .get(api.url(&format!("/v1/collections/{survivor}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/collections/{id}");
    assert_eq!(response.status(), StatusCode::OK);
    let collection: Value = response.json().await.expect("a JSON Collection");
    assert_eq!(collection["id"], survivor);
    assert_eq!(
        collection["designer"],
        serde_json::json!({"id": chanel, "name": "Chanel"})
    );
    assert_eq!(
        collection["season"],
        serde_json::json!({"year": 2027, "term": "spring_summer"})
    );
    assert_eq!(collection["category"], "ready_to_wear");
    assert_eq!(collection["gender"], "women");
    assert!(collection["city"].is_null());
    assert_eq!(
        collection["image_collections"],
        serde_json::json!([
            {"id": runway, "kind": "runway"},
            {"id": details, "kind": "details"},
            {"id": backstage, "kind": "backstage"},
        ]),
        "the visible Image Collections, including those of the merged Collection"
    );

    let response = client()
        .get(api.url(&format!("/v1/collections/{merged}")))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET the merged Collection's id");
    assert_eq!(response.status(), StatusCode::OK, "a merged id answers 200");
    let resolved: Value = response.json().await.expect("a JSON Collection");
    assert_eq!(resolved["id"], survivor, "with its survivor's id");
    assert_eq!(
        resolved["image_collections"],
        collection["image_collections"]
    );
}

#[tokio::test]
async fn an_unknown_a_hidden_and_a_hidden_designers_collection_answer_404() {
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
    let under_hidden = seed_collection(
        &env,
        hidden_designer,
        2026,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;

    let api = Api::start(&env, &[]).await;
    for id in [999_999, hidden, under_hidden] {
        let response = client()
            .get(api.url(&format!("/v1/collections/{id}")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET a Collection that is not visible");
        assert_eq!(response.status(), StatusCode::NOT_FOUND, "{id}");
        assert_eq!(error_code(response).await, "not_found", "{id}");
    }

    let response = client()
        .get(api.url("/v1/collections/abc"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET a Collection with a non-numeric id");
    assert_eq!(response.status(), StatusCode::NOT_FOUND, "a non-numeric id");
    assert_eq!(
        error_code(response).await,
        "not_found",
        "a non-numeric id answers the same 404 shape"
    );
}

#[tokio::test]
async fn the_cities_are_listed_for_the_filter() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let paris = seed_city(&env, "France", "Paris").await;
    let milan = seed_city(&env, "Italy", "Milan").await;
    let london = seed_city(&env, "United Kingdom", "London").await;

    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/cities"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/cities");
    assert_eq!(response.status(), StatusCode::OK);
    let page: Value = response.json().await.expect("a JSON page of Cities");
    assert_eq!(
        page["items"],
        serde_json::json!([
            {"id": london, "name": "London", "country": "United Kingdom"},
            {"id": milan, "name": "Milan", "country": "Italy"},
            {"id": paris, "name": "Paris", "country": "France"},
        ])
    );
    assert!(page["next_cursor"].is_null());
}

#[tokio::test]
async fn a_bad_filter_or_cursor_answers_400_with_the_json_error_shape() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let api = Api::start(&env, &[]).await;

    for query in [
        "designer=abc",
        "season_year=abc",
        "season_term=summer",
        "category=casual",
        "gender=children",
        "city=abc",
        "cursor=not-a-cursor",
        "cursor=e30",
        "page_size=0",
    ] {
        let response = client()
            .get(api.url(&format!("/v1/collections?{query}")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("a request with a bad query");
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{query} answers 400"
        );
        let code = error_code(response).await;
        assert!(
            code == "invalid_cursor" || code == "invalid_page_size" || code == "invalid_filter",
            "{query} names its code: {code}"
        );
    }
}

#[tokio::test]
async fn the_document_declares_the_collection_routes_and_the_schema_values() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let text = response.text().await.expect("the document");
    let document: Value = serde_json::from_str(&text).expect("the document is JSON");

    for path in ["/v1/collections", "/v1/collections/{id}", "/v1/cities"] {
        assert!(
            !document["paths"][path].is_null(),
            "the document declares {path}"
        );
    }
    let operation = &document["paths"]["/v1/collections"]["get"];
    let parameters = operation["parameters"]
        .as_array()
        .expect("the operation declares its query parameters");
    for name in [
        "page_size",
        "cursor",
        "designer",
        "season_year",
        "season_term",
        "category",
        "gender",
        "city",
    ] {
        assert!(
            parameters
                .iter()
                .any(|p| p["name"] == name && p["in"] == "query"),
            "the document declares the {name} query parameter: {parameters:?}"
        );
    }
    for status in ["200", "400", "401", "500"] {
        assert!(
            !operation["responses"][status].is_null(),
            "the document declares the {status} response"
        );
    }
    let detail = &document["paths"]["/v1/collections/{id}"]["get"];
    for status in ["200", "401", "404", "500"] {
        assert!(
            !detail["responses"][status].is_null(),
            "the detail declares the {status} response"
        );
    }

    let schemas = document["components"]["schemas"]
        .as_object()
        .expect("the components declare their schemas");
    let serialised = serde_json::to_string(schemas).expect("the schemas serialise");
    for value in [
        "spring_summer",
        "ready_to_wear",
        "haute_couture",
        "women",
        "runway",
        "lookbook",
    ] {
        assert!(
            serialised.contains(value),
            "the schema declares the value {value}"
        );
    }
}

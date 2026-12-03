//! The Admin Console's Collections list: every filter alone and combined,
//! newest Season first, Hidden and merged Collections listed and marked, paged
//! by an opaque cursor, in the HTML page and the JSON admin API.

mod harness;

use harness::{
    Api, TestEnv, create_admin, fresh_env, hide_collection, hide_designer, seed_city,
    seed_collection, seed_designer, seed_merged_collection, seed_merged_designer,
};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

async fn sign_in(api: &Api, login: &str, password: &str) -> String {
    let response = client()
        .post(api.admin_url("/api/sessions"))
        .json(&serde_json::json!({"login": login, "password": password}))
        .send()
        .await
        .expect("POST /api/sessions");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON session token");
    body["token"].as_str().expect("a token").to_string()
}

async fn sign_in_cookie(api: &Api, login: &str, password: &str) -> String {
    let body = serde_urlencoded::to_string([("login", login), ("password", password)])
        .expect("a URL-encoded sign-in form");
    let response = client()
        .post(api.admin_url("/sign-in"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /sign-in");
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    response
        .headers()
        .get(SET_COOKIE)
        .expect("a session cookie")
        .to_str()
        .expect("a cookie header")
        .split(';')
        .next()
        .expect("the cookie pair")
        .to_string()
}

async fn json(api: &Api, token: &str, path: &str) -> Value {
    let response = client()
        .get(api.admin_url(path))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET the JSON admin API");
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    response.json().await.expect("a JSON body")
}

async fn html(api: &Api, cookie: &str, path: &str) -> String {
    let response = client()
        .get(api.admin_url(path))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET an Admin Console page");
    assert_eq!(response.status(), StatusCode::OK, "GET {path}");
    response.text().await.expect("an HTML page")
}

/// The ids of a JSON `/api/collections` page.
fn ids(page: &Value) -> Vec<i64> {
    page["items"]
        .as_array()
        .unwrap_or_else(|| panic!("a list of Collections: {page}"))
        .iter()
        .map(|item| item["id"].as_i64().expect("a Collection id"))
        .collect()
}

/// Walk every page of `/api/collections` with `query`, so paging can be
/// checked for repeats and gaps.
async fn all_ids(api: &Api, token: &str, query: &str) -> Vec<i64> {
    let mut seen = Vec::new();
    let mut path = format!("/api/collections?{query}");
    for _ in 0..20 {
        let page = json(api, token, &path).await;
        seen.extend(ids(&page));
        match page["next_cursor"].as_str() {
            Some(cursor) => path = format!("/api/collections?{query}&cursor={cursor}"),
            None => return seen,
        }
    }
    panic!("paging did not end: {seen:?}");
}

/// The Collection ids a page links to, in the order it lists them.
fn listed(page: &str) -> Vec<i64> {
    const HREF: &str = "href=\"/collections/";
    page.match_indices(HREF)
        .map(|(at, _)| {
            page[at + HREF.len()..]
                .split('"')
                .next()
                .expect("the link's id")
                .parse()
                .expect("a Collection id")
        })
        .collect()
}

/// The seeded Collections, one per Designer and Season, so every filter has
/// something only it matches.
struct Seeded {
    designer_a: i64,
    paris: i32,
    milan: i32,
    a_first: i64,
    a_second: i64,
    a_third: i64,
    b_first: i64,
    b_second: i64,
    hidden_designer: i64,
    hidden_designer_collection: i64,
    merged_designer: i64,
    merged_designer_collection: i64,
    merged_collection: i64,
}

async fn seed(env: &TestEnv) -> Seeded {
    let paris = seed_city(env, "France", "Paris").await;
    let milan = seed_city(env, "Italy", "Milan").await;
    let a = seed_designer(env, "Maison A").await;
    let b = seed_designer(env, "Maison B").await;
    let hidden = seed_designer(env, "Maison Hidden").await;
    let merged_designer = seed_merged_designer(env, "Maison Merged Designer", a).await;

    let a_first = seed_collection(
        env,
        a,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let a_second = seed_collection(env, a, 2026, "fall_winter", "haute_couture", "men", None).await;
    let a_third = seed_collection(env, a, 2025, "spring_summer", "swim", "women", None).await;
    let b_first = seed_collection(
        env,
        b,
        2027,
        "spring_summer",
        "ready_to_wear",
        "women",
        Some(paris),
    )
    .await;
    let b_second = seed_collection(
        env,
        b,
        2026,
        "cruise",
        "ready_to_wear",
        "women",
        Some(milan),
    )
    .await;
    let hidden_designer_collection = seed_collection(
        env,
        hidden,
        2027,
        "fall_winter",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let merged_designer_collection =
        seed_collection(env, merged_designer, 2024, "prefall", "bridal", "men", None).await;
    let merged_collection = seed_merged_collection(env, a, a_third).await;

    Seeded {
        designer_a: a,
        paris,
        milan,
        a_first,
        a_second,
        a_third,
        b_first,
        b_second,
        hidden_designer: hidden,
        hidden_designer_collection,
        merged_designer,
        merged_designer_collection,
        merged_collection,
    }
}

/// Every seeded Collection, newest Season first: year, then term, then id
/// descending inside one Season.
fn newest_first(seeded: &Seeded) -> Vec<i64> {
    vec![
        seeded.hidden_designer_collection,
        seeded.b_first,
        seeded.a_first,
        seeded.a_second,
        seeded.b_second,
        seeded.a_third,
        seeded.merged_designer_collection,
        seeded.merged_collection,
    ]
}

async fn start(env: &TestEnv) -> Api {
    assert!(
        create_admin(env, "alice", "a password")
            .await
            .status
            .success()
    );
    Api::start(env, &[]).await
}

#[tokio::test]
async fn filters_narrow_the_list_alone_and_combined_newest_season_first() {
    let env = fresh_env().await;
    let seeded = seed(&env).await;
    let api = start(&env).await;
    let token = sign_in(&api, "alice", "a password").await;

    let everything = all_ids(&api, &token, "page_size=100").await;
    assert_eq!(
        everything,
        newest_first(&seeded),
        "every Collection, newest Season first, id descending inside a Season"
    );
    let page = json(&api, &token, "/api/collections?page_size=100").await;
    let seasons: Vec<&str> = page["items"]
        .as_array()
        .expect("a list")
        .iter()
        .map(|item| item["season"].as_str().expect("a Season label"))
        .collect();
    assert_eq!(
        seasons,
        [
            "Fall / Winter 2027",
            "Spring / Summer 2027",
            "Spring / Summer 2027",
            "Fall / Winter 2026",
            "Cruise 2026",
            "Spring / Summer 2025",
            "Prefall 2024",
            "1999",
        ],
        "the labels are the newest Season first"
    );

    let unknown = json(&api, &token, "/api/collections?designer=999999").await;
    assert!(
        ids(&unknown).is_empty(),
        "an unknown Designer filters everything out: {unknown}"
    );

    let by_designer = json(
        &api,
        &token,
        &format!(
            "/api/collections?designer={}&page_size=100",
            seeded.designer_a
        ),
    )
    .await;
    assert_eq!(
        ids(&by_designer),
        [
            seeded.a_first,
            seeded.a_second,
            seeded.a_third,
            seeded.merged_designer_collection,
            seeded.merged_collection,
        ],
        "a Designer's own Collections, its merged Collection, and those of Designers merged into it"
    );

    let by_year = json(&api, &token, "/api/collections?season_year=2027").await;
    assert_eq!(
        ids(&by_year),
        [
            seeded.hidden_designer_collection,
            seeded.b_first,
            seeded.a_first,
        ],
        "season_year=2027, newest first, only 2027"
    );

    let by_term = json(&api, &token, "/api/collections?season_term=fall_winter").await;
    assert_eq!(
        ids(&by_term),
        [seeded.hidden_designer_collection, seeded.a_second],
        "season_term=fall_winter alone"
    );

    let by_category = json(&api, &token, "/api/collections?category=bridal").await;
    assert_eq!(
        ids(&by_category),
        [seeded.merged_designer_collection],
        "category=bridal alone"
    );

    let by_gender = json(&api, &token, "/api/collections?gender=men").await;
    assert_eq!(
        ids(&by_gender),
        [seeded.a_second, seeded.merged_designer_collection],
        "gender=men alone"
    );

    let by_city = json(
        &api,
        &token,
        &format!("/api/collections?city={}", seeded.milan),
    )
    .await;
    assert_eq!(ids(&by_city), [seeded.b_second], "city=Milan alone");

    let by_merged_designer = json(
        &api,
        &token,
        &format!(
            "/api/collections?designer={}&page_size=100",
            seeded.merged_designer
        ),
    )
    .await;
    assert_eq!(
        ids(&by_merged_designer),
        ids(&by_designer),
        "a merged Designer's id resolves to the survivor, as the Catalogue API's filter does"
    );

    let combined = json(
        &api,
        &token,
        &format!(
            "/api/collections?designer={}&season_year=2027&season_term=spring_summer&category=ready_to_wear&gender=women&city={}",
            seeded.designer_a, seeded.paris
        ),
    )
    .await;
    assert_eq!(ids(&combined), [seeded.a_first], "every filter combined");

    let unknown_term = client()
        .get(api.admin_url("/api/collections?season_term=monsoon"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET an invalid filter");
    assert_eq!(unknown_term.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_filter_form_accepts_its_fields_left_unset() {
    let env = fresh_env().await;
    let seeded = seed(&env).await;
    let api = start(&env).await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    // Exactly what the page's own form sends when nothing is chosen: every
    // control arrives, the unset ones as "".
    let everything = html(
        &api,
        &cookie,
        "/collections?designer=&season_year=&season_term=&category=&gender=&city=&page_size=100",
    )
    .await;
    assert_eq!(
        listed(&everything),
        newest_first(&seeded),
        "an unset filter is no filter, not an invalid one"
    );

    // One filter filled in, the other five left unset.
    let by_year = html(
        &api,
        &cookie,
        "/collections?designer=&season_year=2027&season_term=&category=&gender=&city=",
    )
    .await;
    assert_eq!(
        listed(&by_year),
        [
            seeded.hidden_designer_collection,
            seeded.b_first,
            seeded.a_first,
        ],
        "season_year alone, the other fields left unset"
    );

    // A field sent as whitespace is unset too.
    let whitespace = html(
        &api,
        &cookie,
        "/collections?designer=+&season_year=&season_term=+&category=&gender=&city=&page_size=100",
    )
    .await;
    assert_eq!(
        listed(&whitespace),
        newest_first(&seeded),
        "a whitespace-only value is unset"
    );
}

#[tokio::test]
async fn the_designer_page_lists_only_that_designers_own_collections() {
    let env = fresh_env().await;
    let seeded = seed(&env).await;
    let api = start(&env).await;
    let token = sign_in(&api, "alice", "a password").await;

    let survivor = json(
        &api,
        &token,
        &format!("/api/designers/{}", seeded.designer_a),
    )
    .await;
    let survivor_ids: Vec<i64> = survivor["collections"]
        .as_array()
        .expect("the Designer's Collections")
        .iter()
        .map(|item| item["id"].as_i64().expect("a Collection id"))
        .collect();
    assert_eq!(
        survivor_ids,
        [
            seeded.a_first,
            seeded.a_second,
            seeded.a_third,
            seeded.merged_collection
        ],
        "the Designer page keeps its own Collections, not those of Designers merged into it"
    );

    let merged = json(
        &api,
        &token,
        &format!("/api/designers/{}", seeded.merged_designer),
    )
    .await;
    let merged_ids: Vec<i64> = merged["collections"]
        .as_array()
        .expect("the Designer's Collections")
        .iter()
        .map(|item| item["id"].as_i64().expect("a Collection id"))
        .collect();
    assert_eq!(
        merged_ids,
        [seeded.merged_designer_collection],
        "a merged Designer's page lists its own Collections only"
    );
}

#[tokio::test]
async fn hidden_and_merged_collections_are_listed_and_marked() {
    let env = fresh_env().await;
    let seeded = seed(&env).await;
    hide_collection(&env, seeded.a_second).await;
    sqlx::query(
        "INSERT INTO collection_hidden_reason (collection_id, reason)
         VALUES ($1, 'takedown request')",
    )
    .bind(seeded.a_second)
    .execute(&env.pool)
    .await
    .expect("record the hide reason");
    hide_designer(&env, seeded.hidden_designer).await;
    let api = start(&env).await;
    let token = sign_in(&api, "alice", "a password").await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let page = json(&api, &token, "/api/collections?page_size=100").await;
    let items = page["items"].as_array().expect("a list of Collections");

    let hidden = items
        .iter()
        .find(|item| item["id"] == seeded.a_second)
        .unwrap_or_else(|| panic!("the Hidden Collection is listed: {page}"));
    assert_eq!(hidden["hidden"]["hidden"], true);
    assert_eq!(hidden["hidden"]["hidden_by"], "tester");
    assert_eq!(hidden["hidden"]["reason"], "takedown request");
    assert_eq!(
        hidden["hidden"]["direct"], true,
        "the Hidden row is on the Collection itself"
    );

    let under_hidden_designer = items
        .iter()
        .find(|item| item["id"] == seeded.hidden_designer_collection)
        .unwrap_or_else(|| panic!("the Hidden Designer's Collection is listed: {page}"));
    assert_eq!(under_hidden_designer["hidden"]["hidden"], true);
    assert_eq!(under_hidden_designer["hidden"]["hidden_by"], "tester");
    assert_eq!(
        under_hidden_designer["hidden"]["direct"], false,
        "the Hidden row is on the Designer"
    );

    let merged = items
        .iter()
        .find(|item| item["id"] == seeded.merged_collection)
        .unwrap_or_else(|| panic!("the merged Collection is listed: {page}"));
    assert_eq!(merged["merged_into"], seeded.a_third);

    let page_html = html(&api, &cookie, "/collections?page_size=100").await;
    assert!(page_html.contains(&format!("href=\"/collections/{}\"", seeded.a_second)));
    assert!(
        page_html.contains("takedown request"),
        "the HTML marks the Hidden Collection with its reason: {page_html}"
    );
    assert!(
        page_html.contains(&format!("Merged into Collection {}", seeded.a_third)),
        "the HTML marks the merged Collection: {page_html}"
    );
}

#[tokio::test]
async fn paging_returns_each_collection_once_with_no_repeats_or_gaps() {
    let env = fresh_env().await;
    let seeded = seed(&env).await;
    let api = start(&env).await;
    let token = sign_in(&api, "alice", "a password").await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let everything = all_ids(&api, &token, "page_size=100").await;
    assert_eq!(everything, newest_first(&seeded));

    assert_eq!(
        all_ids(&api, &token, "page_size=1").await,
        everything,
        "one at a time, each exactly once"
    );
    assert_eq!(
        all_ids(&api, &token, "page_size=3").await,
        everything,
        "three at a time, each exactly once"
    );
    assert_eq!(
        all_ids(&api, &token, "season_year=2027&page_size=1").await,
        [
            seeded.hidden_designer_collection,
            seeded.b_first,
            seeded.a_first,
        ],
        "a filtered list pages as the unfiltered one does"
    );

    let malformed = client()
        .get(api.admin_url("/api/collections?cursor=not-a-cursor"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET a malformed cursor");
    assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);

    let page_html = html(&api, &cookie, "/collections?page_size=2").await;
    assert!(
        page_html.contains("cursor="),
        "the HTML page links to the next page: {page_html}"
    );
}

#[tokio::test]
async fn the_collections_page_is_linked_from_the_navigation_and_in_the_openapi_document() {
    let env = fresh_env().await;
    let api = start(&env).await;
    let cookie = sign_in_cookie(&api, "alice", "a password").await;

    let home = html(&api, &cookie, "/").await;
    assert!(
        home.contains("href=\"/collections\""),
        "the Console's navigation links to the Collections page: {home}"
    );

    let document: Value = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json")
        .json()
        .await
        .expect("the OpenAPI document");
    assert!(
        document["paths"]["/api/collections"]["get"].is_object(),
        "the document describes GET /api/collections: {}",
        document["paths"]
    );
}

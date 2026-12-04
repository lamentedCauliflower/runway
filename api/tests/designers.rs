//! `GET /v1/designers`: API key authentication, keyset paging, Hidden and
//! merged Designers absent, the JSON error shape, CORS and the OpenAPI
//! document.

mod harness;

use std::collections::HashSet;

use harness::{
    Api, command, designers_page, error_code, fresh_env, migrated_versions, record_newer_migration,
    revoke_key, seed_client, seed_designer, seed_hidden_designer, seed_merged_designer,
};
use reqwest::StatusCode;
use serde_json::Value;

const KEY: &str = "runway-test-key-1";

fn client() -> reqwest::Client {
    reqwest::Client::new()
}

#[tokio::test]
async fn a_key_lists_the_surviving_visible_designers() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let chanel = seed_designer(&env, "Chanel").await;
    let dior = seed_designer(&env, "Dior").await;
    let api = Api::start(&env, &[]).await;

    let page = designers_page(&client(), &api, KEY, 25, None).await;
    assert_eq!(
        page["items"],
        serde_json::json!([
            {"id": chanel, "name": "Chanel"},
            {"id": dior, "name": "Dior"},
        ])
    );
    assert!(page["next_cursor"].is_null(), "one page holds them all");
}

#[tokio::test]
async fn a_missing_an_unknown_and_a_revoked_key_each_answer_401() {
    let env = fresh_env().await;
    seed_designer(&env, "Chanel").await;
    let revoked = seed_client(&env, "revoked-client", "runway-revoked-key").await;
    revoke_key(&env, revoked).await;
    let api = Api::start(&env, &[]).await;
    let client = client();

    let missing = client
        .get(api.url("/v1/designers"))
        .send()
        .await
        .expect("a request with no key");
    assert_unauthorized(missing).await;

    let unknown = client
        .get(api.url("/v1/designers"))
        .bearer_auth("runway-unknown-key")
        .send()
        .await
        .expect("a request with an unknown key");
    assert_unauthorized(unknown).await;

    let revoked = client
        .get(api.url("/v1/designers"))
        .bearer_auth("runway-revoked-key")
        .send()
        .await
        .expect("a request with a revoked key");
    assert_unauthorized(revoked).await;
}

async fn assert_unauthorized(response: reqwest::Response) {
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let challenge = response
        .headers()
        .get(reqwest::header::WWW_AUTHENTICATE)
        .expect("a 401 names a challenge")
        .to_str()
        .expect("a header value")
        .to_string();
    assert!(
        challenge.to_ascii_lowercase().starts_with("bearer"),
        "the challenge is Bearer: {challenge}"
    );
    assert_eq!(error_code(response).await, "unauthorized");
}

#[tokio::test]
async fn paging_returns_each_surviving_visible_designer_exactly_once_in_order() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    let mut seeded = Vec::new();
    for name in [
        "Zara",
        "Chanel",
        "Dior",
        "Gucci",
        "Prada",
        "Valentino",
        "Balenciaga",
    ] {
        seeded.push((name, seed_designer(&env, name).await));
    }
    let survivor = seed_designer(&env, "Archive House").await;
    seeded.push(("Archive House", survivor));
    let merged = seed_merged_designer(&env, "Merged House", survivor).await;
    let hidden = seed_hidden_designer(&env, "Hidden House").await;
    seeded.sort_by_key(|(name, _)| name.to_lowercase());

    let api = Api::start(&env, &[]).await;
    let client = client();
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..20 {
        let page = designers_page(&client, &api, KEY, 2, cursor.as_deref()).await;
        let items = page["items"].as_array().expect("a list of items");
        for item in items {
            seen.push((
                item["name"].as_str().expect("a name").to_string(),
                item["id"].as_i64().expect("an id"),
            ));
        }
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }

    let expected: Vec<(String, i64)> = seeded
        .iter()
        .map(|(name, id)| (name.to_string(), *id))
        .collect();
    assert_eq!(
        seen, expected,
        "every Designer once, in normalised name order"
    );
    let ids: HashSet<i64> = seen.iter().map(|(_, id)| *id).collect();
    assert_eq!(ids.len(), expected.len(), "no Designer repeats");
    assert!(!ids.contains(&merged), "a merged Designer is absent");
    assert!(!ids.contains(&hidden), "a Hidden Designer is absent");
}

#[tokio::test]
async fn a_bad_page_size_or_cursor_answers_400_with_the_json_error_shape() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    seed_designer(&env, "Chanel").await;
    let api = Api::start(&env, &[]).await;
    let client = client();

    for (query, expected_code) in [
        ("page_size=0", "invalid_page_size"),
        ("page_size=101", "invalid_page_size"),
        ("page_size=not-a-number", "invalid_page_size"),
        ("cursor=not-a-cursor", "invalid_cursor"),
        ("cursor=e30", "invalid_cursor"),
    ] {
        let response = client
            .get(api.url(&format!("/v1/designers?{query}")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("a request with a bad query");
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{query} answers 400"
        );
        assert_eq!(error_code(response).await, expected_code, "{query}");
    }

    for size in [1, 100] {
        let response = client
            .get(api.url(&format!("/v1/designers?page_size={size}")))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("a request at the edge of the range");
        assert_eq!(response.status(), StatusCode::OK, "page_size={size}");
    }
}

#[tokio::test]
async fn a_preflight_from_an_allowlisted_origin_is_answered_and_another_gets_none() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    seed_designer(&env, "Chanel").await;
    let allowed = "http://allowed.example";
    let api = Api::start(&env, &[("RUNWAY_API_CORS_ORIGINS", allowed)]).await;
    let client = client();

    let preflight = client
        .request(reqwest::Method::OPTIONS, api.url("/v1/designers"))
        .header("Origin", allowed)
        .header("Access-Control-Request-Method", "GET")
        .header("Access-Control-Request-Headers", "authorization")
        .send()
        .await
        .expect("a preflight");
    assert!(
        preflight.status().is_success(),
        "the preflight is answered: {}",
        preflight.status()
    );
    let headers = preflight.headers();
    assert_eq!(
        headers
            .get("access-control-allow-origin")
            .expect("an allowed origin is answered"),
        allowed
    );
    let methods = headers
        .get("access-control-allow-methods")
        .expect("the allowed methods")
        .to_str()
        .expect("a header value");
    assert!(methods.contains("GET"), "GET is allowed: {methods}");
    let allowed_headers = headers
        .get("access-control-allow-headers")
        .expect("the allowed headers")
        .to_str()
        .expect("a header value")
        .to_ascii_lowercase();
    assert!(
        allowed_headers.contains("authorization"),
        "the key header is allowed: {allowed_headers}"
    );
    assert!(
        headers.get("access-control-allow-credentials").is_none(),
        "the key is not a cookie, so credentials are not allowed"
    );

    let simple = client
        .get(api.url("/v1/designers"))
        .bearer_auth(KEY)
        .header("Origin", allowed)
        .send()
        .await
        .expect("a simple request from an allowed origin");
    assert_eq!(
        simple
            .headers()
            .get("access-control-allow-origin")
            .expect("a simple response carries the origin"),
        allowed
    );

    let other = client
        .request(reqwest::Method::OPTIONS, api.url("/v1/designers"))
        .header("Origin", "http://other.example")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .expect("a preflight from another origin");
    assert!(
        other.headers().get("access-control-allow-origin").is_none(),
        "another origin gets no CORS header"
    );
}

#[tokio::test]
async fn the_openapi_document_parses_as_3_1_and_the_docs_page_is_html() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let client = client();

    let response = client
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json needs no key");
    assert_eq!(response.status(), StatusCode::OK);
    let text = response.text().await.expect("the document");
    let document: Value = serde_json::from_str(&text).expect("the document is JSON");
    oas3::from_json(&text).expect("the document parses as OpenAPI 3.1");
    assert!(
        document["openapi"]
            .as_str()
            .expect("an openapi version")
            .starts_with("3.1"),
        "OpenAPI 3.1: {}",
        document["openapi"]
    );
    assert_eq!(
        document["components"]["securitySchemes"]["bearer"]["scheme"], "bearer",
        "the document declares the bearer scheme"
    );

    let operation = &document["paths"]["/v1/designers"]["get"];
    let parameters = operation["parameters"]
        .as_array()
        .expect("the operation declares its query parameters");
    for name in ["page_size", "cursor"] {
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
            "the document declares the {status} response: {}",
            operation["responses"]
        );
    }

    let docs = client
        .get(api.url("/v1/docs"))
        .send()
        .await
        .expect("GET /v1/docs needs no key");
    assert_eq!(docs.status(), StatusCode::OK);
    let content_type = docs
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .expect("a content type")
        .to_str()
        .expect("a header value")
        .to_string();
    assert!(
        content_type.starts_with("text/html"),
        "the docs page is HTML: {content_type}"
    );
    let body = docs.text().await.expect("the docs page");
    assert!(
        body.contains("/v1/openapi.json"),
        "the docs page reads the document"
    );
}

#[tokio::test]
async fn sigterm_stops_the_api_with_exit_zero() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let status = api.sigterm().await;
    assert!(status.success(), "SIGTERM exits 0: {status}");
}

#[tokio::test]
async fn an_unparsable_listen_setting_exits_non_zero_and_names_it() {
    let env = fresh_env().await;
    let output = command(&env)
        .env("RUNWAY_API_LISTEN", "not an address")
        .output()
        .await
        .expect("runway-api exits");

    assert!(
        !output.status.success(),
        "a bad RUNWAY_API_LISTEN exits non-zero: {}",
        output.status
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("RUNWAY_API_LISTEN"),
        "the error names RUNWAY_API_LISTEN: {text}"
    );
}

#[tokio::test]
async fn it_starts_on_a_database_holding_a_migration_newer_than_itself() {
    let env = fresh_env().await;
    seed_client(&env, "browser", KEY).await;
    seed_designer(&env, "Chanel").await;
    let newer = migrated_versions(&env)
        .await
        .into_iter()
        .max()
        .expect("an applied migration")
        + 1;
    record_newer_migration(&env, newer).await;

    let api = Api::start(&env, &[]).await;
    let page = designers_page(&client(), &api, KEY, 25, None).await;
    assert_eq!(page["items"].as_array().expect("items").len(), 1);

    let versions = migrated_versions(&env).await;
    assert_eq!(
        versions.iter().filter(|version| **version == newer).count(),
        1,
        "the newer migration is left alone: {versions:?}"
    );
    assert!(
        versions.iter().all(|version| *version <= newer),
        "no migration beyond the newer one appears: {versions:?}"
    );
}

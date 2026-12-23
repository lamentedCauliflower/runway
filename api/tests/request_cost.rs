//! Every request on both routers is measured: `Server-Timing` on the response
//! and one `runway_api::request` log line when its body ends.

mod harness;

use std::time::{Duration, Instant};

use harness::{Api, TestEnv, fresh_env, seed_client, seed_image};
use reqwest::StatusCode;
use reqwest::header::{self, HeaderMap};
use runway_storage::RenditionKind;
use serde_json::Value;
use sha2::{Digest, Sha256};

const KEY: &str = "request-cost-test-key";

fn is_request_line(line: &str) -> bool {
    serde_json::from_str::<Value>(line)
        .ok()
        .is_some_and(|value| value["fields"]["step"] == "request")
}

#[derive(Debug, Clone, Copy)]
struct ServerTiming {
    cpu: f64,
    db: f64,
    statements: u64,
    total: f64,
}

fn parse_duration(number: &str) -> f64 {
    let (whole, fraction) = number
        .split_once('.')
        .unwrap_or_else(|| panic!("{number:?} has 3 decimals"));
    assert_eq!(fraction.len(), 3, "{number:?} has 3 decimals");
    assert!(
        whole.chars().all(|c| c.is_ascii_digit()) && fraction.chars().all(|c| c.is_ascii_digit()),
        "{number:?} is a decimal millisecond count"
    );
    number.parse().expect("a millisecond number")
}

fn parse_server_timing(headers: &HeaderMap) -> ServerTiming {
    let value = headers
        .get("server-timing")
        .expect("a Server-Timing header")
        .to_str()
        .expect("an ASCII Server-Timing header");
    let parts: Vec<&str> = value.split(", ").collect();
    assert_eq!(
        parts.len(),
        3,
        "Server-Timing names cpu, db and total: {value:?}"
    );
    let duration = |part: &str, name: &str| -> f64 {
        let prefix = format!("{name};dur=");
        let number = part
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("{part:?} is {name};dur=<ms>"));
        parse_duration(number)
    };
    let cpu = duration(parts[0], "cpu");
    let db_part = parts[1]
        .strip_prefix("db;dur=")
        .unwrap_or_else(|| panic!("{:?} is db;dur=<ms>;desc=\"<n> statements\"", parts[1]));
    let (db_number, desc_quoted) = db_part
        .split_once(";desc=\"")
        .unwrap_or_else(|| panic!("{:?} has a desc", parts[1]));
    let desc = desc_quoted
        .strip_suffix('"')
        .unwrap_or_else(|| panic!("{:?} closes its desc quote", parts[1]));
    let db = parse_duration(db_number);
    let (count, noun) = desc
        .split_once(' ')
        .unwrap_or_else(|| panic!("{desc:?} is <n> statement(s)"));
    let statements: u64 = count.parse().expect("a whole statement count");
    let expected_noun = if statements == 1 {
        "statement"
    } else {
        "statements"
    };
    assert_eq!(
        noun, expected_noun,
        "{desc:?} names {statements} statement(s)"
    );
    let total = duration(parts[2], "total");
    assert!(
        (0.0..=total).contains(&cpu),
        "cpu {cpu} ms is at most total {total} ms"
    );
    assert!(
        (0.0..=total).contains(&db),
        "db {db} ms is at most total {total} ms"
    );
    ServerTiming {
        cpu,
        db,
        statements,
        total,
    }
}

async fn wait_for_record(api: &Api, router: &str, method: &str, route: &str, status: u16) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let matching: Vec<Value> = api
            .log_lines()
            .into_iter()
            .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
            .filter(|value| {
                let fields = &value["fields"];
                fields["step"] == "request"
                    && fields["router"] == router
                    && fields["method"] == method
                    && fields["route"] == route
                    && fields["status"] == status
            })
            .collect();
        if let Some(record) = matching.first() {
            assert_eq!(
                matching.len(),
                1,
                "one request line for {router} {method} {route} {status}: {matching:?}"
            );
            return record.clone();
        }
        assert!(
            Instant::now() < deadline,
            "no request line for {router} {method} {route} {status}; logs: {:?}",
            api.log_lines()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn check_response(
    api: &Api,
    response: reqwest::Response,
    router: &str,
    method: &str,
    route: &str,
    status: u16,
) -> Value {
    assert_eq!(
        response.status().as_u16(),
        status,
        "{router} {method} {route} answers {status}"
    );
    let timing = parse_server_timing(response.headers());
    assert!(
        timing.cpu <= timing.total,
        "the header's cpu {} ms is at most total {} ms",
        timing.cpu,
        timing.total
    );
    assert!(
        timing.db <= timing.total,
        "the header's db {} ms is at most total {} ms",
        timing.db,
        timing.total
    );
    response
        .bytes()
        .await
        .expect("the response body is read to the end");

    let record = wait_for_record(api, router, method, route, status).await;
    assert_eq!(record["target"], "runway_api::request");
    let fields = &record["fields"];
    let cpu_us = fields["cpu_us"]
        .as_u64()
        .expect("cpu_us is whole microseconds");
    let wall_us = fields["wall_us"]
        .as_u64()
        .expect("wall_us is whole microseconds");
    let db_us = fields["db_us"]
        .as_u64()
        .expect("db_us is whole microseconds");
    let clock_reads = fields["clock_reads"]
        .as_u64()
        .expect("clock_reads is a whole count");
    assert!(
        clock_reads >= 2 && clock_reads % 2 == 0,
        "clock_reads {clock_reads} counts two reads per poll"
    );
    let statements = fields["statements"]
        .as_u64()
        .expect("statements is a whole count");
    assert!(
        cpu_us <= wall_us,
        "cpu_us {cpu_us} is at most wall_us {wall_us} for {router} {method} {route}"
    );
    assert!(
        db_us <= wall_us,
        "db_us {db_us} is at most wall_us {wall_us} for {router} {method} {route}"
    );
    assert_eq!(
        statements, timing.statements,
        "the header and log line report the same statement count for {router} {method} {route}"
    );
    record
}

async fn store_rendition(env: &TestEnv) -> String {
    let image = seed_image(env, "Chanel", "cost-look-1", "cost-image-1").await;
    let bytes = b"the stored rendition bytes";
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(image.image_id),
            RenditionKind::Full,
            bytes,
            1200,
            800,
            "image/jpeg",
        )
        .await
        .expect("store the Rendition");
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[tokio::test]
async fn every_response_on_both_routers_is_measured_and_logged() {
    let env = fresh_env().await;
    seed_client(&env, "cost-test", KEY).await;
    let sha256 = store_rendition(&env).await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    // The 401 needs no key; the 304 is a Rendition's If-None-Match.
    let response = client
        .get(api.url("/v1/designers"))
        .send()
        .await
        .expect("GET /v1/designers without a key");
    check_response(&api, response, "api", "GET", "/v1/designers", 401).await;

    let response = client
        .get(api.url(&format!("/v1/renditions/{sha256}")))
        .header(header::IF_NONE_MATCH, format!("\"{sha256}\""))
        .send()
        .await
        .expect("GET a Rendition with a matching If-None-Match");
    check_response(&api, response, "api", "GET", "/v1/renditions/{sha256}", 304).await;

    // An unmatched 404 logs its path as the route.
    let response = client
        .get(api.url("/v1/no-such-route"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET an unknown path");
    check_response(&api, response, "api", "GET", "/v1/no-such-route", 404).await;

    // A matched route logs its MatchedPath template. This one is an unknown
    // Image Collection, whose statement returns no enum column: the first
    // statement that does on a new connection makes sqlx look the enum types
    // up, which adds a statement and Database Time that overlaps its own, so a
    // Designer's detail would count `db` over `total` here.
    let response = client
        .get(api.url("/v1/image-collections/999999/images"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET an unknown Image Collection");
    check_response(
        &api,
        response,
        "api",
        "GET",
        "/v1/image-collections/{id}/images",
        404,
    )
    .await;

    // The Designer's detail. The first statement with an enum column on a
    // connection looks the enum types up, which adds a statement and Database
    // Time that overlaps its own, so a Designer's detail (the seeded Designer
    // is the first, id 1; its own status and so its own log line) warms the
    // connection, and the unknown Designer's 404 is then measured with its two
    // statements.
    client
        .get(api.url("/v1/designers/1"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("warm the connection");
    let response = client
        .get(api.url("/v1/designers/999999"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET an unknown Designer");
    check_response(&api, response, "api", "GET", "/v1/designers/{id}", 404).await;

    // An Admin Console page.
    let response = client
        .get(api.admin_url("/sign-in"))
        .send()
        .await
        .expect("GET the sign-in page");
    check_response(&api, response, "admin", "GET", "/sign-in", 200).await;
}

#[tokio::test]
async fn turning_off_the_request_target_silences_only_its_lines() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[("RUST_LOG", "info,runway_api::request=off")]).await;
    let client = reqwest::Client::new();

    let response = client
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    assert_eq!(response.status(), StatusCode::OK);
    response.bytes().await.expect("the document body");

    let response = client
        .get(api.admin_url("/sign-in"))
        .send()
        .await
        .expect("GET /sign-in");
    assert_eq!(response.status(), StatusCode::OK);
    response.bytes().await.expect("the sign-in page");

    // Wait for startup's other info line, then give any request line a chance.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let lines = api.log_lines();
        let ready = lines.iter().any(|line| {
            serde_json::from_str::<Value>(line)
                .ok()
                .is_some_and(|value| value["fields"]["step"] == "ready")
        });
        if ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "no other info line was logged: {lines:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    let request_lines: Vec<String> = api
        .log_lines()
        .into_iter()
        .filter(|line| is_request_line(line))
        .collect();
    assert!(
        request_lines.is_empty(),
        "no request lines are printed: {request_lines:?}"
    );
}

#[tokio::test]
async fn a_database_request_reports_database_time_and_statement_count() {
    let env = fresh_env().await;
    seed_client(&env, "cost-db-test", KEY).await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    let response = client
        .get(api.url("/v1/designers"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/designers");
    let timing = parse_server_timing(response.headers());
    // The API key check and the Designer list each run one statement.
    assert_eq!(timing.statements, 2, "Designer list runs two statements");
    assert!(timing.db > 0.0, "the Designer list reports Database Time");
    let record = check_response(&api, response, "api", "GET", "/v1/designers", 200).await;
    assert_eq!(record["fields"]["statements"], 2);
    assert!(
        record["fields"]["db_us"].as_u64().expect("db_us") > 0,
        "the log line reports Database Time"
    );
}

#[tokio::test]
async fn the_openapi_document_reports_no_database_time_or_statements() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    // Wait for the harness's own readiness request so the new line is the only one added.
    wait_for_record(&api, "api", "GET", "/v1/openapi.json", 200).await;
    let openapi_records = |api: &Api| -> Vec<Value> {
        api.log_lines()
            .into_iter()
            .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
            .filter(|value| {
                let fields = &value["fields"];
                fields["step"] == "request"
                    && fields["router"] == "api"
                    && fields["method"] == "GET"
                    && fields["route"] == "/v1/openapi.json"
                    && fields["status"] == 200
            })
            .collect()
    };
    let before = openapi_records(&api).len();
    let client = reqwest::Client::new();
    let response = client
        .get(api.url("/v1/openapi.json"))
        .send()
        .await
        .expect("GET /v1/openapi.json");
    let timing = parse_server_timing(response.headers());
    assert_eq!(timing.db, 0.0);
    assert_eq!(timing.statements, 0);
    assert_eq!(
        response
            .headers()
            .get("server-timing")
            .expect("Server-Timing")
            .to_str()
            .expect("ASCII"),
        format!(
            "cpu;dur={:.3}, db;dur=0.000;desc=\"0 statements\", total;dur={:.3}",
            timing.cpu, timing.total
        )
    );
    response.bytes().await.expect("the document body");

    let deadline = Instant::now() + Duration::from_secs(5);
    let record = loop {
        let matching = openapi_records(&api);
        if matching.len() > before {
            assert_eq!(matching.len(), before + 1, "one new request line");
            break matching.last().expect("a record").clone();
        }
        assert!(
            Instant::now() < deadline,
            "no request line for the document"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let fields = &record["fields"];
    assert_eq!(fields["statements"], 0);
    assert_eq!(fields["db_us"], 0);
    assert!(
        fields["wall_us"].is_u64(),
        "the log line still reports wall time"
    );
}

#[tokio::test]
async fn database_measurement_ignores_the_log_filter() {
    for rust_log in ["off,runway_api::request=info", "debug"] {
        let env = fresh_env().await;
        seed_client(&env, "cost-filter-test", KEY).await;
        let api = Api::start(&env, &[("RUST_LOG", rust_log)]).await;
        let client = reqwest::Client::new();

        let response = client
            .get(api.url("/v1/designers"))
            .bearer_auth(KEY)
            .send()
            .await
            .expect("GET /v1/designers");
        let timing = parse_server_timing(response.headers());
        assert_eq!(timing.statements, 2, "RUST_LOG={rust_log} still counts");
        assert!(timing.db > 0.0, "RUST_LOG={rust_log} still times");
        let record = check_response(&api, response, "api", "GET", "/v1/designers", 200).await;
        assert_eq!(record["fields"]["statements"], 2);
        assert!(
            record["fields"]["db_us"].as_u64().expect("db_us") > 0,
            "RUST_LOG={rust_log} still logs Database Time"
        );

        let sqlx_lines: Vec<Value> = api
            .log_lines()
            .into_iter()
            .filter_map(|line| serde_json::from_str::<Value>(&line).ok())
            .filter(|value| value["target"] == "sqlx::query")
            .collect();
        if rust_log == "debug" {
            assert!(
                !sqlx_lines.is_empty(),
                "RUST_LOG=debug asks for sqlx::query lines"
            );
        } else {
            assert!(
                sqlx_lines.is_empty(),
                "RUST_LOG={rust_log} prints no sqlx::query lines: {sqlx_lines:?}"
            );
        }
    }
}

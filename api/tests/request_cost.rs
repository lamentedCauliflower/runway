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

fn parse_server_timing(headers: &HeaderMap) -> (f64, f64) {
    let value = headers
        .get("server-timing")
        .expect("a Server-Timing header")
        .to_str()
        .expect("an ASCII Server-Timing header");
    let parts: Vec<&str> = value.split(", ").collect();
    assert_eq!(
        parts.len(),
        2,
        "Server-Timing names cpu and total: {value:?}"
    );
    let duration = |part: &str, name: &str| -> f64 {
        let prefix = format!("{name};dur=");
        let number = part
            .strip_prefix(&prefix)
            .unwrap_or_else(|| panic!("{part:?} is {name};dur=<ms>"));
        let (whole, fraction) = number
            .split_once('.')
            .unwrap_or_else(|| panic!("{number:?} has 3 decimals"));
        assert_eq!(fraction.len(), 3, "{number:?} has 3 decimals");
        assert!(
            whole.chars().all(|c| c.is_ascii_digit())
                && fraction.chars().all(|c| c.is_ascii_digit()),
            "{number:?} is a decimal millisecond count"
        );
        number.parse().expect("a millisecond number")
    };
    let cpu = duration(parts[0], "cpu");
    let total = duration(parts[1], "total");
    assert!(
        (0.0..=total).contains(&cpu),
        "cpu {cpu} ms is at most total {total} ms"
    );
    (cpu, total)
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
    let (cpu_ms, total_ms) = parse_server_timing(response.headers());
    assert!(
        cpu_ms <= total_ms,
        "the header's cpu {cpu_ms} ms is at most total {total_ms} ms"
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
    assert!(
        cpu_us <= wall_us,
        "cpu_us {cpu_us} is at most wall_us {wall_us} for {router} {method} {route}"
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

    // A matched route logs its MatchedPath template.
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

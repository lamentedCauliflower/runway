//! The API's request limits: a body larger than either router accepts is
//! refused before a handler reads it.

mod harness;

use harness::{Api, fresh_env};
use reqwest::StatusCode;
use reqwest::header::CONTENT_TYPE;

#[tokio::test]
async fn an_oversized_body_is_answered_with_413() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;

    // The limit is 64 KiB, a fraction of this form body.
    let body = format!("login=alice&password={}", "x".repeat(128 * 1024));
    let response = reqwest::Client::new()
        .post(api.admin_url("/sign-in"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST an oversized sign-in form");

    assert_eq!(
        response.status(),
        StatusCode::PAYLOAD_TOO_LARGE,
        "an oversized body is refused with 413"
    );
}

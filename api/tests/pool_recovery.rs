//! The Catalogue API recovers after Postgres closes the connections under it,
//! such as on a Postgres restart.

mod harness;

use std::time::{Duration, Instant};

use harness::{Api, fresh_env, seed_client};
use reqwest::StatusCode;

const KEY: &str = "pool-recovery-test-key";

/// Terminate every other backend on the test database and return once those
/// backends are gone.
async fn cut_other_connections(env: &harness::TestEnv) {
    let mut admin = env
        .pool
        .acquire()
        .await
        .expect("acquire a connection to cut the others");
    let pids: Vec<i32> = sqlx::query_scalar(
        "SELECT pid
           FROM pg_stat_activity
          WHERE datname = current_database()
            AND pid <> pg_backend_pid()",
    )
    .fetch_all(&mut *admin)
    .await
    .expect("list the backends on the test database");
    sqlx::query("SELECT pg_terminate_backend(pid) FROM unnest($1::int4[]) AS pid")
        .bind(&pids)
        .execute(&mut *admin)
        .await
        .expect("terminate the API's connections");
    if pids.is_empty() {
        return;
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let remaining: i64 =
            sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE pid = ANY($1::int4[])")
                .bind(&pids)
                .fetch_one(&mut *admin)
                .await
                .expect("count the terminated backends");
        if remaining == 0 {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{remaining} backends were not terminated"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_api_recovers_after_the_database_closes_its_connections() {
    let env = fresh_env().await;
    seed_client(&env, "pool-recovery", KEY).await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    // Establish the API's pooled connection.
    let response = client
        .get(api.url("/v1/cities"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/cities");
    assert_eq!(response.status(), StatusCode::OK);
    response.bytes().await.expect("read the Cities");
    // Let the pool finish returning that connection before it is cut.
    tokio::time::sleep(Duration::from_millis(100)).await;

    cut_other_connections(&env).await;

    // The connection was idle for less than the liveness ping interval, so
    // this request meets the closed socket and answers 500.
    let response = client
        .get(api.url("/v1/cities"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/cities on a closed connection");
    assert_eq!(
        response.status(),
        StatusCode::INTERNAL_SERVER_ERROR,
        "the request that meets the closed connection fails"
    );
    response.bytes().await.expect("read the error body");

    // The pool discards the closed connection; the next request opens a new one.
    let response = client
        .get(api.url("/v1/cities"))
        .bearer_auth(KEY)
        .send()
        .await
        .expect("GET /v1/cities after the pool recovers");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "the API recovers on the next request"
    );
    response.bytes().await.expect("read the Cities");
}

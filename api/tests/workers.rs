//! The Workers dashboard: Heartbeats, each Source's queues, pause and Storage
//! Budget, the htmx table and the JSON admin API.

mod harness;

use harness::{
    Api, TestEnv, command, create_admin, fresh_env, seed_collection, seed_designer, seed_image_at,
    seed_image_collection,
};
use reqwest::StatusCode;
use serde_json::Value;

struct HeartbeatSeed<'a> {
    instance_id: &'a str,
    source_id: i16,
    reported_secs_ago: i64,
    state: &'a str,
    concurrency: i64,
    images_stored: i64,
    stored_bytes: i64,
    listing_pages: (i64, i64),
    image_collection_fetches: (i64, i64),
    image_downloads: (i64, i64),
}

async fn seed_source(env: &TestEnv, name: &str) -> i16 {
    sqlx::query_scalar(
        "INSERT INTO source (name) VALUES ($1::text)
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .bind(name)
    .fetch_one(&env.pool)
    .await
    .expect("seed a Source")
}

async fn seed_heartbeat(env: &TestEnv, seed: HeartbeatSeed<'_>) {
    sqlx::query(
        "INSERT INTO worker_heartbeat
             (instance_id, source_id, started_at, reported_at, state, concurrency,
              image_collections_discovered, image_collections_fetched, images_stored,
              stored_bytes, listing_pages_queued, listing_pages_failed,
              image_collection_fetches_queued, image_collection_fetches_failed,
              image_downloads_queued, image_downloads_failed)
         VALUES ($1::text::uuid, $2::smallint,
                 now() - (($3::bigint + 60) * interval '1 second'),
                 now() - ($3::bigint * interval '1 second'),
                 $4::text::worker_state, $5::bigint,
                 0, 0, $6::bigint, $7::bigint,
                 $8::bigint, $9::bigint, $10::bigint, $11::bigint,
                 $12::bigint, $13::bigint)",
    )
    .bind(seed.instance_id)
    .bind(seed.source_id)
    .bind(seed.reported_secs_ago)
    .bind(seed.state)
    .bind(seed.concurrency)
    .bind(seed.images_stored)
    .bind(seed.stored_bytes)
    .bind(seed.listing_pages.0)
    .bind(seed.listing_pages.1)
    .bind(seed.image_collection_fetches.0)
    .bind(seed.image_collection_fetches.1)
    .bind(seed.image_downloads.0)
    .bind(seed.image_downloads.1)
    .execute(&env.pool)
    .await
    .expect("seed a Heartbeat");
}

async fn seed_listing_page(env: &TestEnv, source_id: i16, url: &str, state: &str) {
    sqlx::query(
        "INSERT INTO listing_page_work
             (source_id, url, order_key, state, claimed_at, lease_expires_at, last_error)
         VALUES ($1, $2::text::http_url, 0, $3::text::work_state,
                 CASE WHEN $3 = 'running' THEN now() END,
                 CASE WHEN $3 = 'running' THEN now() + interval '1 hour' END,
                 CASE WHEN $3 = 'failed' THEN 'listing failed' END)",
    )
    .bind(source_id)
    .bind(url)
    .bind(state)
    .execute(&env.pool)
    .await
    .expect("seed listing page work");
}

async fn seed_fetch_work(env: &TestEnv, source_id: i16, image_collection_ref: &str, state: &str) {
    sqlx::query(
        "INSERT INTO image_collection_fetch_work
             (source_id, image_collection_ref, order_key, state,
              claimed_at, lease_expires_at, last_error)
         VALUES ($1, $2::text::source_ref, 0, $3::text::work_state,
                 CASE WHEN $3 = 'running' THEN now() END,
                 CASE WHEN $3 = 'running' THEN now() + interval '1 hour' END,
                 CASE WHEN $3 = 'failed' THEN 'fetch failed' END)",
    )
    .bind(source_id)
    .bind(image_collection_ref)
    .bind(state)
    .execute(&env.pool)
    .await
    .expect("seed Image Collection fetch work");
}

async fn seed_download_work(env: &TestEnv, source_id: i16, image_ref: &str, state: &str) {
    sqlx::query(
        "INSERT INTO image_download_work
             (source_id, image_ref, order_key, state, claimed_at, lease_expires_at, last_error)
         VALUES ($1, $2::text::source_ref, 0, $3::text::work_state,
                 CASE WHEN $3 = 'running' THEN now() END,
                 CASE WHEN $3 = 'running' THEN now() + interval '1 hour' END,
                 CASE WHEN $3 = 'failed' THEN 'download failed' END)",
    )
    .bind(source_id)
    .bind(image_ref)
    .bind(state)
    .execute(&env.pool)
    .await
    .expect("seed Image download work");
}

async fn json_api_token(env: &TestEnv, api: &Api, login: &str, password: &str) -> String {
    assert!(
        create_admin(env, login, password).await.status.success(),
        "create-admin succeeds"
    );
    let response = reqwest::Client::new()
        .post(api.admin_url("/api/sessions"))
        .json(&serde_json::json!({"login": login, "password": password}))
        .send()
        .await
        .expect("POST /api/sessions");
    assert_eq!(response.status(), StatusCode::OK);
    response.json::<Value>().await.expect("a session token")["token"]
        .as_str()
        .expect("a token")
        .to_string()
}

async fn get_json(api: &Api, token: &str) -> Value {
    let response = reqwest::Client::new()
        .get(api.admin_url("/api/workers"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/workers");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("the dashboard JSON")
}

async fn get_partial(api: &Api, token: &str) -> String {
    let response = reqwest::Client::new()
        .get(api.admin_url("/workers"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /workers");
    assert_eq!(response.status(), StatusCode::OK);
    response.text().await.expect("the Workers table")
}

async fn get_page(api: &Api, token: &str, path: &str) -> String {
    let response = reqwest::Client::new()
        .get(api.admin_url(path))
        .bearer_auth(token)
        .send()
        .await
        .unwrap_or_else(|_| panic!("GET {path}"));
    assert_eq!(response.status(), StatusCode::OK, "{path}");
    response.text().await.expect("a page")
}

async fn get_home(api: &Api, token: &str) -> String {
    let response = reqwest::Client::new()
        .get(api.admin_url("/"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /");
    assert_eq!(response.status(), StatusCode::OK);
    response.text().await.expect("the home page")
}

fn source<'a>(body: &'a Value, name: &str) -> &'a Value {
    body["sources"]
        .as_array()
        .expect("sources")
        .iter()
        .find(|source| source["source"] == name)
        .unwrap_or_else(|| panic!("the dashboard lists the Source {name}: {body}"))
}

fn queue<'a>(source: &'a Value, name: &str) -> &'a Value {
    &source["queues"][name]
}

fn count(source: &Value, queue_name: &str, state: &str) -> i64 {
    queue(source, queue_name)[state]
        .as_i64()
        .unwrap_or_else(|| panic!("{queue_name}.{state}: {source}"))
}

#[tokio::test]
async fn the_dashboard_shows_each_heartbeat_marks_a_stale_one_down_and_prunes_an_old_one() {
    let env = fresh_env().await;
    let source_id = seed_source(&env, "firstview").await;
    let old_id = "00000000-0000-4000-8000-000000000101";
    let alive_id = "00000000-0000-4000-8000-000000000102";
    let stale_id = "00000000-0000-4000-8000-000000000103";

    seed_heartbeat(
        &env,
        HeartbeatSeed {
            instance_id: old_id,
            source_id,
            reported_secs_ago: 25 * 60 * 60,
            state: "fetching",
            concurrency: 2,
            images_stored: 1,
            stored_bytes: 10,
            listing_pages: (1, 0),
            image_collection_fetches: (1, 0),
            image_downloads: (1, 0),
        },
    )
    .await;
    seed_heartbeat(
        &env,
        HeartbeatSeed {
            instance_id: alive_id,
            source_id,
            reported_secs_ago: 0,
            state: "discovering",
            concurrency: 4,
            images_stored: 100,
            stored_bytes: 123_456,
            listing_pages: (7, 1),
            image_collection_fetches: (6, 0),
            image_downloads: (20, 2),
        },
    )
    .await;
    seed_heartbeat(
        &env,
        HeartbeatSeed {
            instance_id: stale_id,
            source_id,
            reported_secs_ago: 60,
            state: "waiting_for_refresh",
            concurrency: 8,
            images_stored: 200,
            stored_bytes: 234_567,
            listing_pages: (0, 0),
            image_collection_fetches: (0, 0),
            image_downloads: (0, 0),
        },
    )
    .await;
    sqlx::query(
        "INSERT INTO worker_heartbeat_budget (instance_id, budget)
         VALUES ($1::text::uuid, 1000000)",
    )
    .bind(alive_id)
    .execute(&env.pool)
    .await
    .expect("seed the Heartbeat's Storage Budget");

    let api = Api::start(&env, &[]).await;
    let token = json_api_token(&env, &api, "workers", "a password").await;
    let body = get_json(&api, &token).await;

    let workers = body["workers"].as_array().expect("workers");
    assert_eq!(workers.len(), 2, "the 25 hour Heartbeat is pruned: {body}");
    let alive = workers
        .iter()
        .find(|worker| worker["instance_id"] == alive_id)
        .expect("the alive Heartbeat");
    assert_eq!(alive["source"], "firstview");
    assert_eq!(alive["state"], "discovering");
    assert_eq!(alive["down"], false);
    assert_eq!(alive["concurrency"], 4);
    assert_eq!(alive["images_stored"], 100);
    assert_eq!(alive["stored_bytes"], 123_456);
    assert_eq!(alive["storage_budget"], 1_000_000);
    assert_eq!(alive["queues"]["listing_pages"]["queued"], 7);
    assert_eq!(alive["queues"]["listing_pages"]["failed"], 1);
    assert_eq!(alive["queues"]["image_collection_fetches"]["queued"], 6);
    assert_eq!(alive["queues"]["image_downloads"]["queued"], 20);
    assert_eq!(alive["queues"]["image_downloads"]["failed"], 2);
    assert!(alive["started_at"].is_string(), "the start is shown");
    assert!(
        alive["last_seen_at"].is_string(),
        "the last report is shown"
    );

    let stale = workers
        .iter()
        .find(|worker| worker["instance_id"] == stale_id)
        .expect("the stale Heartbeat");
    assert_eq!(stale["down"], true, "a report older than 30s is down");
    assert!(
        !workers.iter().any(|worker| worker["instance_id"] == old_id),
        "the 25 hour Heartbeat is gone: {body}"
    );

    let home = get_home(&api, &token).await;
    for figure in [
        "firstview",
        "discovering",
        "waiting_for_refresh",
        "123456",
        "1000000",
        "down",
    ] {
        assert!(
            home.contains(figure),
            "the home page shows {figure}: {home}"
        );
    }
    assert!(
        !home.contains(old_id),
        "the pruned Heartbeat is on no row: {home}"
    );
    assert!(
        home.contains("hx-get=\"/workers\"") && home.contains("hx-trigger=\"every 5s\""),
        "the table refreshes itself with htmx: {home}"
    );
    let partial = get_partial(&api, &token).await;
    assert!(
        partial.contains("id=\"workers\"") && partial.contains("firstview"),
        "the refreshed table is the dashboard rows alone: {partial}"
    );
    assert!(
        !partial.contains("Signed in as"),
        "the refreshed table is not the whole page: {partial}"
    );
}

#[tokio::test]
async fn each_source_and_queue_shows_its_queued_running_and_failed_units() {
    let env = fresh_env().await;
    let firstview = seed_source(&env, "firstview").await;
    let other = seed_source(&env, "other").await;

    let designer = seed_designer(&env, "Queue Designer").await;
    let collection = seed_collection(
        &env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    for state in ["queued", "running", "failed", "done"] {
        let image_collection = seed_image_collection(
            &env,
            collection,
            "runway",
            &format!("image-collection-{state}"),
        )
        .await;
        seed_image_at(&env, image_collection, &format!("image-{state}"), 0, true).await;
        seed_listing_page(
            &env,
            firstview,
            &format!("https://firstview.example/listing-{state}"),
            state,
        )
        .await;
        seed_fetch_work(&env, firstview, &format!("image-collection-{state}"), state).await;
        seed_download_work(&env, firstview, &format!("image-{state}"), state).await;
    }
    seed_listing_page(
        &env,
        other,
        "https://other.example/listing-queued",
        "queued",
    )
    .await;

    let api = Api::start(&env, &[]).await;
    let token = json_api_token(&env, &api, "queue", "a password").await;
    let body = get_json(&api, &token).await;

    let firstview_row = source(&body, "firstview");
    for queue_name in [
        "listing_pages",
        "image_collection_fetches",
        "image_downloads",
    ] {
        assert_eq!(
            count(firstview_row, queue_name, "queued"),
            1,
            "{queue_name}"
        );
        assert_eq!(
            count(firstview_row, queue_name, "running"),
            1,
            "{queue_name}"
        );
        assert_eq!(
            count(firstview_row, queue_name, "failed"),
            1,
            "{queue_name}"
        );
    }

    let other_row = source(&body, "other");
    assert_eq!(count(other_row, "listing_pages", "queued"), 1);
    assert_eq!(count(other_row, "listing_pages", "running"), 0);
    assert_eq!(count(other_row, "listing_pages", "failed"), 0);
    assert_eq!(count(other_row, "image_collection_fetches", "queued"), 0);
    assert_eq!(count(other_row, "image_downloads", "failed"), 0);

    let home = get_home(&api, &token).await;
    assert!(
        home.contains("firstview") && home.contains("other"),
        "{home}"
    );
    assert!(
        home.contains("listing pages"),
        "the queues are named: {home}"
    );
}

#[tokio::test]
async fn each_queues_failed_count_links_to_its_failed_work_page() {
    let env = fresh_env().await;
    let firstview = seed_source(&env, "firstview").await;
    let designer = seed_designer(&env, "Failed Work").await;
    let collection = seed_collection(
        &env,
        designer,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image_collection =
        seed_image_collection(&env, collection, "runway", "failed-collection").await;
    seed_image_at(&env, image_collection, "failed-image", 0, true).await;
    seed_listing_page(
        &env,
        firstview,
        "https://firstview.example/women",
        "failed",
    )
    .await;
    seed_fetch_work(&env, firstview, "failed-collection", "failed").await;
    seed_download_work(&env, firstview, "failed-image", "failed").await;

    let api = Api::start(&env, &[]).await;
    let token = json_api_token(&env, &api, "links", "a password").await;

    for dashboard in [get_home(&api, &token).await, get_partial(&api, &token).await] {
        for path in [
            "/sources/firstview/failed/listing_page",
            "/sources/firstview/failed/image_collection_fetch",
            "/sources/firstview/failed/image_download",
        ] {
            assert!(
                dashboard.contains(&format!("href=\"{path}\"")),
                "the failed count links to {path}: {dashboard}"
            );
        }
    }

    for (path, reference, error) in [
        (
            "/sources/firstview/failed/listing_page",
            "https://firstview.example/women",
            "listing failed",
        ),
        (
            "/sources/firstview/failed/image_collection_fetch",
            "failed-collection",
            "fetch failed",
        ),
        (
            "/sources/firstview/failed/image_download",
            "failed-image",
            "download failed",
        ),
    ] {
        let page = get_page(&api, &token, path).await;
        assert!(
            page.contains(reference),
            "the page lists {reference}: {page}"
        );
        assert!(
            page.contains(error),
            "the page shows the last error: {page}"
        );
        assert!(
            page.contains("href=\"/\""),
            "the page links back to the dashboard: {page}"
        );
    }
}

#[tokio::test]
async fn a_paused_source_and_a_storage_budget_override_are_shown() {
    let env = fresh_env().await;
    let source_id = seed_source(&env, "firstview").await;

    let api = Api::start(&env, &[]).await;
    let token = json_api_token(&env, &api, "paused", "a password").await;
    let admin_id: i64 = sqlx::query_scalar("SELECT id FROM admin WHERE login = 'paused'")
        .fetch_one(&env.pool)
        .await
        .expect("read the seeded Admin");
    sqlx::query("INSERT INTO source_pause (source_id, paused_by) VALUES ($1, $2)")
        .bind(source_id)
        .bind(admin_id)
        .execute(&env.pool)
        .await
        .expect("pause the Source");
    sqlx::query("INSERT INTO storage_budget_override (budget, set_by) VALUES (5000000, $1)")
        .bind(admin_id)
        .execute(&env.pool)
        .await
        .expect("set the Storage Budget override");

    let body = get_json(&api, &token).await;
    assert_eq!(body["storage_budget_override"], 5_000_000);
    assert_eq!(source(&body, "firstview")["paused"], true);

    let home = get_home(&api, &token).await;
    assert!(
        home.contains("paused"),
        "the Source's pause is shown: {home}"
    );
    assert!(
        home.contains("5000000"),
        "the Storage Budget override is shown: {home}"
    );
}

#[tokio::test]
async fn an_invalid_worker_down_after_exits_non_zero_and_names_it() {
    let env = fresh_env().await;
    for value in ["soon", "0s"] {
        let output = command(&env)
            .env("RUNWAY_WORKER_DOWN_AFTER", value)
            .env("RUST_LOG", "warn")
            .output()
            .await
            .expect("runway-api exits");
        assert!(
            !output.status.success(),
            "RUNWAY_WORKER_DOWN_AFTER={value} exits non-zero: {}",
            output.status
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            text.contains("RUNWAY_WORKER_DOWN_AFTER"),
            "the error names RUNWAY_WORKER_DOWN_AFTER: {text}"
        );
    }
}

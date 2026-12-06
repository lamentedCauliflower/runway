//! The Admin Console's Admins page and audit log: creating and disabling
//! Admins, the audit entries both actions write, paging the log, and the JSON
//! admin API that calls the same code.

mod harness;

use harness::{Api, TestEnv, create_admin, fresh_env};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

/// A client that does not follow redirects, so an action's 303 is visible.
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

async fn sign_in(api: &Api, login: &str, password: &str) -> reqwest::Response {
    let body = serde_urlencoded::to_string([("login", login), ("password", password)])
        .expect("a URL-encoded sign-in form");
    client()
        .post(api.admin_url("/sign-in"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /sign-in")
}

fn session_cookie(response: &reqwest::Response) -> String {
    response
        .headers()
        .get(SET_COOKIE)
        .expect("a sign-in sets the session cookie")
        .to_str()
        .expect("a cookie header")
        .split(';')
        .next()
        .expect("the cookie pair")
        .to_string()
}

async fn sign_in_ok(api: &Api, login: &str, password: &str) -> String {
    let response = sign_in(api, login, password).await;
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "sign-in answers 303"
    );
    session_cookie(&response)
}

/// The CSRF token an Admins page puts in its forms.
fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

async fn admins_page(api: &Api, cookie: &str) -> (StatusCode, String) {
    let response = client()
        .get(api.admin_url("/admins"))
        .header(COOKIE, cookie)
        .send()
        .await
        .expect("GET /admins");
    let status = response.status();
    (status, response.text().await.expect("the Admins page"))
}

async fn create_admin_form(
    api: &Api,
    cookie: &str,
    login: &str,
    password: &str,
    csrf: Option<&str>,
) -> reqwest::Response {
    let mut fields = vec![("login", login), ("password", password)];
    if let Some(csrf) = csrf {
        fields.push(("csrf_token", csrf));
    }
    let body = serde_urlencoded::to_string(fields).expect("a URL-encoded form");
    client()
        .post(api.admin_url("/admins"))
        .header(COOKIE, cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await
        .expect("POST /admins")
}

async fn disable_form(api: &Api, cookie: &str, id: i64, csrf: Option<&str>) -> reqwest::Response {
    let mut request = client()
        .post(api.admin_url(&format!("/admins/{id}/disable")))
        .header(COOKIE, cookie);
    if let Some(csrf) = csrf {
        let body = serde_urlencoded::to_string([("csrf_token", csrf)]).expect("a form");
        request = request
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(body);
    }
    request.send().await.expect("POST /admins/{id}/disable")
}

async fn json_session(api: &Api, login: &str, password: &str) -> String {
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

async fn audit(api: &Api, token: &str, query: &str) -> Value {
    let response = client()
        .get(api.admin_url(&format!("/api/audit{query}")))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/audit");
    assert_eq!(response.status(), StatusCode::OK, "GET /api/audit{query}");
    response.json().await.expect("a JSON audit page")
}

async fn admins_json(api: &Api, token: &str) -> Value {
    let response = client()
        .get(api.admin_url("/api/admins"))
        .bearer_auth(token)
        .send()
        .await
        .expect("GET /api/admins");
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.expect("a JSON Admin list")
}

async fn admin_id(env: &TestEnv, login: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM admin WHERE login = $1::text")
        .bind(login)
        .fetch_one(&env.pool)
        .await
        .expect("read the Admin's id")
}

#[tokio::test]
async fn an_admin_creates_another_who_signs_in_and_the_audit_log_names_both() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "alice", "alice password").await;

    let (status, page) = admins_page(&api, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert!(page.contains("alice"), "the Admins page names alice");
    assert!(page.contains("Create an Admin"), "the page has the form");

    let created = create_admin_form(
        &api,
        &cookie,
        "bob",
        "bob password",
        Some(&csrf_token(&page)),
    )
    .await;
    assert_eq!(
        created.status(),
        StatusCode::SEE_OTHER,
        "creating answers 303"
    );
    assert_eq!(
        created
            .headers()
            .get(LOCATION)
            .and_then(|l| l.to_str().ok()),
        Some("/admins")
    );

    let (_, page) = admins_page(&api, &cookie).await;
    assert!(page.contains("bob"), "the Admins page names bob");

    let bob = sign_in(&api, "bob", "bob password").await;
    assert_eq!(bob.status(), StatusCode::SEE_OTHER, "bob can sign in");
    let bob_cookie = session_cookie(&bob);

    let page = client()
        .get(api.admin_url("/audit"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /audit");
    assert_eq!(page.status(), StatusCode::OK);
    let html = page.text().await.expect("the audit page");
    assert!(html.contains("admin_created"), "the log shows the kind");
    assert!(html.contains("alice"), "the log names the acting Admin");
    assert!(html.contains("bob"), "the log names the created Admin");

    let alice_token = json_session(&api, "alice", "alice password").await;
    let page = audit(&api, &alice_token, "").await;
    let entries = page["items"].as_array().expect("entries");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["kind"], "admin_created");
    assert_eq!(entries[0]["admin"], "alice");
    assert!(entries[0]["acted_at"].is_string());
    let targets = entries[0]["targets"].as_array().expect("targets");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0]["kind"], "admin");
    assert_eq!(targets[0]["label"], "bob");
    assert_eq!(
        entries[0]["parameters"]
            .as_array()
            .expect("parameters")
            .len(),
        0
    );

    // bob's session works, and it is the one the audit names.
    let session = client()
        .get(api.admin_url("/api/session"))
        .header(COOKIE, &bob_cookie)
        .send()
        .await
        .expect("GET /api/session as bob");
    assert_eq!(session.status(), StatusCode::OK);
}

#[tokio::test]
async fn disabling_an_admin_ends_their_cookie_and_bearer_sessions_and_they_cannot_sign_in() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let alice = json_session(&api, "alice", "alice password").await;

    let created = client()
        .post(api.admin_url("/api/admins"))
        .bearer_auth(&alice)
        .json(&serde_json::json!({"login": "bob", "password": "bob password"}))
        .send()
        .await
        .expect("POST /api/admins");
    assert_eq!(created.status(), StatusCode::CREATED);
    let created: Value = created.json().await.expect("the created Admin");
    assert_eq!(
        created["declared"],
        serde_json::json!(false),
        "a Console-created Admin is not declared"
    );
    let bob_id = created["id"].as_i64().expect("bob's id");

    let bob_cookie = sign_in_ok(&api, "bob", "bob password").await;
    let bob_token = json_session(&api, "bob", "bob password").await;

    let disabled = client()
        .post(api.admin_url(&format!("/api/admins/{bob_id}/disable")))
        .bearer_auth(&alice)
        .send()
        .await
        .expect("POST /api/admins/{id}/disable");
    assert_eq!(disabled.status(), StatusCode::NO_CONTENT);

    let cookie_after = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &bob_cookie)
        .send()
        .await
        .expect("GET / with bob's cookie");
    assert_eq!(
        cookie_after.status(),
        StatusCode::SEE_OTHER,
        "bob's cookie is dead"
    );

    let bearer_after = client()
        .get(api.admin_url("/api/session"))
        .bearer_auth(&bob_token)
        .send()
        .await
        .expect("GET /api/session with bob's bearer");
    assert_eq!(
        bearer_after.status(),
        StatusCode::UNAUTHORIZED,
        "bob's bearer is dead"
    );

    let sign_in_after = sign_in(&api, "bob", "bob password").await;
    assert_eq!(
        sign_in_after.status(),
        StatusCode::UNAUTHORIZED,
        "bob cannot sign in"
    );

    let admins = admins_json(&api, &alice).await;
    let bob = admins["items"]
        .as_array()
        .expect("admins")
        .iter()
        .find(|admin| admin["login"] == "bob")
        .expect("bob is listed");
    assert_eq!(bob["disabled"], true);

    let page = audit(&api, &alice, "").await;
    let entries = page["items"].as_array().expect("entries");
    assert_eq!(entries.len(), 2, "the create and the disable");
    let disabled = entries
        .iter()
        .find(|entry| entry["kind"] == "admin_disabled")
        .expect("the disable is logged");
    assert_eq!(disabled["admin"], "alice");
    assert_eq!(disabled["targets"][0]["label"], "bob");
}

#[tokio::test]
async fn an_admin_cannot_disable_themself() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "alice", "alice password").await;
    let (_, page) = admins_page(&api, &cookie).await;
    let csrf = csrf_token(&page);
    let id = admin_id(&env, "alice").await;

    let refused = disable_form(&api, &cookie, id, Some(&csrf)).await;
    assert_eq!(
        refused.status(),
        StatusCode::CONFLICT,
        "the disable is refused"
    );
    let body = refused.text().await.expect("the refusal");
    assert!(
        body.contains("cannot disable themself"),
        "the refusal says why"
    );

    let home = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET / after the refused disable");
    assert_eq!(home.status(), StatusCode::OK, "alice is still signed in");

    let token = json_session(&api, "alice", "alice password").await;
    let refused = client()
        .post(api.admin_url(&format!("/api/admins/{id}/disable")))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/admins/{id}/disable for alice");
    assert_eq!(refused.status(), StatusCode::CONFLICT);
    let body: Value = refused.json().await.expect("the JSON refusal");
    assert_eq!(body["error"]["code"], "cannot_disable_self");

    let page = audit(&api, &token, "").await;
    assert!(
        page["items"]
            .as_array()
            .expect("entries")
            .iter()
            .all(|entry| entry["kind"] != "admin_disabled"),
        "no disable was logged"
    );
}

#[tokio::test]
async fn the_audit_log_pages_newest_first_without_repeats() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;

    for login in ["bob", "carol", "dave"] {
        let response = client()
            .post(api.admin_url("/api/admins"))
            .bearer_auth(&token)
            .json(&serde_json::json!({"login": login, "password": "a password"}))
            .send()
            .await
            .expect("POST /api/admins");
        assert_eq!(response.status(), StatusCode::CREATED, "create {login}");
    }

    let first = audit(&api, &token, "?page_size=2").await;
    let first_items = first["items"].as_array().expect("the first page");
    assert_eq!(first_items.len(), 2);
    assert_eq!(first_items[0]["targets"][0]["label"], "dave");
    assert_eq!(first_items[1]["targets"][0]["label"], "carol");
    let cursor = first["next_cursor"].as_str().expect("a next cursor");

    let second = audit(&api, &token, &format!("?page_size=2&cursor={cursor}")).await;
    let second_items = second["items"].as_array().expect("the second page");
    assert_eq!(second_items.len(), 1);
    assert_eq!(second_items[0]["targets"][0]["label"], "bob");
    assert!(
        second["next_cursor"].is_null(),
        "the last page has no cursor"
    );

    let ids: Vec<i64> = first_items
        .iter()
        .chain(second_items)
        .map(|entry| entry["id"].as_i64().expect("an id"))
        .collect();
    assert_eq!(ids.len(), 3);
    assert!(ids.windows(2).all(|pair| pair[0] > pair[1]), "newest first");
}

#[tokio::test]
async fn each_action_is_refused_without_a_csrf_token_over_a_cookie_session() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "alice", "alice password").await;
    let (_, page) = admins_page(&api, &cookie).await;
    let csrf = csrf_token(&page);

    let refused = create_admin_form(&api, &cookie, "bob", "bob password", None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "create needs the token"
    );
    let token = json_session(&api, "alice", "alice password").await;
    assert_eq!(
        admins_json(&api, &token).await["items"]
            .as_array()
            .expect("admins")
            .len(),
        1,
        "no Admin was created"
    );

    assert_eq!(
        create_admin_form(&api, &cookie, "bob", "bob password", Some(&csrf))
            .await
            .status(),
        StatusCode::SEE_OTHER
    );
    let bob_id = admin_id(&env, "bob").await;
    let refused = disable_form(&api, &cookie, bob_id, None).await;
    assert_eq!(
        refused.status(),
        StatusCode::FORBIDDEN,
        "disable needs the token"
    );
    let admins = admins_json(&api, &token).await;
    let bob = admins["items"]
        .as_array()
        .expect("admins")
        .iter()
        .find(|admin| admin["login"] == "bob")
        .expect("bob is listed");
    assert_eq!(bob["disabled"], false, "bob is still enabled");

    // A bearer session needs no CSRF token: no browser sends that header.
    let disabled = client()
        .post(api.admin_url(&format!("/api/admins/{bob_id}/disable")))
        .bearer_auth(&token)
        .send()
        .await
        .expect("POST /api/admins/{id}/disable as a bearer");
    assert_eq!(disabled.status(), StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn the_audit_log_renders_every_kind_including_later_tickets_own() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "alice", "alice password")
            .await
            .status
            .success()
    );
    assert!(
        create_admin(&env, "bob", "bob password")
            .await
            .status
            .success()
    );
    let alice = admin_id(&env, "alice").await;
    let bob = admin_id(&env, "bob").await;
    let survivor = harness::seed_designer(&env, "Chanel").await;
    let merged = harness::seed_designer(&env, "Chanel Paris").await;
    let collection = harness::seed_collection(
        &env,
        survivor,
        2024,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let merged_collection = harness::seed_collection(
        &env,
        survivor,
        1999,
        "year_only",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let image = harness::seed_image(&env, "Dior", "look-1", "image-1").await;
    let api_key = harness::seed_client(&env, "a-client", "abcdef0123").await;
    let client_id: i64 = sqlx::query_scalar("SELECT id FROM client WHERE name = 'a-client'")
        .fetch_one(&env.pool)
        .await
        .expect("the seeded Client");
    let source: i16 = sqlx::query_scalar("SELECT id FROM source WHERE name = 'firstview'")
        .fetch_one(&env.pool)
        .await
        .expect("the seeded Source");

    let mut tx = env.pool.begin().await.expect("a transaction");

    // 0022's nine kinds: Admins, Clients, API keys, Sources and the budget.
    let created = seed_action(&mut tx, alice, "admin_created").await;
    sqlx::query("INSERT INTO admin_action_admin (action_id, admin_id) VALUES ($1, $2)")
        .bind(created)
        .bind(bob)
        .execute(&mut *tx)
        .await
        .expect("the created Admin");
    let disabled = seed_action(&mut tx, alice, "admin_disabled").await;
    sqlx::query("INSERT INTO admin_action_admin (action_id, admin_id) VALUES ($1, $2)")
        .bind(disabled)
        .bind(bob)
        .execute(&mut *tx)
        .await
        .expect("the disabled Admin");
    let registered = seed_action(&mut tx, alice, "client_registered").await;
    sqlx::query("INSERT INTO admin_action_client (action_id, client_id) VALUES ($1, $2)")
        .bind(registered)
        .bind(client_id)
        .execute(&mut *tx)
        .await
        .expect("the registered Client");
    let issued = seed_action(&mut tx, alice, "api_key_issued").await;
    sqlx::query("INSERT INTO admin_action_api_key (action_id, api_key_id) VALUES ($1, $2)")
        .bind(issued)
        .bind(api_key)
        .execute(&mut *tx)
        .await
        .expect("the issued API key");
    let revoked = seed_action(&mut tx, alice, "api_key_revoked").await;
    sqlx::query("INSERT INTO admin_action_api_key (action_id, api_key_id) VALUES ($1, $2)")
        .bind(revoked)
        .bind(api_key)
        .execute(&mut *tx)
        .await
        .expect("the revoked API key");
    let paused = seed_action(&mut tx, alice, "source_paused").await;
    sqlx::query("INSERT INTO admin_action_source (action_id, source_id) VALUES ($1, $2)")
        .bind(paused)
        .bind(source)
        .execute(&mut *tx)
        .await
        .expect("the paused Source");
    let resumed = seed_action(&mut tx, alice, "source_resumed").await;
    sqlx::query("INSERT INTO admin_action_source (action_id, source_id) VALUES ($1, $2)")
        .bind(resumed)
        .bind(source)
        .execute(&mut *tx)
        .await
        .expect("the resumed Source");
    let budget = seed_action(&mut tx, alice, "storage_budget_set").await;
    sqlx::query("INSERT INTO admin_action_storage_budget (action_id, budget) VALUES ($1, 1024)")
        .bind(budget)
        .execute(&mut *tx)
        .await
        .expect("the budget parameter");
    seed_action(&mut tx, alice, "storage_budget_cleared").await;

    // 0023's seven catalogue kinds, and each kind of record they name.
    let retried = seed_action(&mut tx, alice, "failed_work_retried").await;
    sqlx::query("INSERT INTO admin_action_source (action_id, source_id) VALUES ($1, $2)")
        .bind(retried)
        .bind(source)
        .execute(&mut *tx)
        .await
        .expect("the retried Source");
    sqlx::query(
        "INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
         VALUES ($1, 'image_download', 2)",
    )
    .bind(retried)
    .execute(&mut *tx)
    .await
    .expect("the retry parameter");

    let hidden = seed_action(&mut tx, alice, "record_hidden").await;
    sqlx::query(
        "INSERT INTO admin_action_designer (action_id, designer_id, role)
         VALUES ($1, $2, 'subject')",
    )
    .bind(hidden)
    .bind(survivor)
    .execute(&mut *tx)
    .await
    .expect("the hidden Designer");
    sqlx::query(
        "INSERT INTO admin_action_hide_reason (action_id, reason) VALUES ($1, 'a test reason')",
    )
    .bind(hidden)
    .execute(&mut *tx)
    .await
    .expect("the hide reason");

    let unhidden = seed_action(&mut tx, alice, "record_unhidden").await;
    sqlx::query(
        "INSERT INTO admin_action_collection (action_id, collection_id, role)
         VALUES ($1, $2, 'subject')",
    )
    .bind(unhidden)
    .bind(merged_collection)
    .execute(&mut *tx)
    .await
    .expect("the unhidden Collection");

    let hidden_image_collection = seed_action(&mut tx, alice, "record_hidden").await;
    sqlx::query(
        "INSERT INTO admin_action_image_collection (action_id, image_collection_id)
         VALUES ($1, $2)",
    )
    .bind(hidden_image_collection)
    .bind(image.image_collection_id)
    .execute(&mut *tx)
    .await
    .expect("the hidden Image Collection");

    let hidden_image = seed_action(&mut tx, alice, "record_hidden").await;
    sqlx::query("INSERT INTO admin_action_image (action_id, image_id) VALUES ($1, $2)")
        .bind(hidden_image)
        .bind(image.image_id)
        .execute(&mut *tx)
        .await
        .expect("the hidden Image");

    let approved = seed_action(&mut tx, alice, "merge_candidate_approved").await;
    sqlx::query(
        "INSERT INTO admin_action_designer (action_id, designer_id, role)
         VALUES ($1, $2, 'survivor'), ($1, $3, 'merged')",
    )
    .bind(approved)
    .bind(survivor)
    .bind(merged)
    .execute(&mut *tx)
    .await
    .expect("the approved Merge Candidate");

    let rejected = seed_action(&mut tx, alice, "merge_candidate_rejected").await;
    sqlx::query(
        "INSERT INTO admin_action_designer (action_id, designer_id, role)
         VALUES ($1, $2, 'subject'), ($1, $3, 'subject')",
    )
    .bind(rejected)
    .bind(survivor)
    .bind(merged)
    .execute(&mut *tx)
    .await
    .expect("the rejected Merge Candidate");

    let designers_merged = seed_action(&mut tx, alice, "designers_merged").await;
    sqlx::query(
        "INSERT INTO admin_action_designer (action_id, designer_id, role)
         VALUES ($1, $2, 'survivor'), ($1, $3, 'merged')",
    )
    .bind(designers_merged)
    .bind(survivor)
    .bind(merged)
    .execute(&mut *tx)
    .await
    .expect("the Merge targets");

    let collections_merged = seed_action(&mut tx, alice, "collections_merged").await;
    sqlx::query(
        "INSERT INTO admin_action_collection (action_id, collection_id, role)
         VALUES ($1, $2, 'survivor'), ($1, $3, 'merged')",
    )
    .bind(collections_merged)
    .bind(collection)
    .bind(merged_collection)
    .execute(&mut *tx)
    .await
    .expect("the Collection Merge targets");

    tx.commit().await.expect("commit the seeded actions");

    let api = Api::start(&env, &[]).await;
    let token = json_session(&api, "alice", "alice password").await;
    let page = audit(&api, &token, "?page_size=25").await;
    let entries = page["items"].as_array().expect("entries");
    assert_eq!(entries.len(), 18, "every seeded action is on the page");

    let mut kinds: Vec<&str> = entries
        .iter()
        .map(|entry| entry["kind"].as_str().expect("a kind"))
        .collect();
    kinds.sort_unstable();
    kinds.dedup();
    let mut expected = vec![
        "admin_created",
        "admin_disabled",
        "api_key_issued",
        "api_key_revoked",
        "client_registered",
        "collections_merged",
        "designers_merged",
        "failed_work_retried",
        "merge_candidate_approved",
        "merge_candidate_rejected",
        "record_hidden",
        "record_unhidden",
        "source_paused",
        "source_resumed",
        "storage_budget_cleared",
        "storage_budget_set",
    ];
    expected.sort_unstable();
    assert_eq!(kinds, expected, "all sixteen kinds render");

    let entry = |kind: &str| {
        entries
            .iter()
            .find(|entry| entry["kind"] == kind)
            .unwrap_or_else(|| panic!("the {kind} entry"))
    };
    let budget = entry("storage_budget_set");
    assert_eq!(budget["parameters"][0], "storage budget 1024");
    let retried = entry("failed_work_retried");
    assert_eq!(
        retried["parameters"][0],
        "retried image_download, enqueued 2"
    );
    assert_eq!(retried["targets"][0]["label"], "firstview");

    let merged_entry = entry("designers_merged");
    let labels: Vec<&str> = merged_entry["targets"]
        .as_array()
        .expect("targets")
        .iter()
        .map(|target| target["label"].as_str().expect("a label"))
        .collect();
    assert!(labels.contains(&"Chanel (survivor)"), "labels: {labels:?}");
    assert!(
        labels.contains(&"Chanel Paris (merged)"),
        "labels: {labels:?}"
    );
    let collections = entry("collections_merged");
    let labels: Vec<&str> = collections["targets"]
        .as_array()
        .expect("targets")
        .iter()
        .map(|target| target["label"].as_str().expect("a label"))
        .collect();
    assert!(labels.contains(&"Chanel 2024 (survivor)"), "{labels:?}");
    assert!(labels.contains(&"Chanel 1999 (merged)"), "{labels:?}");

    let hidden = entries
        .iter()
        .find(|entry| {
            entry["kind"] == "record_hidden" && entry["targets"][0]["label"] == "Chanel (subject)"
        })
        .expect("the record_hidden entry naming the Designer");
    assert_eq!(hidden["parameters"][0], "reason a test reason");
    let unhidden = entry("record_unhidden");
    assert_eq!(unhidden["targets"][0]["label"], "Chanel 1999 (subject)");
    assert!(
        entries
            .iter()
            .any(|entry| entry["targets"][0]["label"] == "look-1"),
        "the hidden Image Collection renders"
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["targets"][0]["label"] == "image-1"),
        "the hidden Image renders"
    );

    let html = client()
        .get(api.admin_url("/audit"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /audit");
    assert_eq!(html.status(), StatusCode::OK);
    let html = html.text().await.expect("the audit page");
    assert!(html.contains("designers_merged"));
    assert!(html.contains("storage budget 1024"));
}

/// Seed one audit action of `kind` by `actor`, and return its id.
async fn seed_action(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    actor: i64,
    kind: &str,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO admin_action (admin_id, kind) VALUES ($1, $2::admin_action_kind)
         RETURNING id",
    )
    .bind(actor)
    .bind(kind)
    .fetch_one(&mut **tx)
    .await
    .unwrap_or_else(|error| panic!("seed a {kind} action: {error}"))
}

#[tokio::test]
async fn the_admin_openapi_document_lists_the_new_actions() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json");
    assert_eq!(response.status(), StatusCode::OK);
    let text = response.text().await.expect("the document");
    oas3::from_json(&text).expect("the document parses as OpenAPI 3.1");
    let document: Value = serde_json::from_str(&text).expect("the document is JSON");
    assert!(document["paths"]["/api/admins"]["get"].is_object());
    assert!(document["paths"]["/api/admins"]["post"].is_object());
    assert!(document["paths"]["/api/admins/{id}/disable"]["post"].is_object());
    assert!(document["paths"]["/api/audit"]["get"].is_object());
    for schema in ["AdminSummary", "ClientItem", "ApiKeyItem"] {
        assert_eq!(
            document["components"]["schemas"][schema]["properties"]["declared"]["type"],
            serde_json::json!("boolean"),
            "{schema} documents its declared field"
        );
    }
    for path in [
        "/api/admins/{id}/disable",
        "/api/clients/{id}/keys",
        "/api/keys/{id}/revoke",
    ] {
        assert!(
            document["paths"][path]["post"]["responses"]["409"].is_object(),
            "{path} documents its 409 response"
        );
    }
}

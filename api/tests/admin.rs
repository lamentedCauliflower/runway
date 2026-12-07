//! The Admin Console: `create-admin`, sign-in and sign-out, the session
//! cookie, CSRF, the JSON admin API and its OpenAPI document.

mod harness;

use harness::{Api, TestEnv, create_admin, fresh_env};
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, COOKIE, LOCATION, SET_COOKIE};
use reqwest::redirect::Policy;
use serde_json::Value;

/// A client that does not follow redirects, so a sign-in's 303 is visible.
fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("an HTTP client")
}

async fn sign_in(
    api: &Api,
    login: &str,
    password: &str,
    extra: &[(&str, &str)],
) -> reqwest::Response {
    let body = serde_urlencoded::to_string([("login", login), ("password", password)])
        .expect("a URL-encoded sign-in form");
    let mut request = client()
        .post(api.admin_url("/sign-in"))
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body);
    for (name, value) in extra {
        request = request.header(*name, *value);
    }
    request.send().await.expect("POST /sign-in")
}

/// The session cookie a sign-in answered with, as a `Cookie` header value.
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

fn set_cookie(response: &reqwest::Response) -> String {
    response
        .headers()
        .get(SET_COOKIE)
        .expect("a session response sets the cookie")
        .to_str()
        .expect("a cookie header")
        .to_string()
}

/// The CSRF token the home page puts in its sign-out form.
fn csrf_token(html: &str) -> String {
    const FIELD: &str = "name=\"csrf_token\" value=\"";
    let start = html.find(FIELD).expect("the home page has a CSRF field") + FIELD.len();
    html[start..]
        .split('"')
        .next()
        .expect("a CSRF token")
        .to_string()
}

async fn sign_in_ok(api: &Api, login: &str, password: &str) -> String {
    let response = sign_in(api, login, password, &[]).await;
    assert_eq!(
        response.status(),
        StatusCode::SEE_OTHER,
        "sign-in answers 303"
    );
    session_cookie(&response)
}

#[tokio::test]
async fn create_admin_creates_one_on_an_empty_table_and_refuses_a_taken_or_invalid_login() {
    let env = fresh_env().await;

    let created = create_admin(&env, "alice", "correct horse").await;
    assert!(
        created.status.success(),
        "create-admin exits 0: {} {}",
        created.stdout,
        created.stderr
    );
    assert!(
        !created.stdout.contains("correct horse"),
        "the password is not printed"
    );

    let api = Api::start(&env, &[]).await;
    let response = sign_in(&api, "alice", "correct horse", &[]).await;
    assert_eq!(response.status(), StatusCode::SEE_OTHER);
    let cookie = session_cookie(&response);
    let home = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /");
    assert_eq!(home.status(), StatusCode::OK);
    let html = home.text().await.expect("the home page");
    assert!(html.contains("alice"), "the home page names the Admin");
    assert!(
        html.contains("Sign out"),
        "the home page has a sign-out button"
    );

    let taken = create_admin(&env, "alice", "another password").await;
    assert!(!taken.status.success(), "a taken login exits non-zero");
    assert!(
        taken.stderr.contains("already taken"),
        "the refusal names the taken login: {}",
        taken.stderr
    );

    let invalid = create_admin(&env, "Alice", "a password").await;
    assert!(!invalid.status.success(), "an invalid login exits non-zero");
    assert!(
        invalid.stderr.contains("invalid"),
        "the refusal names the invalid login: {}",
        invalid.stderr
    );
}

#[tokio::test]
async fn a_wrong_password_and_an_unknown_login_answer_the_same_and_a_page_redirects() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "bob", "right password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;

    let wrong = sign_in(&api, "bob", "wrong password", &[]).await;
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
    let wrong_body = wrong.text().await.expect("the failed sign-in page");

    let unknown = sign_in(&api, "nobody", "right password", &[]).await;
    assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
    let unknown_body = unknown.text().await.expect("the failed sign-in page");
    assert_eq!(
        wrong_body, unknown_body,
        "a wrong password and an unknown login answer the same"
    );
    assert!(
        wrong_body.contains("The login or password is incorrect."),
        "the message names neither the login nor the password"
    );

    let page = client()
        .get(api.admin_url("/"))
        .send()
        .await
        .expect("GET / without a session");
    assert_eq!(page.status(), StatusCode::SEE_OTHER);
    assert_eq!(
        page.headers().get(LOCATION).and_then(|l| l.to_str().ok()),
        Some("/sign-in"),
        "a page without a session redirects to sign-in"
    );
}

#[tokio::test]
async fn a_cross_site_sign_in_is_refused_on_both_paths() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "heidi", "a password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;

    let form = sign_in(
        &api,
        "heidi",
        "a password",
        &[("Sec-Fetch-Site", "cross-site")],
    )
    .await;
    assert_eq!(
        form.status(),
        StatusCode::FORBIDDEN,
        "a cross-site form sign-in is refused"
    );

    let json = client()
        .post(api.admin_url("/api/sessions"))
        .header("Sec-Fetch-Site", "cross-site")
        .json(&serde_json::json!({"login": "heidi", "password": "a password"}))
        .send()
        .await
        .expect("POST /api/sessions cross-site");
    assert_eq!(
        json.status(),
        StatusCode::FORBIDDEN,
        "a cross-site JSON sign-in is refused"
    );

    let same_origin = sign_in(
        &api,
        "heidi",
        "a password",
        &[("Sec-Fetch-Site", "same-origin")],
    )
    .await;
    assert_eq!(
        same_origin.status(),
        StatusCode::SEE_OTHER,
        "a same-origin sign-in still works"
    );
}

#[tokio::test]
async fn the_cookie_is_secure_only_behind_https_and_a_session_expires() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "carol", "a password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[("RUNWAY_ADMIN_SESSION_LIFETIME", "1s")]).await;

    let http = sign_in(&api, "carol", "a password", &[]).await;
    let http_cookie = set_cookie(&http);
    assert!(http_cookie.contains("HttpOnly"), "HttpOnly: {http_cookie}");
    assert!(
        http_cookie.contains("SameSite=Strict"),
        "SameSite=Strict: {http_cookie}"
    );
    assert!(
        !http_cookie.contains("Secure"),
        "no Secure over HTTP: {http_cookie}"
    );

    let https = sign_in(
        &api,
        "carol",
        "a password",
        &[("X-Forwarded-Proto", "https")],
    )
    .await;
    let https_cookie = set_cookie(&https);
    assert!(
        https_cookie.contains("Secure"),
        "Secure behind https: {https_cookie}"
    );

    let cookie = session_cookie(&https);
    let before = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET / with a fresh session");
    assert_eq!(before.status(), StatusCode::OK);

    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let after = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET / with an expired session");
    assert_eq!(
        after.status(),
        StatusCode::SEE_OTHER,
        "a session past its lifetime no longer works"
    );
}

#[tokio::test]
async fn signing_out_ends_the_session() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "dave", "a password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "dave", "a password").await;

    let home = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET /");
    assert_eq!(home.status(), StatusCode::OK);
    let csrf = csrf_token(&home.text().await.expect("the home page"));
    let form = serde_urlencoded::to_string([("csrf_token", csrf.as_str())])
        .expect("a URL-encoded sign-out form");
    let out = client()
        .post(api.admin_url("/sign-out"))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(form)
        .send()
        .await
        .expect("POST /sign-out");
    assert_eq!(out.status(), StatusCode::SEE_OTHER);

    let after = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET / after signing out");
    assert_eq!(
        after.status(),
        StatusCode::SEE_OTHER,
        "the cookie no longer opens a page"
    );
}

#[tokio::test]
async fn a_state_changing_request_without_the_csrf_token_is_refused() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "erin", "a password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;
    let cookie = sign_in_ok(&api, "erin", "a password").await;

    let refused = client()
        .post(api.admin_url("/sign-out"))
        .header(COOKIE, &cookie)
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body("")
        .send()
        .await
        .expect("POST /sign-out without a CSRF token");
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);

    let still_signed_in = client()
        .get(api.admin_url("/"))
        .header(COOKIE, &cookie)
        .send()
        .await
        .expect("GET / after the refused sign-out");
    assert_eq!(still_signed_in.status(), StatusCode::OK);

    let csrf = csrf_token(&still_signed_in.text().await.expect("the home page"));
    let allowed = client()
        .post(api.admin_url("/sign-out"))
        .header(COOKIE, &cookie)
        .header("X-CSRF-Token", &csrf)
        .send()
        .await
        .expect("POST /sign-out with the header token");
    assert_eq!(allowed.status(), StatusCode::SEE_OTHER);
}

#[tokio::test]
async fn the_json_api_opens_a_session_that_works_as_a_bearer() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "frank", "a password")
            .await
            .status
            .success()
    );
    let api = Api::start(&env, &[]).await;

    let response = client()
        .post(api.admin_url("/api/sessions"))
        .json(&serde_json::json!({"login": "frank", "password": "a password"}))
        .send()
        .await
        .expect("POST /api/sessions");
    assert_eq!(response.status(), StatusCode::OK);
    let body: Value = response.json().await.expect("a JSON session token");
    let token = body["token"].as_str().expect("a token").to_string();

    let session = client()
        .get(api.admin_url("/api/session"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/session as a bearer");
    assert_eq!(session.status(), StatusCode::OK);
    let session: Value = session.json().await.expect("a JSON session");
    assert_eq!(session["login"], "frank");

    let ended = client()
        .delete(api.admin_url("/api/sessions/current"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("DELETE /api/sessions/current as a bearer");
    assert_eq!(ended.status(), StatusCode::NO_CONTENT);

    let after = client()
        .get(api.admin_url("/api/session"))
        .bearer_auth(&token)
        .send()
        .await
        .expect("GET /api/session after signing out");
    assert_eq!(after.status(), StatusCode::UNAUTHORIZED);

    let wrong = client()
        .post(api.admin_url("/api/sessions"))
        .json(&serde_json::json!({"login": "frank", "password": "wrong"}))
        .send()
        .await
        .expect("POST /api/sessions with a wrong password");
    assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_admin_openapi_document_parses_as_3_1() {
    let env = fresh_env().await;
    let api = Api::start(&env, &[]).await;
    let response = client()
        .get(api.admin_url("/api/openapi.json"))
        .send()
        .await
        .expect("GET /api/openapi.json");
    assert_eq!(response.status(), StatusCode::OK);
    let text = response.text().await.expect("the document");
    let document: Value = serde_json::from_str(&text).expect("the document is JSON");
    oas3::from_json(&text).expect("the document parses as OpenAPI 3.1");
    assert!(
        document["openapi"]
            .as_str()
            .expect("an openapi version")
            .starts_with("3.1")
    );
    assert!(document["paths"]["/api/sessions"]["post"].is_object());
    assert!(document["paths"]["/api/session"]["get"].is_object());
    assert!(document["paths"]["/api/sessions/current"]["delete"].is_object());
    assert_eq!(
        document["paths"]["/api/session"]["get"]["responses"]["200"]["content"]["application/json"]
            ["schema"]["$ref"],
        "#/components/schemas/SignedInAdmin",
        "the signed-in Admin's schema is named for what it holds"
    );
}

#[tokio::test]
async fn a_disabled_admin_cannot_sign_in() {
    let env = fresh_env().await;
    assert!(
        create_admin(&env, "grace", "a password")
            .await
            .status
            .success()
    );
    disable(&env, "grace").await;
    let api = Api::start(&env, &[]).await;

    let response = sign_in(&api, "grace", "a password", &[]).await;
    assert_eq!(
        response.status(),
        StatusCode::UNAUTHORIZED,
        "a disabled Admin cannot sign in"
    );
}

async fn disable(env: &TestEnv, login: &str) {
    let id: i64 = sqlx::query_scalar("SELECT id FROM admin WHERE login = $1::text")
        .bind(login)
        .fetch_one(&env.pool)
        .await
        .expect("read the Admin's id");
    sqlx::query("INSERT INTO admin_disabled (admin_id) VALUES ($1)")
        .bind(id)
        .execute(&env.pool)
        .await
        .expect("disable the Admin");
}

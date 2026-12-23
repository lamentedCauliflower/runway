//! The `runway-api` end-to-end harness: the Postgres 18 and RustFS that devenv
//! runs, the real binary started with its settings in the environment, and
//! seeding through SQL. A test asserts only through HTTP.
//!
//! Every test file shares this module, so a later ticket adds a file instead of
//! editing another ticket's tests.

#![allow(dead_code)]

use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::StatusCode;
use runway_storage::{Settings, Storage};
use secrecy::ExposeSecret;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgPool, PgPoolOptions};
use tokio::io::AsyncBufReadExt as _;
use tokio::process::{Child, Command};

/// The role devenv's Postgres creates, which owns the database and may create
/// each test's own.
const DATABASE_USER: &str = "runway";

/// The migrations this test binary embeds, beside the API binary's own.
static MIGRATIONS: Migrator = sqlx::migrate!("../migrations");

/// A password hash the `argon2id_phc` domain accepts; tests never sign in.
const PASSWORD_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$c29tZWhhc2hzb21laGFzaA";

/// Postgres and RustFS as devenv runs them, from the environment it exports.
struct Services {
    pg_host: String,
    pg_port: u16,
    s3_endpoint: String,
    access_key: String,
    secret_key: String,
}

static SERVICES: OnceLock<Services> = OnceLock::new();

fn services() -> &'static Services {
    SERVICES.get_or_init(|| Services {
        pg_host: env("PGHOST"),
        pg_port: env("PGPORT").parse().expect("PGPORT is a port number"),
        s3_endpoint: format!("http://{}", env("RUSTFS_ADDRESS")),
        access_key: env("RUSTFS_ACCESS_KEY"),
        secret_key: env("RUSTFS_SECRET_KEY"),
    })
}

/// The variable the services need, or a failure that says to run under devenv.
fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!("{name} is not set: run the end-to-end tests under devenv (`devenv test`)")
    })
}

/// A URL for devenv's Postgres over the Unix socket it exports as `PGHOST`.
fn database_url(endpoints: &Services, database: &str) -> String {
    format!(
        "postgres:///{database}?host={}&port={}&user={DATABASE_USER}",
        endpoints.pg_host, endpoints.pg_port
    )
}

/// A fresh database and bucket, migrated, with a pool for seeding.
pub struct TestEnv {
    pub settings: Settings,
    pub pool: PgPool,
    pub storage: Storage,
}

pub async fn fresh_env() -> TestEnv {
    let services = services();
    // The run token keeps a later run from naming an earlier run's database,
    // and the process id the two test binaries apart.
    let process = std::process::id();
    let id = unique();
    let run = run_token();
    let database = format!("runway_api_test_{run}_{process}_{id}");

    let mut admin = admin_connection().await;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .execute(&mut admin)
        .await
        .expect("create a fresh database");

    let settings = Settings {
        database_url: database_url(services, &database),
        s3_endpoint: services.s3_endpoint.clone(),
        s3_region: "us-east-1".to_string(),
        s3_bucket: format!("runway-api-test-{run}-{process}-{id}"),
        s3_access_key_id: services.access_key.clone(),
        s3_secret_access_key: services.secret_key.clone().into(),
    };
    let storage = Storage::connect(&settings)
        .await
        .expect("connect to the test database");
    storage.migrate().await.expect("apply the migrations");
    storage.ensure_bucket().await.expect("ensure the bucket");
    let pool = PgPoolOptions::new()
        .max_connections(5)
        .connect(&settings.database_url)
        .await
        .expect("open the test database pool");
    TestEnv {
        settings,
        pool,
        storage,
    }
}

fn unique() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed) + 1
}

/// A token no other run picks: nanoseconds since the Unix epoch. devenv's
/// Postgres and RustFS keep every database and bucket a run gives them and
/// process ids restart, so the name needs this to stay new across runs.
fn run_token() -> u128 {
    static TOKEN: OnceLock<u128> = OnceLock::new();
    *TOKEN.get_or_init(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("the clock reads past the Unix epoch")
            .as_nanos()
    })
}

async fn admin_connection() -> sqlx::PgConnection {
    <sqlx::PgConnection as sqlx::Connection>::connect(&database_url(services(), "runway"))
        .await
        .expect("connect to the Postgres devenv runs (run under devenv)")
}

/// The binary with the storage settings and JSON logs, and nothing else: a
/// test adds the API settings it cares about. It starts with a clean
/// environment, so a `RUNWAY_*` setting the runner exports (`devenv test`
/// exports three) cannot reach it.
pub fn command(test_env: &TestEnv) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_runway-api"));
    command
        .env_clear()
        .env("DATABASE_URL", &test_env.settings.database_url)
        .env("RUNWAY_S3_ENDPOINT", &test_env.settings.s3_endpoint)
        .env("RUNWAY_S3_REGION", &test_env.settings.s3_region)
        .env("RUNWAY_S3_BUCKET", &test_env.settings.s3_bucket)
        .env(
            "RUNWAY_S3_ACCESS_KEY_ID",
            &test_env.settings.s3_access_key_id,
        )
        .env(
            "RUNWAY_S3_SECRET_ACCESS_KEY",
            test_env.settings.s3_secret_access_key.expose_secret(),
        )
        .env("RUST_LOG", "info");
    command
}

/// What `runway-api create-admin` printed and exited with.
pub struct AdminCli {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Run `runway-api create-admin <login>` with the password on stdin.
pub async fn create_admin(env: &TestEnv, login: &str, password: &str) -> AdminCli {
    let mut child = command(env)
        .arg("create-admin")
        .arg(login)
        .env("RUST_LOG", "warn")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the runway-api binary starts");
    let mut stdin = child.stdin.take().expect("the create-admin stdin");
    tokio::io::AsyncWriteExt::write_all(&mut stdin, password.as_bytes())
        .await
        .expect("write the password");
    drop(stdin);
    let output = child.wait_with_output().await.expect("create-admin exits");
    AdminCli {
        status: output.status,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

/// A free loopback port for one API.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a loopback port");
    listener.local_addr().expect("the port").port()
}

pub struct Api {
    child: Child,
    pub base_url: String,
    pub admin_base_url: String,
    logs: Arc<Mutex<Vec<String>>>,
}

impl Api {
    /// Start the real binary and wait until both ports answer their OpenAPI
    /// document.
    pub async fn start(env: &TestEnv, envs: &[(&str, &str)]) -> Self {
        Self::start_with_public_url(env, envs, |url| url.to_string()).await
    }

    /// Start the real binary with its public URL derived from the base URL.
    pub async fn start_with_public_url(
        env: &TestEnv,
        envs: &[(&str, &str)],
        public_url: impl FnOnce(&str) -> String,
    ) -> Self {
        let port = free_port();
        let admin_port = free_port();
        let base_url = format!("http://127.0.0.1:{port}");
        let admin_base_url = format!("http://127.0.0.1:{admin_port}");
        let public_url = public_url(&base_url);
        let mut command = command(env);
        command
            .env("RUNWAY_API_LISTEN", format!("127.0.0.1:{port}"))
            .env("RUNWAY_ADMIN_LISTEN", format!("127.0.0.1:{admin_port}"))
            .env("RUNWAY_API_PUBLIC_URL", &public_url)
            .env("RUNWAY_API_CORS_ORIGINS", "")
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit());
        for (name, value) in envs {
            command.env(name, value);
        }
        let mut child = command.spawn().expect("the runway-api binary starts");
        let stdout = child.stdout.take().expect("the runway-api stdout");
        let logs = Arc::new(Mutex::new(Vec::new()));
        let reader_logs = Arc::clone(&logs);
        // Detached: it drains stdout until the child closes it, which ends the task.
        tokio::spawn(async move {
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                reader_logs.lock().expect("the log buffer").push(line);
            }
        });

        let client = reqwest::Client::new();
        let deadline = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(status) = child.try_wait().expect("the runway-api status") {
                panic!("runway-api exited before it answered: {status}");
            }
            let api_ready = client
                .get(format!("{base_url}/v1/openapi.json"))
                .send()
                .await
                .is_ok_and(|response| response.status() == StatusCode::OK);
            let admin_ready = client
                .get(format!("{admin_base_url}/api/openapi.json"))
                .send()
                .await
                .is_ok_and(|response| response.status() == StatusCode::OK);
            if api_ready && admin_ready {
                return Self {
                    child,
                    base_url,
                    admin_base_url,
                    logs,
                };
            }
            assert!(
                Instant::now() < deadline,
                "runway-api never answered on {base_url} and {admin_base_url}"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url)
    }

    pub fn admin_url(&self, path: &str) -> String {
        format!("{}{path}", self.admin_base_url)
    }

    /// The JSON log lines `runway-api` has written to stdout so far.
    pub fn log_lines(&self) -> Vec<String> {
        self.logs.lock().expect("the log buffer").clone()
    }

    /// Stop with SIGTERM, which must exit 0.
    pub async fn sigterm(mut self) -> ExitStatus {
        let pid = self.child.id().expect("the runway-api has a pid");
        Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .status()
            .await
            .expect("send SIGTERM to runway-api");
        self.child.wait().await.expect("runway-api exits")
    }
}

impl Drop for Api {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}

/// Run the binary once with its own ports and return what it wrote, for a
/// start that is expected to fail before it serves.
pub async fn start_output(env: &TestEnv, envs: &[(&str, &str)]) -> std::process::Output {
    let port = free_port();
    let admin_port = free_port();
    let base_url = format!("http://127.0.0.1:{port}");
    let mut command = command(env);
    command
        .env("RUNWAY_API_LISTEN", format!("127.0.0.1:{port}"))
        .env("RUNWAY_ADMIN_LISTEN", format!("127.0.0.1:{admin_port}"))
        .env("RUNWAY_API_PUBLIC_URL", &base_url)
        .env("RUNWAY_API_CORS_ORIGINS", "")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (name, value) in envs {
        command.env(name, value);
    }
    let child = command.spawn().expect("the runway-api binary starts");
    tokio::time::timeout(Duration::from_secs(120), child.wait_with_output())
        .await
        .expect("runway-api exits before it serves")
        .expect("runway-api's output")
}

// ---- Seeding, through SQL, so the tests assert only through HTTP. ----

/// Register a Client and issue it one key, returning the key's id.
pub async fn seed_client(env: &TestEnv, name: &str, key: &str) -> i64 {
    let client_id: i64 =
        sqlx::query_scalar("INSERT INTO client (name) VALUES ($1::text) RETURNING id")
            .bind(name)
            .fetch_one(&env.pool)
            .await
            .expect("register a Client");
    let hash = Sha256::digest(key.as_bytes());
    let prefix = &key[..4.min(key.len())];
    sqlx::query_scalar(
        "INSERT INTO api_key (client_id, key_hash, prefix)
         VALUES ($1, $2::sha256_digest, $3::text) RETURNING id",
    )
    .bind(client_id)
    .bind(hash.to_vec())
    .bind(prefix)
    .fetch_one(&env.pool)
    .await
    .expect("issue an API key")
}

/// Revoke a key returned by [`seed_client`].
pub async fn revoke_key(env: &TestEnv, key_id: i64) {
    sqlx::query("INSERT INTO api_key_revoked (api_key_id) VALUES ($1)")
        .bind(key_id)
        .execute(&env.pool)
        .await
        .expect("revoke the API key");
}

pub async fn seed_designer(env: &TestEnv, name: &str) -> i64 {
    // A Designer needs at least one Source Link, which the deferred constraint
    // trigger checks at commit, so seed the Source and the link with it.
    let mut tx = env.pool.begin().await.expect("start a seeding transaction");
    let source: i16 = sqlx::query_scalar(
        "INSERT INTO source (name) VALUES ('firstview')
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .fetch_one(&mut *tx)
    .await
    .expect("seed a Source");
    let id: i64 = sqlx::query_scalar("INSERT INTO designer (name) VALUES ($1::text) RETURNING id")
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .expect("seed a Designer");
    sqlx::query(
        "INSERT INTO designer_source_link (designer_id, source_id, name)
         VALUES ($1, $2, $3::text)",
    )
    .bind(id)
    .bind(source)
    .bind(name)
    .execute(&mut *tx)
    .await
    .expect("link the Designer to its Source");
    tx.commit().await.expect("commit the seeded Designer");
    id
}

/// Seed a Designer merged into `survivor`, which must be a surviving Designer.
pub async fn seed_merged_designer(env: &TestEnv, name: &str, survivor: i64) -> i64 {
    let id = seed_designer(env, name).await;
    sqlx::query("UPDATE designer SET merged_into_id = $1 WHERE id = $2")
        .bind(survivor)
        .bind(id)
        .execute(&env.pool)
        .await
        .expect("merge the Designer");
    id
}

/// The ids of one Image and the records above it, seeded for a Rendition.
pub struct SeededImage {
    pub designer_id: i64,
    pub collection_id: i64,
    pub image_collection_id: i64,
    pub image_id: i64,
}

/// Seed a Designer, Collection, Image Collection and Image, so a Rendition can
/// be stored for it.
pub async fn seed_image(
    env: &TestEnv,
    designer_name: &str,
    image_collection_ref: &str,
    image_ref: &str,
) -> SeededImage {
    let designer_id = seed_designer(env, designer_name).await;
    let source: i16 = sqlx::query_scalar("SELECT id FROM source WHERE name = 'firstview'")
        .fetch_one(&env.pool)
        .await
        .expect("read the seeded Source");
    let collection_id = seed_collection(
        env,
        designer_id,
        2026,
        "spring_summer",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    let mut tx = env.pool.begin().await.expect("start a seeding transaction");
    let image_collection_id: i64 = sqlx::query_scalar(
        "INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
         VALUES ($1, $2::text::source_ref, $3::text::http_url, $4,
                 'runway'::image_collection_kind)
         RETURNING id",
    )
    .bind(source)
    .bind(image_collection_ref)
    .bind(format!("https://firstview.example/{image_collection_ref}"))
    .bind(collection_id)
    .fetch_one(&mut *tx)
    .await
    .expect("seed an Image Collection");
    let image_id: i64 = sqlx::query_scalar(
        "INSERT INTO image
             (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
         VALUES ($1, $2::text::source_ref, $3::text::http_url,
                 $4::text::source_ref, 0, true, now())
         RETURNING id",
    )
    .bind(source)
    .bind(image_ref)
    .bind(format!("https://firstview.example/{image_ref}"))
    .bind(image_collection_ref)
    .fetch_one(&mut *tx)
    .await
    .expect("seed an Image");
    tx.commit().await.expect("commit the seeded Image");
    SeededImage {
        designer_id,
        collection_id,
        image_collection_id,
        image_id,
    }
}

/// An Image of `image_collection` at `position`, listed or not, named by
/// `reference`.
pub async fn seed_image_at(
    env: &TestEnv,
    image_collection: i64,
    reference: &str,
    position: i32,
    listed: bool,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO image
             (source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
         SELECT ic.source_id, $2::text, $3::text, ic.ref,
                $4::int::image_position, $5, now()
           FROM image_collection ic
          WHERE ic.id = $1
         RETURNING id",
    )
    .bind(image_collection)
    .bind(reference)
    .bind(format!("https://firstview.example/{reference}"))
    .bind(position)
    .bind(listed)
    .fetch_one(&env.pool)
    .await
    .expect("seed an Image at a position")
}

/// Hide a Designer behind a seeded Admin.
pub async fn seed_hidden_designer(env: &TestEnv, name: &str) -> i64 {
    let id = seed_designer(env, name).await;
    hide_designer(env, id).await;
    id
}

/// Hide an existing Designer behind a seeded Admin.
pub async fn hide_designer(env: &TestEnv, designer_id: i64) {
    let admin = seed_admin(env).await;
    sqlx::query("INSERT INTO designer_hidden (designer_id, hidden_by) VALUES ($1, $2)")
        .bind(designer_id)
        .bind(admin)
        .execute(&env.pool)
        .await
        .expect("hide the Designer");
}

/// Hide an existing Collection behind a seeded Admin.
pub async fn hide_collection(env: &TestEnv, collection_id: i64) {
    let admin = seed_admin(env).await;
    sqlx::query("INSERT INTO collection_hidden (collection_id, hidden_by) VALUES ($1, $2)")
        .bind(collection_id)
        .bind(admin)
        .execute(&env.pool)
        .await
        .expect("hide the Collection");
}

/// A City, by its country and name.
pub async fn seed_city(env: &TestEnv, country: &str, name: &str) -> i32 {
    sqlx::query_scalar(
        "INSERT INTO city (country, name) VALUES ($1::text, $2::text)
         ON CONFLICT (country, name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .bind(country)
    .bind(name)
    .fetch_one(&env.pool)
    .await
    .expect("seed a City")
}

/// Hide an existing Image Collection behind a seeded Admin.
pub async fn hide_image_collection(env: &TestEnv, image_collection_id: i64) {
    let admin = seed_admin(env).await;
    sqlx::query(
        "INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
         VALUES ($1, $2)",
    )
    .bind(image_collection_id)
    .bind(admin)
    .execute(&env.pool)
    .await
    .expect("hide the Image Collection");
}

/// Hide an existing Image behind a seeded Admin.
pub async fn hide_image(env: &TestEnv, image_id: i64) {
    let admin = seed_admin(env).await;
    sqlx::query("INSERT INTO image_hidden (image_id, hidden_by) VALUES ($1, $2)")
        .bind(image_id)
        .bind(admin)
        .execute(&env.pool)
        .await
        .expect("hide the Image");
}

pub async fn seed_admin(env: &TestEnv) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO admin (login, password_hash) VALUES ('tester', $1::text)
         ON CONFLICT (login) DO UPDATE SET login = EXCLUDED.login RETURNING id",
    )
    .bind(PASSWORD_HASH)
    .fetch_one(&env.pool)
    .await
    .expect("seed an Admin")
}

/// A Collection of `designer`, with the Source Link the deferred constraint
/// requires, and optionally shown in `city`.
pub async fn seed_collection(
    env: &TestEnv,
    designer: i64,
    season_year: i16,
    season_term: &str,
    category: &str,
    gender: &str,
    city: Option<i32>,
) -> i64 {
    let mut tx = env.pool.begin().await.expect("start a seeding transaction");
    let source = source_in(&mut tx).await;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO collection (designer_id, season_year, season_term, category, gender)
         VALUES ($1, $2::smallint, $3::season_term, $4::category, $5::gender) RETURNING id",
    )
    .bind(designer)
    .bind(season_year)
    .bind(season_term)
    .bind(category)
    .bind(gender)
    .fetch_one(&mut *tx)
    .await
    .expect("seed a Collection");
    sqlx::query("INSERT INTO collection_source_link (collection_id, source_id) VALUES ($1, $2)")
        .bind(id)
        .bind(source)
        .execute(&mut *tx)
        .await
        .expect("link the Collection to its Source");
    if let Some(city) = city {
        sqlx::query("INSERT INTO collection_city (collection_id, city_id) VALUES ($1, $2)")
            .bind(id)
            .bind(city)
            .execute(&mut *tx)
            .await
            .expect("place the Collection in a City");
    }
    tx.commit().await.expect("commit the seeded Collection");
    id
}

async fn source_in(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> i16 {
    sqlx::query_scalar(
        "INSERT INTO source (name) VALUES ('firstview')
         ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .fetch_one(&mut **tx)
    .await
    .expect("seed a Source")
}

/// Merge a Collection into `survivor`, which must be a surviving one. The
/// Collection's identity differs from the survivor's, because the identity key
/// holds among the unmerged Collections.
pub async fn seed_merged_collection(env: &TestEnv, designer: i64, survivor: i64) -> i64 {
    let id = seed_collection(
        env,
        designer,
        1999,
        "year_only",
        "ready_to_wear",
        "women",
        None,
    )
    .await;
    sqlx::query("UPDATE collection SET merged_into_id = $1 WHERE id = $2")
        .bind(survivor)
        .bind(id)
        .execute(&env.pool)
        .await
        .expect("merge the Collection");
    id
}

/// Hide a Collection behind a seeded Admin.
pub async fn seed_hidden_collection(env: &TestEnv, collection: i64) {
    hide_collection(env, collection).await;
}

/// An Image Collection of `collection`, of `kind`, named by `reference`.
pub async fn seed_image_collection(
    env: &TestEnv,
    collection: i64,
    kind: &str,
    reference: &str,
) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
         SELECT l.source_id, $2::text, $3::text, $1, $4::image_collection_kind
           FROM collection_source_link l
          WHERE l.collection_id = $1
         RETURNING id",
    )
    .bind(collection)
    .bind(reference)
    .bind(format!("https://firstview.example/{reference}"))
    .bind(kind)
    .fetch_one(&env.pool)
    .await
    .expect("seed an Image Collection")
}

/// Hide an Image Collection behind a seeded Admin.
pub async fn seed_hidden_image_collection(env: &TestEnv, image_collection: i64) {
    let admin = seed_admin(env).await;
    sqlx::query(
        "INSERT INTO image_collection_hidden (image_collection_id, hidden_by) VALUES ($1, $2)",
    )
    .bind(image_collection)
    .bind(admin)
    .execute(&env.pool)
    .await
    .expect("hide the Image Collection");
}

/// The versions applied to the test database, as sqlx recorded them.
pub async fn migrated_versions(env: &TestEnv) -> Vec<i64> {
    sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
        .fetch_all(&env.pool)
        .await
        .expect("read _sqlx_migrations")
}

/// The version a newer release's migration would have: one above every
/// migration this binary embeds.
pub fn newer_migration_version() -> i64 {
    MIGRATIONS
        .iter()
        .map(|migration| migration.version)
        .max()
        .expect("the binary embeds at least one migration")
        + 1
}

/// Record a migration newer than any the binary embeds, as a newer release
/// would leave it.
pub async fn record_newer_migration(env: &TestEnv, version: i64) {
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES ($1, 'a migration newer than any this binary embeds', true, ''::bytea, 0)",
    )
    .bind(version)
    .execute(&env.pool)
    .await
    .expect("record a newer migration");
}

/// Read one page of Designers through HTTP.
pub async fn designers_page(
    client: &reqwest::Client,
    api: &Api,
    key: &str,
    page_size: i64,
    cursor: Option<&str>,
) -> Value {
    let url = match cursor {
        Some(cursor) => format!(
            "{}?page_size={page_size}&cursor={cursor}",
            api.url("/v1/designers")
        ),
        None => format!("{}?page_size={page_size}", api.url("/v1/designers")),
    };
    let response = client
        .get(url)
        .bearer_auth(key)
        .send()
        .await
        .expect("GET /v1/designers");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "GET /v1/designers answers 200"
    );
    response.json().await.expect("a JSON page of Designers")
}

/// Read one page of a Designer search through HTTP.
pub async fn designer_search_page(
    client: &reqwest::Client,
    api: &Api,
    key: &str,
    q: &str,
    page_size: i64,
    cursor: Option<&str>,
) -> Value {
    let mut url = format!("{}?q={q}&page_size={page_size}", api.url("/v1/designers"));
    if let Some(cursor) = cursor {
        url.push_str("&cursor=");
        url.push_str(cursor);
    }
    let response = client
        .get(url)
        .bearer_auth(key)
        .send()
        .await
        .expect("GET /v1/designers?q=");
    assert_eq!(
        response.status(),
        StatusCode::OK,
        "GET /v1/designers?q= answers 200"
    );
    response.json().await.expect("a JSON page of Designers")
}

/// Assert a response is the JSON error shape, and return its code.
pub async fn error_code(response: reqwest::Response) -> String {
    let status = response.status();
    let text = response.text().await.expect("an error body");
    let value: Value = serde_json::from_str(&text)
        .unwrap_or_else(|err| panic!("the error body is not JSON ({err}): {text}"));
    assert!(
        value["error"]["message"].is_string(),
        "the error has a message: {text}"
    );
    assert!(
        value["error"]["code"].is_string(),
        "the error has a code: {text}"
    );
    assert_ne!(status, StatusCode::OK, "a failed request: {text}");
    value["error"]["code"]
        .as_str()
        .expect("the error code is a string")
        .to_string()
}

//! The Worker's seam: the real binary against the Postgres 18 and RustFS that
//! devenv runs, driven by its environment, asserted through the storage crate
//! and S3.

use std::collections::HashMap;
use std::io::Cursor;
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use aws_sdk_s3::Client as S3;
use aws_sdk_s3::config::{Credentials, Region};
use runway_storage::{
    Category, City, CollectionId, DesignerId, Gender, Image, ImageCollectionKind, Rendition,
    RenditionKind, Season, SeasonTerm, Settings, Storage,
};
use secrecy::ExposeSecret;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::migrate::Migrator;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};

/// The role devenv's Postgres creates, which owns the database and may create
/// each test's own.
const DATABASE_USER: &str = "runway";

/// The embedded migrations, so a test can apply them up to a version.
static MIGRATIONS: Migrator = sqlx::migrate!("../migrations");

/// The three listing pages the fake knows; Fetch waits for all of them.
const LISTING_PAGES: usize = 3;

/// How long any test waits for the Worker to reach a state. A correct run
/// pays only for the work it does; this generous limit is hit only by a bug.
const WAIT_LIMIT: Duration = Duration::from_secs(120);

/// A tiny HTTP server on loopback serving trimmed, saved firstVIEW pages.
/// Tests never contact the real firstVIEW. It runs on its own thread and
/// runtime, because a `#[tokio::test]` runtime dies with its test and other
/// tests' workers still need pages.
struct FakeFirstView {
    base_url: String,
    state: Arc<FakeState>,
}

#[derive(Default)]
struct FakeState {
    listing_pages_answered: AtomicUsize,
    image_collections_before_listings: AtomicUsize,
    /// How long a `/files/` response waits, so a test can catch the Worker
    /// in the middle of an Image download.
    image_delay_ms: AtomicU64,
    /// How long every response waits, so concurrent requests overlap.
    delay_ms: AtomicU64,
    /// How many more requests answer 429, and the `Retry-After` that says so.
    pushback: AtomicUsize,
    retry_after_seconds: AtomicU64,
    /// Requests the fake is handling right now.
    in_flight: AtomicUsize,
    /// Every request in the order the fake answered it.
    served: Mutex<Vec<Served>>,
    user_agents: Mutex<Vec<String>>,
    /// How many more requests for a Source ref answer 500; `usize::MAX` is
    /// forever.
    collection_failures: Mutex<HashMap<String, usize>>,
    image_failures: Mutex<HashMap<String, usize>>,
    /// How many of the Women listing's first requests answer with no count.
    listing_no_count: AtomicUsize,
    requests: Mutex<Vec<String>>,
    images: Mutex<HashMap<String, Vec<u8>>>,
    /// Image Collection pages a test changed since the first crawl.
    pages: Mutex<HashMap<String, String>>,
    /// A listing page to serve as raw bytes, when a test gives one.
    listing: Mutex<Option<Vec<u8>>>,
    /// Rows a listing page serves only after some more requests, keyed "Women:1".
    delayed_listing_rows: Mutex<HashMap<String, (usize, String)>>,
}

/// One request as the fake saw it: when it arrived, when the response was
/// written, how many requests were in flight, and what the fake answered.
#[derive(Clone, Copy, Debug)]
struct Served {
    started: Instant,
    sent: Instant,
    in_flight: usize,
    status: u16,
}

impl FakeFirstView {
    fn start() -> Self {
        let state = Arc::new(FakeState::default());
        let (addresses, address) = std::sync::mpsc::channel();
        let server_state = Arc::clone(&state);
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("the fake firstVIEW's runtime builds");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
                    .await
                    .expect("the fake firstVIEW binds a loopback port");
                addresses
                    .send(listener.local_addr().expect("the fake firstVIEW's address"))
                    .expect("the test reads the fake firstVIEW's address");
                while let Ok((mut socket, _)) = listener.accept().await {
                    let state = Arc::clone(&server_state);
                    tokio::spawn(async move {
                        let mut request = Vec::new();
                        let mut chunk = [0u8; 1024];
                        loop {
                            match socket.read(&mut chunk).await {
                                Ok(0) | Err(_) => break,
                                Ok(read) => {
                                    request.extend_from_slice(&chunk[..read]);
                                    if request.windows(4).any(|window| window == b"\r\n\r\n") {
                                        break;
                                    }
                                }
                            }
                        }
                        let request = String::from_utf8_lossy(&request);
                        let target = request.split_whitespace().nth(1).unwrap_or("/");
                        state
                            .requests
                            .lock()
                            .expect("the fake firstVIEW's request log")
                            .push(target.to_string());
                        state
                            .user_agents
                            .lock()
                            .expect("the fake firstVIEW's User-Agents")
                            .push(header(&request, "user-agent"));
                        let in_flight = state.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                        let started = Instant::now();
                        let retry_after = take_one(&state.pushback).then(|| {
                            state.retry_after_seconds.load(Ordering::SeqCst)
                        });
                        let (status, reason, content_type, body) = match retry_after {
                            Some(_) => (429, "Too Many Requests", "text/plain", Vec::new()),
                            None => route_firstview(&state, target),
                        };
                        let delay = state.delay_ms.load(Ordering::SeqCst);
                        if delay > 0 {
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                        }
                        // The delay waits after the request is logged, so a
                        // test sees the download in flight and interrupts it.
                        let delay = state.image_delay_ms.load(Ordering::SeqCst);
                        if delay > 0 && target.starts_with("/files/") {
                            tokio::time::sleep(Duration::from_millis(delay)).await;
                        }
                        let retry_after = retry_after
                            .map(|seconds| format!("Retry-After: {seconds}\r\n"))
                            .unwrap_or_default();
                        let mut response = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\n{retry_after}Content-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        )
                        .into_bytes();
                        response.extend_from_slice(&body);
                        let _ = socket.write_all(&response).await;
                        state.in_flight.fetch_sub(1, Ordering::SeqCst);
                        state.served.lock().expect("the fake firstVIEW's log").push(Served {
                            started,
                            sent: Instant::now(),
                            in_flight,
                            status,
                        });
                        if status == 200 && target.starts_with("/collection_results.php") {
                            state.listing_pages_answered.fetch_add(1, Ordering::SeqCst);
                        }
                    });
                }
            });
        });
        let address = address.recv().expect("the fake firstVIEW starts");
        FakeFirstView {
            base_url: format!("http://{address}"),
            state,
        }
    }

    fn base_url(&self) -> &str {
        &self.base_url
    }

    fn image_collections_before_listings(&self) -> usize {
        self.state
            .image_collections_before_listings
            .load(Ordering::SeqCst)
    }

    fn image_collection_requests(&self) -> Vec<String> {
        self.state
            .requests
            .lock()
            .expect("the fake firstVIEW's request log")
            .iter()
            .filter(|request| request.starts_with("/collection_images.php"))
            .cloned()
            .collect()
    }

    fn set_image_delay(&self, delay: Duration) {
        self.state
            .image_delay_ms
            .store(delay.as_millis() as u64, Ordering::SeqCst);
    }

    /// Make every response wait, so concurrent requests overlap at the fake.
    fn set_delay(&self, delay: Duration) {
        self.state
            .delay_ms
            .store(delay.as_millis() as u64, Ordering::SeqCst);
    }

    /// Answer the next request with a 429 naming this `Retry-After` in seconds.
    fn push_back_once(&self, retry_after_seconds: u64) {
        self.state
            .retry_after_seconds
            .store(retry_after_seconds, Ordering::SeqCst);
        self.state.pushback.store(1, Ordering::SeqCst);
    }

    fn served(&self) -> Vec<Served> {
        self.state
            .served
            .lock()
            .expect("the fake firstVIEW's log")
            .clone()
    }

    fn user_agents(&self) -> Vec<String> {
        self.state
            .user_agents
            .lock()
            .expect("the fake firstVIEW's User-Agents")
            .clone()
    }

    /// Make the next `times` requests for a collection page answer 500.
    fn fail_collection(&self, reference: &str, times: usize) {
        self.state
            .collection_failures
            .lock()
            .expect("the fake firstVIEW's failures")
            .insert(reference.to_string(), times);
    }

    /// Make the next `times` requests for an Image answer 500.
    fn fail_image(&self, source_ref: &str, times: usize) {
        self.state
            .image_failures
            .lock()
            .expect("the fake firstVIEW's failures")
            .insert(source_ref.to_string(), times);
    }

    /// Make the Women listing's next `times` first pages answer with no count.
    fn no_count_listing(&self, times: usize) {
        self.state.listing_no_count.store(times, Ordering::SeqCst);
    }

    fn listing_requests(&self) -> Vec<String> {
        self.state
            .requests
            .lock()
            .expect("the fake firstVIEW's request log")
            .iter()
            .filter(|request| request.starts_with("/collection_results.php"))
            .cloned()
            .collect()
    }

    fn set_image_collection_page(&self, reference: &str, body: &str) {
        self.state
            .pages
            .lock()
            .expect("the fake firstVIEW's page overrides")
            .insert(reference.to_string(), body.to_string());
    }

    fn image_requests(&self) -> Vec<String> {
        self.state
            .requests
            .lock()
            .expect("the fake firstVIEW's request log")
            .iter()
            .filter(|request| request.starts_with("/files/"))
            .cloned()
            .collect()
    }

    /// Every request the fake saw, in the order it saw them.
    fn requests(&self) -> Vec<String> {
        self.state
            .requests
            .lock()
            .expect("the fake firstVIEW's request log")
            .clone()
    }

    /// Serve a row only after `skip` more requests for the page, so the first
    /// walk cannot see it however long the test takes to set up.
    fn add_listing_row_after(&self, listing: &str, page: &str, skip: usize, row: &str) {
        self.state
            .delayed_listing_rows
            .lock()
            .expect("the fake firstVIEW's delayed rows")
            .insert(format!("{listing}:{page}"), (skip, row.to_string()));
    }

    /// Serve every listing page as these raw bytes, as firstVIEW really sends
    /// them: not always valid UTF-8.
    fn serve_listing(&self, body: Vec<u8>) {
        *self
            .state
            .listing
            .lock()
            .expect("the fake firstVIEW's listing page") = Some(body);
    }
}

fn fake_firstview() -> &'static FakeFirstView {
    static FAKE_FIRSTVIEW: std::sync::OnceLock<FakeFirstView> = std::sync::OnceLock::new();
    FAKE_FIRSTVIEW.get_or_init(FakeFirstView::start)
}

fn route_firstview(state: &FakeState, target: &str) -> (u16, &'static str, &'static str, Vec<u8>) {
    if target.starts_with("/collection_images.php")
        && state.listing_pages_answered.load(Ordering::SeqCst) < LISTING_PAGES
    {
        state
            .image_collections_before_listings
            .fetch_add(1, Ordering::SeqCst);
    }

    if target.starts_with("/files/") {
        let reference = target
            .rsplit('/')
            .next()
            .and_then(|name| name.split('-').next())
            .unwrap_or("");
        if take_failure(&state.image_failures, reference) {
            return (500, "Internal Server Error", "text/plain", Vec::new());
        }
        return match fake_image(state, target) {
            Some(body) => (200, "OK", "image/jpeg", body),
            None => (404, "Not Found", "text/plain", Vec::new()),
        };
    }

    let query = target.split_once('?').map(|(_, query)| query).unwrap_or("");
    let parameter = |name: &str| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };
    let html = |body: &str| {
        (
            200,
            "OK",
            "text/html; charset=UTF-8",
            body.as_bytes().to_vec(),
        )
    };
    if target.starts_with("/collection_images.php") {
        if parameter("list") != Some("all") {
            return (404, "Not Found", "text/plain", Vec::new());
        }
        let id = parameter("id").unwrap_or("");
        if take_failure(&state.collection_failures, id) {
            return (500, "Internal Server Error", "text/plain", Vec::new());
        }
        if let Some(body) = state
            .pages
            .lock()
            .expect("the fake firstVIEW's page overrides")
            .get(id)
        {
            let body = body.clone();
            return html(&body);
        }
        let body = match id {
            "58096" => include_str!("fixtures/firstview/collection-58096.html"),
            "58097" => include_str!("fixtures/firstview/collection-58097.html"),
            "1001" => include_str!("fixtures/firstview/collection-1001.html"),
            _ => include_str!("fixtures/firstview/collection-empty.html"),
        };
        return html(body);
    }

    if let Some(body) = state
        .listing
        .lock()
        .expect("the fake firstVIEW's listing page")
        .clone()
    {
        return (200, "OK", "text/html; charset=UTF-8", body);
    }

    match (parameter("s_g"), parameter("page").unwrap_or("0")) {
        (Some("Women"), "0") => {
            if take_one(&state.listing_no_count) {
                html(include_str!("fixtures/firstview/no_count.html"))
            } else {
                html(include_str!("fixtures/firstview/women-0.html"))
            }
        }
        (Some("Women"), "1") => html(&listing_page(
            state,
            "Women:1",
            include_str!("fixtures/firstview/women-1.html"),
        )),
        (Some("Men"), "0") => html(&listing_page(
            state,
            "Men:0",
            include_str!("fixtures/firstview/men-0.html"),
        )),
        _ => (404, "Not Found", "text/plain", Vec::new()),
    }
}

/// A saved listing page with the rows a test added after the first walk.
fn listing_page(state: &FakeState, key: &str, fixture: &'static str) -> String {
    let mut body = fixture.to_string();
    let mut delayed = state
        .delayed_listing_rows
        .lock()
        .expect("the fake firstVIEW's delayed rows");
    if let Some((skip, row)) = delayed.get_mut(key) {
        if *skip == 0 {
            body.push_str(row);
        } else {
            *skip -= 1;
        }
    }
    body
}

/// Take one injected failure for `key`, if any is left.
fn take_failure(failures: &Mutex<HashMap<String, usize>>, key: &str) -> bool {
    let mut failures = failures.lock().expect("the fake firstVIEW's failures");
    let Some(remaining) = failures.get_mut(key) else {
        return false;
    };
    if *remaining == 0 {
        return false;
    }
    if *remaining != usize::MAX {
        *remaining -= 1;
    }
    true
}

/// Take one from a countdown; false once it reaches zero.
fn take_one(counter: &AtomicUsize) -> bool {
    counter
        .try_update(Ordering::SeqCst, Ordering::SeqCst, |left| {
            left.checked_sub(1)
        })
        .is_ok()
}

/// One request header's value, matched without regard to case.
fn header(request: &str, name: &str) -> String {
    request
        .lines()
        .find_map(|line| {
            let (header, value) = line.split_once(':')?;
            header
                .trim()
                .eq_ignore_ascii_case(name)
                .then(|| value.trim().to_string())
        })
        .unwrap_or_default()
}

/// A full image generated at test time. The two Image Collections' first
/// Images share bytes, so the crawl can prove the object is stored once.
fn fake_image(state: &FakeState, target: &str) -> Option<Vec<u8>> {
    let filename = target.rsplit('/').next()?;
    if filename.contains("thumb_") {
        return None;
    }
    let id = filename.split('-').next()?;

    let mut images = state
        .images
        .lock()
        .expect("the fake firstVIEW's image cache");
    if let Some(bytes) = images.get(id) {
        return Some(bytes.clone());
    }

    let seed = match id {
        "9234467" | "9234582" => 1,
        other => other.bytes().map(u32::from).sum::<u32>(),
    };
    let mut pixels = image::RgbImage::new(1200, 800);
    for (x, y, pixel) in pixels.enumerate_pixels_mut() {
        *pixel = image::Rgb([
            ((x / 8 + seed * 17) % 256) as u8,
            ((y / 8 + seed * 31) % 256) as u8,
            (((x + y) / 16 + seed * 47) % 256) as u8,
        ]);
    }
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(pixels)
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Jpeg)
        .expect("the fake JPEG encodes");
    images.insert(id.to_string(), bytes.clone());
    Some(bytes)
}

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

/// A fresh database and a fresh bucket for one test.
struct TestEnv {
    settings: Settings,
}

async fn fresh_env() -> TestEnv {
    let services = services();
    // The run token keeps a later run from naming an earlier run's database,
    // and the process id the two test binaries apart.
    let process = std::process::id();
    let id = unique();
    let run = run_token();
    let database = format!("runway_test_{run}_{process}_{id}");

    let mut admin = admin_connection().await;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .execute(&mut admin)
        .await
        .expect("create a fresh database");

    TestEnv {
        settings: Settings {
            database_url: database_url(services, &database),
            s3_endpoint: services.s3_endpoint.clone(),
            s3_region: "us-east-1".to_string(),
            s3_bucket: format!("runway-test-{run}-{process}-{id}"),
            s3_access_key_id: services.access_key.clone(),
            s3_secret_access_key: services.secret_key.clone().into(),
        },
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

fn worker_command(settings: &Settings) -> Command {
    worker_command_with(settings, fake_firstview(), &[])
}

fn worker_command_with(
    settings: &Settings,
    fake: &FakeFirstView,
    envs: &[(&str, &str)],
) -> Command {
    worker_command_with_options(settings, fake, envs, None, None)
}

fn worker_command_with_options(
    settings: &Settings,
    fake: &FakeFirstView,
    envs: &[(&str, &str)],
    recheck_age: Option<&str>,
    budget: Option<i64>,
) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_runway-worker"));
    // A clean environment, so a `RUNWAY_*` setting the runner exports
    // (`devenv test` exports three) cannot stand in for the Worker's defaults.
    command
        .env_clear()
        .env("DATABASE_URL", &settings.database_url)
        .env("RUNWAY_S3_ENDPOINT", &settings.s3_endpoint)
        .env("RUNWAY_S3_REGION", &settings.s3_region)
        .env("RUNWAY_S3_BUCKET", &settings.s3_bucket)
        .env("RUNWAY_S3_ACCESS_KEY_ID", &settings.s3_access_key_id)
        .env(
            "RUNWAY_S3_SECRET_ACCESS_KEY",
            settings.s3_secret_access_key.expose_secret(),
        )
        .env("RUNWAY_FIRSTVIEW_BASE_URL", fake.base_url())
        // The suite asserts request orders, so a crawl is sequential unless a
        // test says otherwise; the concurrency tests pass their own value.
        .env("RUNWAY_CONCURRENCY", "1");
    for (name, value) in envs {
        command.env(name, value);
    }
    if let Some(recheck_age) = recheck_age {
        command.env("RUNWAY_RECHECK_AGE", recheck_age);
    }
    if let Some(budget) = budget {
        command.env("RUNWAY_STORAGE_BUDGET", budget.to_string());
    }
    command.env("RUST_LOG", "info");
    command
}

/// The Worker's retry settings made short, so a test does not wait for the
/// production backoff.
const FAST_RETRIES: &[(&str, &str)] = &[
    ("RUNWAY_MAX_ATTEMPTS", "3"),
    ("RUNWAY_BACKOFF_BASE", "10ms"),
    ("RUNWAY_BACKOFF_CAP", "20ms"),
];

struct Worker {
    child: Child,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
    logs: Vec<String>,
    stderr: tokio::task::JoinHandle<String>,
}

impl Worker {
    async fn start(settings: &Settings) -> Self {
        Self::start_with(settings, fake_firstview()).await
    }

    async fn start_with(settings: &Settings, fake: &FakeFirstView) -> Self {
        Self::start_with_env(settings, fake, &[]).await
    }

    async fn start_with_lease(
        settings: &Settings,
        fake: &FakeFirstView,
        lease: Option<&str>,
    ) -> Self {
        let envs = lease.map(|lease| ("RUNWAY_LEASE_DURATION", lease));
        Self::start_with_env(settings, fake, &envs.into_iter().collect::<Vec<_>>()).await
    }

    async fn start_with_recheck(
        settings: &Settings,
        fake: &FakeFirstView,
        recheck_age: &str,
    ) -> Self {
        Self::start_with_options(settings, fake, &[], Some(recheck_age), None).await
    }

    /// A Worker capped by a Storage Budget, in bytes.
    async fn start_with_budget(settings: &Settings, fake: &FakeFirstView, budget: i64) -> Self {
        Self::start_with_options(settings, fake, &[], None, Some(budget)).await
    }

    async fn start_with_env(
        settings: &Settings,
        fake: &FakeFirstView,
        envs: &[(&str, &str)],
    ) -> Self {
        Self::start_with_options(settings, fake, envs, None, None).await
    }

    async fn start_with_options(
        settings: &Settings,
        fake: &FakeFirstView,
        envs: &[(&str, &str)],
        recheck_age: Option<&str>,
        budget: Option<i64>,
    ) -> Self {
        let mut child = worker_command_with_options(settings, fake, envs, recheck_age, budget)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the Worker binary starts");
        let stdout = BufReader::new(child.stdout.take().expect("the Worker has stdout")).lines();
        let mut stderr = child.stderr.take().expect("the Worker has stderr");
        let stderr = tokio::spawn(async move {
            let mut text = String::new();
            stderr.read_to_string(&mut text).await.expect("read stderr");
            text
        });
        Self {
            child,
            stdout,
            logs: Vec::new(),
            stderr,
        }
    }

    async fn next_line(&mut self) -> Option<String> {
        match tokio::time::timeout(WAIT_LIMIT, self.stdout.next_line()).await {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => panic!("reading the Worker's stdout: {err}"),
            Err(_) => panic!("the Worker wrote no log line within {WAIT_LIMIT:?}"),
        }
    }

    /// Wait for the `ready` log line, which comes after the signal handlers are
    /// installed, so a later SIGTERM is handled.
    async fn until_ready(&mut self) {
        self.until_step("ready").await;
    }

    async fn until_step(&mut self, wanted: &str) {
        loop {
            match self.next_line().await {
                Some(line) => {
                    let step = json_step(&line);
                    self.logs.push(line);
                    if step.as_deref() == Some(wanted) {
                        return;
                    }
                }
                None => panic!("the Worker exited before the {wanted} step"),
            }
        }
    }

    /// Wait for the discovery summary, which carries how many Image
    /// Collections the walk stored.
    async fn until_discovered(&mut self) -> i64 {
        loop {
            let line = self
                .next_line()
                .await
                .expect("the Worker exited before the discovery summary");
            let value: Value = serde_json::from_str(&line).expect("a log line is JSON");
            self.logs.push(line);
            if let Some(discovered) = value.pointer("/fields/discovered").and_then(Value::as_i64) {
                return discovered;
            }
        }
    }

    /// Whether the Worker is still running, after a moment to let it exit.
    async fn still_running(&mut self) -> bool {
        tokio::time::sleep(Duration::from_millis(200)).await;
        self.child
            .try_wait()
            .expect("the Worker's status")
            .is_none()
    }

    async fn sigterm_and_wait(self) -> (ExitStatus, Vec<String>, String) {
        let pid = self.child.id().expect("the Worker has a pid");
        Command::new("kill")
            .arg("-TERM")
            .arg(pid.to_string())
            .status()
            .await
            .expect("send SIGTERM to the Worker");
        self.drain_and_wait().await
    }

    async fn sigkill_and_wait(mut self) -> ExitStatus {
        let pid = self.child.id().expect("the Worker has a pid");
        Command::new("kill")
            .arg("-KILL")
            .arg(pid.to_string())
            .status()
            .await
            .expect("send SIGKILL to the Worker");
        let status = self.child.wait().await.expect("the Worker exits");
        let _ = self.stderr.await;
        status
    }

    async fn drain_and_wait(mut self) -> (ExitStatus, Vec<String>, String) {
        while let Some(line) = self.next_line().await {
            self.logs.push(line);
        }
        let status = self.child.wait().await.expect("the Worker exits");
        let stderr = self.stderr.await.expect("the stderr reader finishes");
        (status, self.logs, stderr)
    }
}

fn json_step(line: &str) -> Option<String> {
    let value: Value = serde_json::from_str(line).ok()?;
    value
        .pointer("/fields/step")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn assert_every_line_is_json(logs: &[String]) {
    assert!(!logs.is_empty(), "the Worker logged nothing");
    for line in logs {
        serde_json::from_str::<Value>(line)
            .unwrap_or_else(|err| panic!("log line is not JSON ({err}): {line}"));
    }
}

fn s3_client(settings: &Settings) -> S3 {
    let credentials = Credentials::new(
        &settings.s3_access_key_id,
        settings.s3_secret_access_key.expose_secret(),
        None,
        None,
        "runway-test",
    );
    let config = aws_sdk_s3::Config::builder()
        .behavior_version_latest()
        .region(Region::new(settings.s3_region.clone()))
        .endpoint_url(&settings.s3_endpoint)
        .force_path_style(true)
        .credentials_provider(credentials)
        .build();
    S3::from_conf(config)
}

async fn bucket_exists(settings: &Settings) -> bool {
    s3_client(settings)
        .head_bucket()
        .bucket(&settings.s3_bucket)
        .send()
        .await
        .is_ok()
}

async fn migrated_versions(settings: &Settings) -> Vec<i64> {
    let mut connection = <sqlx::PgConnection as sqlx::Connection>::connect(&settings.database_url)
        .await
        .expect("connect to the test database");
    sqlx::query_scalar("SELECT version FROM _sqlx_migrations WHERE success ORDER BY version")
        .fetch_all(&mut connection)
        .await
        .expect("read _sqlx_migrations")
}

fn embedded_versions() -> Vec<i64> {
    MIGRATIONS
        .iter()
        .map(|migration| migration.version)
        .collect()
}

/// Apply the embedded migrations the way sqlx does, up to a version when a
/// test interrupts them there.
async fn apply_migrations(settings: &Settings, target: Option<i64>) {
    let mut connection = connection(settings).await;
    match target {
        Some(target) => MIGRATIONS.run_to(target, &mut connection).await,
        None => MIGRATIONS.run(&mut connection).await,
    }
    .expect("apply the embedded migrations");
}

async fn invalid_indexes(settings: &Settings) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT c.relname::text
           FROM pg_index i
           JOIN pg_class c ON c.oid = i.indexrelid
           JOIN pg_namespace n ON n.oid = c.relnamespace
          WHERE NOT i.indisvalid AND n.nspname = current_schema()
          ORDER BY c.relname",
    )
    .fetch_all(&mut connection(settings).await)
    .await
    .expect("read the INVALID indexes")
}

async fn object_keys(settings: &Settings) -> Vec<String> {
    let response = s3_client(settings)
        .list_objects_v2()
        .bucket(&settings.s3_bucket)
        .send()
        .await
        .expect("list the stored objects");
    let mut keys = response
        .contents()
        .iter()
        .filter_map(|object| object.key())
        .map(str::to_string)
        .collect::<Vec<_>>();
    keys.sort();
    keys
}

async fn image_id(settings: &Settings, source_ref: &str) -> i64 {
    sqlx::query_scalar("SELECT id FROM image WHERE ref = $1::text::source_ref")
        .bind(source_ref)
        .fetch_one(&mut connection(settings).await)
        .await
        .unwrap_or_else(|err| panic!("read Image {source_ref}'s id: {err}"))
}

async fn image_renditions(
    storage: &Storage,
    settings: &Settings,
    source_ref: &str,
) -> Vec<Rendition> {
    storage
        .image_renditions(runway_storage::ImageId::new(
            image_id(settings, source_ref).await,
        ))
        .await
        .unwrap_or_else(|err| panic!("read Image {source_ref}'s Renditions: {err}"))
}

fn rendition(renditions: &[Rendition], kind: RenditionKind) -> &Rendition {
    renditions
        .iter()
        .find(|rendition| rendition.kind == kind)
        .unwrap_or_else(|| panic!("the Image has a {kind:?} Rendition: {renditions:?}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[tokio::test]
async fn fresh_worker_migrates_creates_the_bucket_and_registers_firstview() {
    let env = fresh_env().await;
    let mut worker = Worker::start(&env.settings).await;
    worker.until_ready().await;

    assert_eq!(
        migrated_versions(&env.settings).await,
        embedded_versions(),
        "the Worker applies every embedded migration"
    );

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    assert_eq!(
        storage.list_sources().await.expect("list the Sources"),
        vec!["firstview".to_string()],
        "the one Source is firstview"
    );

    assert!(
        bucket_exists(&env.settings).await,
        "the Worker created the bucket"
    );

    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(
        status.success(),
        "SIGTERM exits 0, got {status}; stderr: {stderr}"
    );
    assert_every_line_is_json(&logs);
}

#[tokio::test]
async fn a_database_with_a_newer_migration_still_starts_and_crawls() {
    let env = fresh_env().await;
    apply_migrations(&env.settings, None).await;
    let newer = embedded_versions()
        .into_iter()
        .max()
        .expect("an embedded migration")
        + 1;
    sqlx::query(
        "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
         VALUES ($1, 'a migration newer than any this binary embeds', true, ''::bytea, 0)",
    )
    .bind(newer)
    .execute(&mut connection(&env.settings).await)
    .await
    .expect("record a migration newer than any this binary embeds");

    let mut worker = Worker::start(&env.settings).await;
    assert_ne!(
        worker.until_discovered().await,
        0,
        "the Worker crawls on the newer database"
    );
    worker.until_ready().await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");

    let mut expected = embedded_versions();
    expected.push(newer);
    assert_eq!(
        migrated_versions(&env.settings).await,
        expected,
        "the newer migration is left alone and none is applied twice"
    );
}

#[tokio::test]
async fn two_workers_starting_together_apply_each_migration_once() {
    let env = fresh_env().await;
    let mut first = Worker::start(&env.settings).await;
    let mut second = Worker::start(&env.settings).await;
    tokio::join!(first.until_ready(), second.until_ready());

    assert_eq!(
        migrated_versions(&env.settings).await,
        embedded_versions(),
        "every migration is applied once"
    );
    assert!(
        invalid_indexes(&env.settings).await.is_empty(),
        "no index is left INVALID"
    );

    for worker in [first, second] {
        let (status, _logs, stderr) = worker.sigterm_and_wait().await;
        assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
    }
}

/// An interrupted concurrent build leaves an INVALID index with the pending
/// migration's name, which makes that migration fail on every start until it
/// is dropped. A unique build over duplicate rows fails the same way, so the
/// test needs no race with a cancellation.
#[tokio::test]
async fn an_invalid_index_from_an_interrupted_build_is_repaired_on_start() {
    let env = fresh_env().await;
    apply_migrations(&env.settings, Some(14)).await;

    let mut setup = connection(&env.settings).await;
    for statement in [
        "CREATE TABLE scratch (x integer)",
        "INSERT INTO scratch VALUES (1), (1)",
    ] {
        sqlx::query(statement)
            .execute(&mut setup)
            .await
            .expect("set up the duplicate rows");
    }
    let build = sqlx::query("CREATE UNIQUE INDEX CONCURRENTLY image_shuffle_idx ON scratch (x)")
        .execute(&mut setup)
        .await;
    assert!(
        build.is_err(),
        "the duplicate rows stop the concurrent build"
    );
    assert_eq!(
        invalid_indexes(&env.settings).await,
        vec!["image_shuffle_idx".to_string()],
        "0015's index is left INVALID"
    );

    let mut worker = Worker::start(&env.settings).await;
    assert_ne!(
        worker.until_discovered().await,
        0,
        "the Worker crawls after the repair"
    );
    worker.until_ready().await;
    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");

    assert!(
        invalid_indexes(&env.settings).await.is_empty(),
        "the INVALID index is dropped and 0015 builds it again"
    );
    assert_eq!(
        migrated_versions(&env.settings).await,
        embedded_versions(),
        "0015 is recorded as applied"
    );
}

#[tokio::test]
async fn a_second_start_leaves_exactly_one_source() {
    let env = fresh_env().await;

    for run in 1..=2 {
        let mut worker = Worker::start(&env.settings).await;
        worker.until_ready().await;
        let (status, _logs, stderr) = worker.sigterm_and_wait().await;
        assert!(status.success(), "run {run} exits 0; stderr: {stderr}");
    }

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    assert_eq!(
        storage.list_sources().await.expect("list the Sources"),
        vec!["firstview".to_string()],
        "starting twice still leaves exactly one Source"
    );
    assert!(
        bucket_exists(&env.settings).await,
        "the bucket still exists"
    );
}

#[tokio::test]
async fn sigterm_makes_the_idle_worker_exit_zero_within_ten_seconds() {
    let env = fresh_env().await;
    let mut worker = Worker::start(&env.settings).await;
    worker.until_ready().await;

    let started = Instant::now();
    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    let elapsed = started.elapsed();

    assert!(
        status.success(),
        "SIGTERM exits 0, got {status}; stderr: {stderr}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "SIGTERM exits within 10 seconds, took {elapsed:?}"
    );
}

/// Settings whose Postgres is not up: a port nothing listens on.
fn settings_without_postgres() -> Settings {
    Settings {
        database_url: "postgres://runway:runway@127.0.0.1:1/runway".to_string(),
        s3_endpoint: "http://127.0.0.1:1".to_string(),
        s3_region: "us-east-1".to_string(),
        s3_bucket: "runway".to_string(),
        s3_access_key_id: "runway".to_string(),
        s3_secret_access_key: "runway-secret".into(),
    }
}

/// Pins the lossy decode by serving a listing page as the raw bytes firstVIEW
/// really sends, which `String::from_utf8` rejects.
#[tokio::test]
async fn a_listing_page_that_is_not_utf8_is_walked_anyway() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // As firstVIEW really serves it: a broken byte in a promo paragraph.
    let mut page = include_bytes!("fixtures/firstview/women-0.html").to_vec();
    page.extend_from_slice(b"<p>save images in your own favorites\xe2\x80? folder</p>");
    fake.serve_listing(page);

    let mut worker = Worker::start_with(&env.settings, &fake).await;
    assert_ne!(
        worker.until_discovered().await,
        0,
        "the page's rows are discovered despite its broken byte"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

/// devenv starts the Worker `after` Postgres and RustFS, but a service can
/// still be unreachable when the Worker starts, so the Worker waits for them
/// itself, and a stop during that wait still exits 0.
#[tokio::test]
async fn a_worker_started_before_postgres_waits_and_stops_cleanly() {
    let mut worker = Worker::start(&settings_without_postgres()).await;
    worker.until_step("connect").await;
    assert!(
        worker.still_running().await,
        "the Worker waits for Postgres instead of exiting"
    );

    let started = Instant::now();
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    let elapsed = started.elapsed();
    assert!(
        status.success(),
        "SIGTERM while waiting exits 0, got {status}; stderr: {stderr}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "a stop while waiting is as quick as any other, took {elapsed:?}"
    );
    assert_every_line_is_json(&logs);
}

#[tokio::test]
async fn a_missing_required_setting_exits_non_zero_and_names_it() {
    let env = fresh_env().await;
    let output = worker_command(&env.settings)
        .env_remove("DATABASE_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the Worker binary starts")
        .wait_with_output()
        .await
        .expect("the Worker exits");

    assert!(
        !output.status.success(),
        "a missing DATABASE_URL exits non-zero, got {}",
        output.status
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("DATABASE_URL"),
        "the error names DATABASE_URL: {text}"
    );
}

#[tokio::test]
async fn an_invalid_storage_budget_exits_non_zero_and_names_it() {
    let env = fresh_env().await;
    let output = worker_command(&env.settings)
        .env("RUNWAY_STORAGE_BUDGET", "ten")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the Worker binary starts")
        .wait_with_output()
        .await
        .expect("the Worker exits");

    assert!(
        !output.status.success(),
        "an invalid RUNWAY_STORAGE_BUDGET exits non-zero, got {}",
        output.status
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("RUNWAY_STORAGE_BUDGET"),
        "the error names RUNWAY_STORAGE_BUDGET: {text}"
    );
}

#[tokio::test]
async fn every_log_line_is_json_and_names_the_steps() {
    let env = fresh_env().await;
    let mut worker = Worker::start(&env.settings).await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the Worker exits 0; stderr: {stderr}");

    assert_every_line_is_json(&logs);
    let steps: Vec<String> = logs.iter().filter_map(|line| json_step(line)).collect();
    for step in ["connect", "migrate", "bucket", "source", "ready", "stop"] {
        assert!(
            steps.iter().any(|logged| logged == step),
            "a log line names the {step} step; steps: {steps:?}"
        );
    }
}

/// Run one full crawl: the Worker walks both listings, then fetches every
/// Image Collection, then waits for SIGTERM.
/// Returns the JSON log lines, for the warnings Discovery logs.
async fn crawl(settings: &Settings) -> Vec<String> {
    crawl_with(settings, fake_firstview()).await
}

async fn crawl_with(settings: &Settings, fake: &FakeFirstView) -> Vec<String> {
    crawl_with_env(settings, fake, &[]).await
}

async fn crawl_with_env(
    settings: &Settings,
    fake: &FakeFirstView,
    envs: &[(&str, &str)],
) -> Vec<String> {
    let mut worker = Worker::start_with_env(settings, fake, envs).await;
    worker.until_step("fetch").await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    logs
}

async fn crawl_with_retry(
    settings: &Settings,
    fake: &FakeFirstView,
    retry: &[(&str, &str)],
) -> Vec<String> {
    crawl_with_env(settings, fake, retry).await
}

async fn crawl_with_recheck(
    settings: &Settings,
    fake: &FakeFirstView,
    recheck_age: &str,
) -> Vec<String> {
    let mut worker = Worker::start_with_recheck(settings, fake, recheck_age).await;
    worker.until_step("fetch").await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    logs
}

/// Make one Image Collection's check `age` old, so the Recheck finds it.
async fn age_check(settings: &Settings, reference: &str, age: &str) {
    sqlx::query(
        "UPDATE image_collection_check c
            SET checked_at = now() - $2::text::interval
           FROM image_collection ic
          WHERE ic.id = c.image_collection_id
            AND ic.ref = $1::text::source_ref",
    )
    .bind(reference)
    .bind(age)
    .execute(&mut connection(settings).await)
    .await
    .unwrap_or_else(|err| panic!("age Image Collection {reference}'s check: {err}"));
}

/// Make the completed walks older than the Refresh interval, so the next
/// crawl walks the listings again.
async fn age_walks(settings: &Settings, age: &str) {
    sqlx::query("UPDATE source_listing_walk SET completed_at = now() - $1::text::interval")
        .bind(age)
        .execute(&mut connection(settings).await)
        .await
        .expect("age the completed walks");
}

fn collection_page_requests(fake: &FakeFirstView, reference: &str) -> Vec<String> {
    let id = format!("id={reference}");
    fake.image_collection_requests()
        .into_iter()
        .filter(|request| request.contains(&id))
        .collect()
}

fn image_file_requests(fake: &FakeFirstView, reference: &str) -> Vec<String> {
    let collection = format!("/files/{reference}/");
    fake.image_requests()
        .into_iter()
        .filter(|request| request.starts_with(&collection))
        .collect()
}

/// Fail if the fake saw no listing walk (a Refresh) between the third failed
/// request and the fourth, retried one, for requests containing `needle`.
fn assert_a_refresh_walk_precedes_the_retry(fake: &FakeFirstView, needle: &str, what: &str) {
    let requests = fake.requests();
    let attempts: Vec<usize> = requests
        .iter()
        .enumerate()
        .filter(|(_, request)| request.contains(needle))
        .map(|(index, _)| index)
        .collect();
    assert!(
        attempts.len() >= 4,
        "{what} was tried four times: {:?}",
        attempts.len()
    );
    let between = &requests[attempts[2] + 1..attempts[3]];
    assert!(
        between
            .iter()
            .any(|request| request.starts_with("/collection_results.php")),
        "the Refresh walks the listings before retrying the {what}: {between:?}"
    );
}

async fn connection(settings: &Settings) -> sqlx::PgConnection {
    <sqlx::PgConnection as sqlx::Connection>::connect(&settings.database_url)
        .await
        .expect("connect to the test database")
}

async fn completed_walks(settings: &Settings) -> Vec<String> {
    sqlx::query_scalar("SELECT listing::text FROM source_listing_walk ORDER BY listing")
        .fetch_all(&mut connection(settings).await)
        .await
        .expect("read the completed walks")
}

async fn fetch_work(settings: &Settings) -> (i64, i64) {
    sqlx::query_as(
        "SELECT count(*) AS total,
                count(*) FILTER (WHERE state IN ('queued', 'running')) AS pending
           FROM image_collection_fetch_work",
    )
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("read the Fetch work")
}

/// The id of a failed Fetch unit with all `attempts` tries used, if any.
async fn failed_fetch_work(settings: &Settings, reference: &str, attempts: i32) -> Option<i64> {
    sqlx::query_scalar(
        "SELECT id FROM image_collection_fetch_work
          WHERE image_collection_ref = $1 AND state = 'failed' AND attempts = $2
          ORDER BY id DESC LIMIT 1",
    )
    .bind(reference)
    .bind(attempts)
    .fetch_optional(&mut connection(settings).await)
    .await
    .expect("read a failed Fetch unit")
}

/// Whether a later Fetch unit for `reference` has finished.
async fn later_done_fetch(settings: &Settings, reference: &str, after: i64) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM image_collection_fetch_work
          WHERE image_collection_ref = $1 AND id > $2 AND state = 'done')",
    )
    .bind(reference)
    .bind(after)
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("read a later Fetch unit")
}

/// The id of a failed download unit with all `attempts` tries used, if any.
async fn failed_download_work(settings: &Settings, reference: &str, attempts: i32) -> Option<i64> {
    sqlx::query_scalar(
        "SELECT id FROM image_download_work
          WHERE image_ref = $1 AND state = 'failed' AND attempts = $2
          ORDER BY id DESC LIMIT 1",
    )
    .bind(reference)
    .bind(attempts)
    .fetch_optional(&mut connection(settings).await)
    .await
    .expect("read a failed download unit")
}

/// Whether a later download unit for `reference` has finished.
async fn later_done_download(settings: &Settings, reference: &str, after: i64) -> bool {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM image_download_work
          WHERE image_ref = $1 AND id > $2 AND state = 'done')",
    )
    .bind(reference)
    .bind(after)
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("read a later download unit")
}

/// When the listings were last completely walked, or `None` before any walk.
async fn latest_listing_walk(settings: &Settings) -> Option<chrono::DateTime<chrono::Utc>> {
    sqlx::query_scalar("SELECT max(completed_at) FROM source_listing_walk")
        .fetch_one(&mut connection(settings).await)
        .await
        .expect("read the latest completed walk")
}

fn chanel(designers: &[runway_storage::Designer]) -> &runway_storage::Designer {
    designers
        .iter()
        .find(|designer| designer.name.trim().eq_ignore_ascii_case("chanel"))
        .expect("the two CHANEL spellings give one Designer")
}

async fn image_collection(storage: &Storage, reference: &str) -> runway_storage::ImageCollection {
    for designer in storage.designers().await.expect("read the Designers") {
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            for image_collection in storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
            {
                if image_collection.source_ref == reference {
                    return image_collection;
                }
            }
        }
    }
    panic!("the crawl stores Image Collection {reference}");
}

#[tokio::test]
async fn a_crawl_fetches_every_image_collection_in_page_order() {
    let env = fresh_env().await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let fake = fake_firstview();

    let runway = image_collection(&storage, "58096").await;
    assert_eq!(runway.reported_count, Some(3));
    assert!(
        runway.checked_at.is_some(),
        "the Fetch records when it checked"
    );
    assert_eq!(
        storage
            .image_collection_images(runway.id)
            .await
            .expect("read the Image Collection's Images"),
        [
            Image {
                source_ref: "9234467".to_string(),
                source_url: format!("{}/files/58096/9234467-6ac40651e6d08.jpg", fake.base_url()),
                position: 0,
                listed: true,
            },
            Image {
                source_ref: "9234468".to_string(),
                source_url: format!("{}/files/58096/9234468-6ac4065447579.jpg", fake.base_url()),
                position: 1,
                listed: true,
            },
            Image {
                source_ref: "9234469".to_string(),
                source_url: format!("{}/files/58096/9234469-6ac406568475d.jpg", fake.base_url()),
                position: 2,
                listed: true,
            },
        ],
        "the Images keep firstVIEW's order, ids and full URLs"
    );

    let details = image_collection(&storage, "58097").await;
    assert_eq!(details.reported_count, Some(2));
    assert_eq!(
        storage
            .image_collection_images(details.id)
            .await
            .expect("read the Details Images")
            .iter()
            .map(|image| image.source_ref.as_str())
            .collect::<Vec<_>>(),
        ["9234582", "9234584"]
    );

    // Every Image Collection was checked, including the fake's empty ones.
    let mut checked = 0;
    for designer in storage.designers().await.expect("read the Designers") {
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            checked += storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
                .into_iter()
                .filter(|image_collection| image_collection.checked_at.is_some())
                .count();
        }
    }
    assert_eq!(checked, 23, "every Image Collection has a check");
}

#[tokio::test]
async fn a_collection_that_always_fails_is_failed_after_the_attempt_limit_and_the_rest_are_stored()
{
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.fail_collection("58097", 3);
    crawl_with_retry(&env.settings, &fake, FAST_RETRIES).await;

    let (state, attempts, last_error): (String, i32, Option<String>) = sqlx::query_as(
        "SELECT state::text, attempts, last_error::text
           FROM image_collection_fetch_work
          WHERE image_collection_ref = '58097'",
    )
    .fetch_one(&mut connection(&env.settings).await)
    .await
    .expect("read the failed Fetch");
    assert_eq!(state, "failed");
    assert_eq!(attempts, 3, "it used every allowed attempt");
    let last_error = last_error.expect("a failed unit says why");
    assert!(
        last_error.contains("500"),
        "the last error is recorded: {last_error}"
    );

    let storage = connect_storage(&env.settings).await;
    let designers = storage.designers().await.expect("read the Designers");
    assert_eq!(
        image_collection_refs(&storage, &designers).await.len(),
        23,
        "the failed Image Collection was still discovered"
    );
    assert_eq!(
        checked_image_collections(&storage).await,
        22,
        "every other Image Collection was fetched, the empty ones included"
    );
    assert_eq!(
        image_renditions(&storage, &env.settings, "9234467")
            .await
            .len(),
        2,
        "the crawl stored the other Image Collections' Images"
    );
}

#[tokio::test]
async fn a_listing_page_with_no_count_is_retried_and_the_walk_reaches_the_last_page() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.no_count_listing(2);
    let logs = crawl_with_retry(&env.settings, &fake, FAST_RETRIES).await;

    let storage = connect_storage(&env.settings).await;
    let designers = storage.designers().await.expect("read the Designers");
    assert_eq!(
        image_collection_refs(&storage, &designers).await.len(),
        23,
        "the listing's rows are stored once the page answers"
    );
    assert_eq!(
        completed_walks(&env.settings).await,
        ["men", "women"],
        "the walk is complete past the soft failures"
    );
    let women = fake
        .listing_requests()
        .iter()
        .filter(|request| request.contains("s_g=Women") && request.contains("page=0"))
        .count();
    assert_eq!(women, 3, "two no-count pages, then the rows");
    assert!(
        fake.listing_requests()
            .iter()
            .any(|request| request.contains("s_g=Women") && request.contains("page=1")),
        "the last page of the listing is reached"
    );
    assert!(
        warned(&logs, "no result count"),
        "the Worker names the soft failure: {logs:?}"
    );
}

#[tokio::test]
async fn a_no_count_listing_page_at_one_concurrency_crawls_on_after_the_pause() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.no_count_listing(1);
    // The pause and the retry's wait are jittered within the same 300ms, so the
    // retry often meets the pause still running and waits it out -- at
    // concurrency 1 there is no other request in flight to take the slot.
    crawl_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_CONCURRENCY", "1"),
            ("RUNWAY_MAX_ATTEMPTS", "3"),
            ("RUNWAY_BACKOFF_BASE", "300ms"),
            ("RUNWAY_BACKOFF_CAP", "300ms"),
        ],
    )
    .await;

    assert_eq!(
        completed_walks(&env.settings).await,
        ["men", "women"],
        "the walk is complete past the no-count page"
    );
    let storage = connect_storage(&env.settings).await;
    let designers = storage.designers().await.expect("read the Designers");
    assert_eq!(
        image_collection_refs(&storage, &designers).await.len(),
        23,
        "the listing's rows are stored once the page answers"
    );
}

#[tokio::test]
async fn an_image_that_fails_once_is_retried_and_gets_its_two_renditions() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.fail_image("9234467", 1);
    crawl_with_retry(&env.settings, &fake, FAST_RETRIES).await;

    let storage = connect_storage(&env.settings).await;
    assert_eq!(
        image_renditions(&storage, &env.settings, "9234467")
            .await
            .len(),
        2,
        "the retried Image has its full Rendition and thumbnail"
    );
    assert_eq!(
        fake.image_requests()
            .iter()
            .filter(|request| request.contains("/9234467-"))
            .count(),
        2,
        "the Image was tried twice"
    );
}

#[tokio::test]
async fn fetch_waits_for_every_listing_page() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    assert_eq!(
        fake.image_collections_before_listings(),
        0,
        "no collection_images.php request before the last listing page answered"
    );
    let requests = fake.image_collection_requests();
    assert_eq!(
        requests.len(),
        23,
        "one page per discovered Image Collection"
    );
    for request in requests {
        assert!(
            request.contains("list=all"),
            "the Fake asked for all Images: {request}"
        );
    }
}

/// The Image Collection ids the fake was asked to fetch, in request order.
fn fetched(fake: &FakeFirstView) -> Vec<String> {
    fake.image_collection_requests()
        .iter()
        .map(|request| {
            request
                .trim_start_matches("/collection_images.php?id=")
                .split('&')
                .next()
                .expect("the request names an id")
                .to_string()
        })
        .collect()
}

async fn random_crawl(seed: &str) -> Vec<String> {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_CRAWL_ORDER", "random"),
            ("RUNWAY_CRAWL_SEED", seed),
        ],
    )
    .await;
    fetched(&fake)
}

#[tokio::test]
async fn the_random_order_is_the_same_for_one_seed_and_different_for_another() {
    let one = random_crawl("7").await;
    let same = random_crawl("7").await;
    let other = random_crawl("8").await;

    assert_eq!(one, same, "the same seed fetches the same order");
    assert_ne!(one, other, "another seed fetches another order");

    let sorted = |mut order: Vec<String>| {
        order.sort();
        order
    };
    assert_eq!(
        sorted(one),
        sorted(other),
        "both seeds fetch every Image Collection"
    );
}

#[tokio::test]
async fn the_oldest_season_is_fetched_and_its_images_downloaded_first() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    assert_eq!(
        fetched(&fake).first().map(String::as_str),
        Some("1001"),
        "Fall / Winter 1989 first, though the listings show 2027 first"
    );

    let downloads = fake.image_requests();
    assert!(
        downloads[..2]
            .iter()
            .all(|request| request.starts_with("/files/1001/")),
        "the 1989 Image Collection's Images download first: {downloads:?}"
    );
}

#[tokio::test]
async fn within_one_year_the_year_alone_comes_before_cruise_and_spring_summer() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    let one_year = fetched(&fake)
        .into_iter()
        .filter(|id| ["1002", "3421", "1003", "3001"].contains(&id.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        one_year,
        ["1002", "3421", "1003", "3001"],
        "2026: the year alone, Cruise, Spring / Summer, Fall / Winter"
    );
}

#[tokio::test]
async fn a_recheck_enqueued_fetch_follows_the_crawl_order() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;
    let before = fetched(&fake).len();

    // Only these two checks are due: the 2027 one ages first, so insertion
    // order would fetch it first, and the Season's key puts 1989 first.
    age_check(&env.settings, "58096", "2 hours").await;
    age_check(&env.settings, "1001", "3 hours").await;
    crawl_with_recheck(&env.settings, &fake, "5400s").await;

    assert_eq!(
        fetched(&fake)[before..],
        ["1001", "58096"],
        "a Recheck enqueues its Fetch under the Season's Crawl Order key"
    );
}

#[tokio::test]
async fn a_second_crawl_keeps_the_images_and_queues_no_second_download() {
    let env = fresh_env().await;
    crawl(&env.settings).await;
    age_walks(&env.settings, "7 hours").await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let images = storage
        .image_collection_images(image_collection(&storage, "58096").await.id)
        .await
        .expect("read the Images");
    assert_eq!(
        images
            .iter()
            .map(|image| image.source_ref.as_str())
            .collect::<Vec<_>>(),
        ["9234467", "9234468", "9234469"],
        "the second crawl creates no duplicate Image"
    );

    let (total_images, total_downloads, pending): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM image),
                (SELECT count(*) FROM image_download_work),
                (SELECT count(*) FROM image_download_work
                  WHERE state IN ('queued', 'running'))",
    )
    .fetch_one(&mut connection(&env.settings).await)
    .await
    .expect("count the Images and their downloads");
    assert_eq!(total_images, 7, "the fake's seven Images, once each");
    assert_eq!(
        (total_downloads, pending),
        (7, 0),
        "each Image has one download, and the second crawl queues none"
    );
}

#[tokio::test]
async fn a_recheck_of_an_unchanged_image_collection_updates_only_its_check_time() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let before = image_collection(&storage, "58096").await;
    let images_before = storage
        .image_collection_images(before.id)
        .await
        .expect("read the Images before the Recheck");
    let pages_before = collection_page_requests(&fake, "58096").len();
    let files_before = image_file_requests(&fake, "58096").len();

    age_check(&env.settings, "58096", "1 hour").await;
    crawl_with_recheck(&env.settings, &fake, "2s").await;

    let after = image_collection(&storage, "58096").await;
    assert_eq!(after.reported_count, before.reported_count);
    assert!(
        after.checked_at > before.checked_at,
        "the Recheck records the new check time: {:?} then {:?}",
        before.checked_at,
        after.checked_at
    );
    assert_eq!(
        storage
            .image_collection_images(after.id)
            .await
            .expect("read the Images after the Recheck"),
        images_before,
        "an unchanged count leaves the Images untouched"
    );
    assert_eq!(
        collection_page_requests(&fake, "58096").len(),
        pages_before + 1,
        "the stale Image Collection page is read once more"
    );
    assert_eq!(
        image_file_requests(&fake, "58096").len(),
        files_before,
        "an unchanged count requests no Image"
    );
}

#[tokio::test]
async fn a_recheck_of_a_grown_image_collection_adds_its_new_images_and_renditions() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    fake.set_image_collection_page(
        "58096",
        include_str!("fixtures/firstview/collection-58096-grown.html"),
    );
    age_check(&env.settings, "58096", "1 hour").await;
    crawl_with_recheck(&env.settings, &fake, "2s").await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let image_collection = image_collection(&storage, "58096").await;
    assert_eq!(image_collection.reported_count, Some(4));
    assert_eq!(
        storage
            .image_collection_images(image_collection.id)
            .await
            .expect("read the grown Image Collection's Images")
            .iter()
            .map(|image| (image.source_ref.as_str(), image.position, image.listed))
            .collect::<Vec<_>>(),
        [
            ("9234467", 0, true),
            ("9234468", 1, true),
            ("9234469", 2, true),
            ("9234470", 3, true),
        ],
        "the new Image is added at its position"
    );

    let renditions = image_renditions(&storage, &env.settings, "9234470").await;
    assert_eq!(renditions.len(), 2, "the new Image gets both Renditions");
    assert_eq!(rendition(&renditions, RenditionKind::Full).width, 1200);
    assert_eq!(rendition(&renditions, RenditionKind::Thumbnail).width, 512);
}

#[tokio::test]
async fn a_recheck_of_a_shrunk_image_collection_keeps_the_vanished_image() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    fake.set_image_collection_page(
        "58096",
        include_str!("fixtures/firstview/collection-58096-shrunk.html"),
    );
    age_check(&env.settings, "58096", "1 hour").await;
    crawl_with_recheck(&env.settings, &fake, "2s").await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let image_collection = image_collection(&storage, "58096").await;
    assert_eq!(image_collection.reported_count, Some(2));
    assert_eq!(
        storage
            .image_collection_images(image_collection.id)
            .await
            .expect("read the shrunk Image Collection's Images")
            .iter()
            .map(|image| (image.source_ref.as_str(), image.position, image.listed))
            .collect::<Vec<_>>(),
        [
            ("9234467", 0, true),
            ("9234468", 1, false),
            ("9234469", 1, true),
        ],
        "the remaining Images move and the vanished one keeps its last position"
    );

    let vanished = image_renditions(&storage, &env.settings, "9234468").await;
    assert_eq!(
        vanished.len(),
        2,
        "the vanished Image keeps its full Rendition and thumbnail"
    );
}

#[tokio::test]
async fn a_crawl_stores_the_full_image_and_our_own_thumbnail() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");

    for source_ref in ["9234467", "9234468", "9234469", "9234582", "9234584"] {
        let renditions = image_renditions(&storage, &env.settings, source_ref).await;
        assert_eq!(
            renditions.len(),
            2,
            "Image {source_ref} has exactly its full Rendition and thumbnail"
        );

        let full = rendition(&renditions, RenditionKind::Full);
        assert_eq!(
            (full.width, full.height),
            (1200, 800),
            "the full image's decoded dimensions are recorded"
        );
        let thumbnail = rendition(&renditions, RenditionKind::Thumbnail);
        assert_eq!(
            (thumbnail.width, thumbnail.height),
            (512, 341),
            "the thumbnail's longest side is 512 and its aspect is kept"
        );

        for rendition in renditions {
            let bytes = storage
                .rendition_bytes(&rendition.sha256)
                .await
                .unwrap_or_else(|err| panic!("read {source_ref}'s {rendition:?}: {err}"));
            assert_eq!(
                Sha256::digest(&bytes).to_vec(),
                rendition.sha256,
                "the object's bytes hash to its sha256"
            );
            assert_eq!(rendition.byte_size, bytes.len() as i64);
            assert_eq!(rendition.content_type, "image/jpeg");
            let digest = hex(&rendition.sha256);
            let object = s3_client(&env.settings)
                .head_object()
                .bucket(&env.settings.s3_bucket)
                .key(format!("objects/{}/{digest}", &digest[..2]))
                .send()
                .await
                .expect("head the stored object");
            assert_eq!(object.content_type(), Some("image/jpeg"));
        }
    }

    assert!(
        fake.image_requests()
            .iter()
            .all(|request| !request.contains("thumb_")),
        "the Source's thumbnail is never requested: {:?}",
        fake.image_requests()
    );
}

#[tokio::test]
async fn identical_image_bytes_are_stored_once() {
    let env = fresh_env().await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let a = image_renditions(&storage, &env.settings, "9234467").await;
    let b = image_renditions(&storage, &env.settings, "9234582").await;

    for kind in [RenditionKind::Full, RenditionKind::Thumbnail] {
        assert_eq!(
            rendition(&a, kind).sha256,
            rendition(&b, kind).sha256,
            "two Image Collections' {kind:?} Renditions point at one object"
        );
    }

    let objects = object_keys(&env.settings).await;
    assert_eq!(objects.len(), 12, "six distinct fulls and six thumbnails");
    let full = rendition(&a, RenditionKind::Full);
    let digest = hex(&full.sha256);
    let key = format!("objects/{}/{digest}", &digest[..2]);
    assert_eq!(
        objects.iter().filter(|object| **object == key).count(),
        1,
        "the shared full image is stored once"
    );

    let stored = storage.stored_bytes().await.expect("read the bytes stored");
    let mut expected = 0;
    for object in &objects {
        expected += s3_client(&env.settings)
            .head_object()
            .bucket(&env.settings.s3_bucket)
            .key(object)
            .send()
            .await
            .expect("head a stored object")
            .content_length()
            .expect("the object has a length");
    }
    assert_eq!(stored, expected, "the bytes stored count each object once");
}

#[tokio::test]
async fn a_second_crawl_stores_no_new_object_and_asks_for_no_stored_image_again() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let keys_before = object_keys(&env.settings).await;
    let bytes_before = storage.stored_bytes().await.expect("read the bytes stored");
    let requests_before = fake.image_requests();
    assert_eq!(requests_before.len(), 7, "one full-image request per Image");

    crawl_with(&env.settings, &fake).await;

    assert_eq!(object_keys(&env.settings).await, keys_before);
    assert_eq!(
        storage.stored_bytes().await.expect("read the bytes stored"),
        bytes_before,
        "the second crawl stores no new object"
    );
    assert_eq!(
        fake.image_requests(),
        requests_before,
        "an Image already stored is not requested again"
    );
}

#[tokio::test]
async fn a_crawl_stops_at_the_storage_budget_and_a_restart_without_one_completes_it() {
    // One fake serves both crawls, so their stored Source URLs are the same.
    let fake = FakeFirstView::start();
    let reference = fresh_env().await;
    crawl_with(&reference.settings, &fake).await;

    // About three Images' worth: the first three the crawl would download.
    let budget = first_downloads_bytes(&reference.settings, 3).await;
    assert!(budget > 0, "the fake's Images have bytes");

    let capped = fresh_env().await;
    let mut worker = Worker::start_with_budget(&capped.settings, &fake, budget).await;
    worker.until_ready().await;

    let storage = connect_storage(&capped.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    assert_eq!(
        storage.stored_bytes().await.expect("read the bytes stored"),
        budget,
        "the bytes stored stop at the budget"
    );
    assert!(
        storage
            .pending_image_downloads(source_id)
            .await
            .expect("read the pending downloads"),
        "the downloads stay queued"
    );

    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(
        status.success(),
        "the capped crawl exits 0; stderr: {stderr}"
    );
    assert_every_line_is_json(&logs);

    let warnings = logs
        .iter()
        .filter(|line| line.contains("Storage Budget"))
        .count();
    assert_eq!(warnings, 1, "the budget is logged once: {logs:?}");
    let warning = budget_warning(&logs);
    assert_eq!(
        warning
            .pointer("/fields/stored_bytes")
            .and_then(Value::as_i64),
        Some(budget),
        "the warning gives the total: {warning}"
    );
    assert_eq!(
        warning.pointer("/fields/budget").and_then(Value::as_i64),
        Some(budget),
        "the warning gives the budget: {warning}"
    );
    assert_eq!(
        download_states(&capped.settings).await,
        (3, 4),
        "three Images are downloaded and four stay queued"
    );

    // The same database, started with no budget at all, finishes the crawl.
    let mut restarted = Worker::start_with(&capped.settings, &fake).await;
    restarted.until_ready().await;
    let (status, _logs, stderr) = restarted.sigterm_and_wait().await;
    assert!(status.success(), "the restart exits 0; stderr: {stderr}");

    assert_eq!(
        download_states(&capped.settings).await,
        (7, 0),
        "every download completes"
    );
    assert_eq!(
        catalogue_snapshot(&storage, &capped.settings).await,
        catalogue_snapshot(
            &connect_storage(&reference.settings).await,
            &reference.settings
        )
        .await,
        "the restart stores the same catalogue, with no duplicate object or Rendition"
    );
}

/// The bytes of the first `count` Image downloads' Renditions.
async fn first_downloads_bytes(settings: &Settings, count: i64) -> i64 {
    sqlx::query_scalar(
        "SELECT coalesce(sum(so.byte_size), 0)::bigint AS bytes
           FROM (SELECT image_ref FROM image_download_work ORDER BY order_key, id LIMIT $1) w
           JOIN image i ON i.ref = w.image_ref
           JOIN rendition r ON r.image_id = i.id
           JOIN stored_object so ON so.sha256 = r.sha256",
    )
    .bind(count)
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("read the first downloads' bytes")
}

/// How many listing pages, Fetches and downloads are claimed and running now.
async fn running_work(settings: &Settings) -> i64 {
    sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM listing_page_work WHERE state = 'running')\n              + (SELECT count(*) FROM image_collection_fetch_work WHERE state = 'running')\n              + (SELECT count(*) FROM image_download_work WHERE state = 'running')",
    )
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("read the running work")
}

/// How many Image downloads are done and how many still wait.
async fn download_states(settings: &Settings) -> (i64, i64) {
    sqlx::query_as(
        "SELECT count(*) FILTER (WHERE state = 'done') AS done,
                count(*) FILTER (WHERE state IN ('queued', 'running')) AS pending
           FROM image_download_work",
    )
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("read the download work")
}

/// The warning that the Storage Budget was reached, with its fields.
fn budget_warning(logs: &[String]) -> Value {
    logs.iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|value| {
            value.get("level").and_then(Value::as_str) == Some("WARN")
                && value
                    .pointer("/fields/message")
                    .and_then(Value::as_str)
                    .is_some_and(|message| message.contains("Storage Budget"))
        })
        .unwrap_or_else(|| panic!("the Worker warns that the Storage Budget was reached: {logs:?}"))
}

/// Every progress line the Worker logged, in order.
fn progress_lines(logs: &[String]) -> Vec<Value> {
    logs.iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| value.pointer("/fields/step").and_then(Value::as_str) == Some("progress"))
        .collect()
}

/// The last progress line, which the Worker logs when the crawl ends.
fn last_progress(logs: &[String]) -> Value {
    progress_lines(logs)
        .pop()
        .unwrap_or_else(|| panic!("the Worker logs progress: {logs:?}"))
}

fn progress_field(progress: &Value, name: &str) -> i64 {
    progress
        .pointer(&format!("/fields/{name}"))
        .and_then(Value::as_i64)
        .unwrap_or_else(|| panic!("the progress line carries {name}: {progress}"))
}

#[tokio::test]
async fn progress_fields_end_equal_to_what_the_storage_crate_reads() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    let mut worker =
        Worker::start_with_env(&env.settings, &fake, &[("RUNWAY_PROGRESS_INTERVAL", "1s")]).await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    assert_every_line_is_json(&logs);

    let progress = last_progress(&logs);
    let storage = connect_storage(&env.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    let counts = storage
        .progress_counts(source_id)
        .await
        .expect("read the progress counts");
    let catalogue = storage
        .catalogue_counts(source_id)
        .await
        .expect("read the catalogue counts");

    assert_eq!(
        progress_field(&progress, "image_collections_discovered"),
        counts.image_collections_discovered,
        "the progress line's discovered Image Collections end at the stored count"
    );
    assert_eq!(
        progress_field(&progress, "image_collections_fetched"),
        counts.image_collections_fetched,
        "the progress line's fetched Image Collections end at the checked count"
    );
    assert_eq!(
        progress_field(&progress, "images_stored"),
        catalogue.images_stored,
        "the progress line's stored Images end at the count with a full Rendition"
    );
    assert_eq!(
        progress_field(&progress, "stored_bytes"),
        storage.stored_bytes().await.expect("read the bytes stored"),
        "the progress line's bytes end at the running total of stored objects"
    );

    let walks = logs
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|value| {
            value.pointer("/fields/message").and_then(Value::as_str)
                == Some("listing walk completed")
        })
        .collect::<Vec<_>>();
    assert_eq!(walks.len(), 2, "one line per listing walk: {walks:?}");
    for listing in ["men", "women"] {
        assert!(
            walks.iter().any(|walk| {
                walk.pointer("/fields/listing").and_then(Value::as_str) == Some(listing)
            }),
            "the {listing} walk completion is logged: {walks:?}"
        );
    }
}

#[tokio::test]
async fn a_progress_line_carries_the_budget_only_when_one_is_set() {
    let capped = fresh_env().await;
    let fake = FakeFirstView::start();
    let budget = 10_000_000_000;
    let mut worker = Worker::start_with_options(
        &capped.settings,
        &fake,
        &[("RUNWAY_PROGRESS_INTERVAL", "1s")],
        None,
        Some(budget),
    )
    .await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    let progress = last_progress(&logs);
    assert_eq!(
        progress_field(&progress, "budget"),
        budget,
        "a budgeted crawl's progress line carries the budget"
    );

    let free = fresh_env().await;
    let fake = FakeFirstView::start();
    let mut worker =
        Worker::start_with_env(&free.settings, &fake, &[("RUNWAY_PROGRESS_INTERVAL", "1s")]).await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    let progress = last_progress(&logs);
    assert!(
        progress.pointer("/fields/budget").is_none(),
        "with no budget the progress line has no budget field: {progress}"
    );
}

#[tokio::test]
async fn progress_lines_carry_the_queue_counts_and_a_restart_below_the_budget_logs_it() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // One byte is already reached by the first download, so the rest stay
    // queued and the progress line's queue counts are not all zero.
    let mut worker = Worker::start_with_options(
        &env.settings,
        &fake,
        &[("RUNWAY_PROGRESS_INTERVAL", "1s")],
        None,
        Some(1),
    )
    .await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(
        status.success(),
        "the capped crawl exits 0; stderr: {stderr}"
    );
    let progress = last_progress(&logs);

    let storage = connect_storage(&env.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    let counts = storage
        .progress_counts(source_id)
        .await
        .expect("read the progress counts");
    let catalogue = storage
        .catalogue_counts(source_id)
        .await
        .expect("read the catalogue counts");
    assert!(
        catalogue.image_downloads_queued > 0,
        "the budget leaves downloads queued"
    );
    for (name, expected) in [
        ("listing_pages_queued", counts.listing_pages_queued),
        ("listing_pages_failed", catalogue.listing_pages_failed),
        (
            "image_collection_fetches_queued",
            counts.image_collection_fetches_queued,
        ),
        (
            "image_collection_fetches_failed",
            catalogue.image_collection_fetches_failed,
        ),
        ("image_downloads_queued", catalogue.image_downloads_queued),
        ("image_downloads_failed", catalogue.image_downloads_failed),
    ] {
        assert_eq!(
            progress_field(&progress, name),
            expected,
            "the progress line's {name} ends at what the storage crate reads"
        );
    }

    // Raising the budget lets the next Worker finish, and it logs the state it
    // knows: the stored bytes are below the budget, so the queued downloads run.
    let mut restarted = Worker::start_with_options(
        &env.settings,
        &fake,
        &[("RUNWAY_PROGRESS_INTERVAL", "1s")],
        None,
        Some(10_000_000_000),
    )
    .await;
    restarted.until_ready().await;
    let (status, logs, stderr) = restarted.sigterm_and_wait().await;
    assert!(status.success(), "the restart exits 0; stderr: {stderr}");
    let below = logs
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(|value| value.pointer("/fields/step").and_then(Value::as_str) == Some("budget"))
        .unwrap_or_else(|| {
            panic!("a restart below the budget logs that it runs downloads: {logs:?}")
        });
    assert_eq!(
        below.pointer("/fields/budget").and_then(Value::as_i64),
        Some(10_000_000_000),
        "the line carries the budget: {below}"
    );
    assert_eq!(
        below
            .pointer("/fields/stored_bytes")
            .and_then(Value::as_i64),
        Some(progress_field(&progress, "stored_bytes")),
        "the line carries the bytes stored when the Worker started: {below}"
    );
}

#[tokio::test]
async fn a_restart_with_nothing_queued_claims_no_budget_lift() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // A complete crawl: the download pass ends before the Worker stops, so the
    // restart has nothing queued to run.
    crawl_with(&env.settings, &fake).await;

    let mut worker = Worker::start_with_options(
        &env.settings,
        &fake,
        &[("RUNWAY_PROGRESS_INTERVAL", "1s")],
        None,
        Some(10_000_000_000),
    )
    .await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the restart exits 0; stderr: {stderr}");

    let storage = connect_storage(&env.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    let catalogue = storage
        .catalogue_counts(source_id)
        .await
        .expect("read the catalogue counts");
    assert_eq!(
        catalogue.image_downloads_queued, 0,
        "the finished crawl left no download queued"
    );
    assert!(
        storage.stored_bytes().await.expect("read the bytes stored") > 0,
        "the finished crawl stored objects, so a budget line would have a value to carry"
    );
    assert!(
        logs.iter()
            .filter_map(|line| serde_json::from_str::<Value>(line).ok())
            .all(|value| value.pointer("/fields/step").and_then(Value::as_str) != Some("budget")),
        "a restart with nothing queued logs no budget line: {logs:?}"
    );
}

#[tokio::test]
async fn progress_lines_carry_the_failed_units_of_each_queue() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.fail_collection("58097", usize::MAX);
    fake.fail_image("9234467", usize::MAX);
    let mut envs = FAST_RETRIES.to_vec();
    envs.push(("RUNWAY_PROGRESS_INTERVAL", "1s"));
    let mut worker = Worker::start_with_env(&env.settings, &fake, &envs).await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    let progress = last_progress(&logs);

    let storage = connect_storage(&env.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    let catalogue = storage
        .catalogue_counts(source_id)
        .await
        .expect("read the catalogue counts");
    assert!(
        catalogue.image_collection_fetches_failed > 0,
        "a Fetch that always fails is marked failed"
    );
    assert!(
        catalogue.image_downloads_failed > 0,
        "a download that always fails is marked failed"
    );
    assert_eq!(
        progress_field(&progress, "listing_pages_failed"),
        catalogue.listing_pages_failed,
        "the progress line's failed listing pages end at what the storage crate reads"
    );
    assert_eq!(
        progress_field(&progress, "image_collection_fetches_failed"),
        catalogue.image_collection_fetches_failed,
        "the progress line's failed Fetches end at what the storage crate reads"
    );
    assert_eq!(
        progress_field(&progress, "image_downloads_failed"),
        catalogue.image_downloads_failed,
        "the progress line's failed downloads end at what the storage crate reads"
    );
}

#[tokio::test]
async fn a_retried_failed_download_is_counted_in_the_progress_queue() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.fail_image("9234467", usize::MAX);
    let mut envs = FAST_RETRIES.to_vec();
    envs.push(("RUNWAY_PROGRESS_INTERVAL", "1s"));

    // The first run marks the Image download failed.
    let mut worker = Worker::start_with_env(&env.settings, &fake, &envs).await;
    worker.until_ready().await;
    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the first run exits 0; stderr: {stderr}");

    // The second run enqueues that failed unit again, and the queue figures
    // must follow the new row from queued through failed.
    let mut worker = Worker::start_with_env(&env.settings, &fake, &envs).await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the retry run exits 0; stderr: {stderr}");
    let progress = last_progress(&logs);

    let storage = connect_storage(&env.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    let catalogue = storage
        .catalogue_counts(source_id)
        .await
        .expect("read the catalogue counts");
    assert!(
        catalogue.image_downloads_failed > 1,
        "the retried unit failed again"
    );
    assert_eq!(
        progress_field(&progress, "image_downloads_queued"),
        catalogue.image_downloads_queued,
        "the progress line's queued downloads follow the retried unit"
    );
    assert_eq!(
        progress_field(&progress, "image_downloads_failed"),
        catalogue.image_downloads_failed,
        "the progress line's failed downloads include the retried unit"
    );
}

#[tokio::test]
async fn progress_lines_carry_the_concurrency_and_it_drops_after_a_push_back() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.set_delay(Duration::from_millis(100));
    fake.push_back_once(2);
    let mut envs = FAST_RETRIES.to_vec();
    envs.push(("RUNWAY_CONCURRENCY", "2"));
    envs.push(("RUNWAY_PROGRESS_INTERVAL", "1s"));
    let mut worker = Worker::start_with_env(&env.settings, &fake, &envs).await;
    worker.until_ready().await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");

    let lines = progress_lines(&logs);
    assert!(!lines.is_empty(), "the Worker logged progress: {logs:?}");
    assert!(
        lines
            .iter()
            .all(|line| progress_field(line, "concurrency") <= 2),
        "the line never carries more than the configured concurrency: {lines:?}"
    );
    assert!(
        lines
            .iter()
            .any(|line| progress_field(line, "concurrency") == 1),
        "the 429 halves the limit from 2 to 1, and the progress line says so: {lines:?}"
    );
}

#[tokio::test]
async fn a_crawl_stores_designers_collections_and_image_collections() {
    let env = fresh_env().await;
    let fake = fake_firstview();
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");
    assert_eq!(
        designers.len(),
        15,
        "every row's Designer once: {:?}",
        designers.iter().map(|d| &d.name).collect::<Vec<_>>()
    );

    let names: Vec<&str> = designers
        .iter()
        .map(|designer| designer.name.trim())
        .collect();
    for expected in [
        "Acne",
        "Amarca",
        "Angel Sanchez",
        "Ashlyn",
        "Chloe",
        "Comme des Garcons",
        "Dior",
        "Egonlab",
        "Fashion East",
        "Fendi",
        "Gucci",
        "Loewe",
        "Prada",
        "Victoria's Secret",
    ] {
        assert!(names.contains(&expected), "the crawl stores {expected}");
    }

    // " CHANEL " on page 0 and "Chanel" on page 1 are one Designer with one
    // Collection of two Image Collections: the runway and the details.
    let chanel = chanel(&designers);
    let collections = storage
        .designer_collections(chanel.id)
        .await
        .expect("read CHANEL's Collections");
    assert_eq!(collections.len(), 1);
    assert_eq!(
        collections[0].season,
        Season {
            year: 2027,
            term: SeasonTerm::SpringSummer,
        }
    );
    assert_eq!(collections[0].category, Category::ReadyToWear);
    assert_eq!(collections[0].gender, Gender::Women);

    let image_collections = storage
        .collection_image_collections(collections[0].id)
        .await
        .expect("read the Collection's Image Collections");
    assert_eq!(image_collections.len(), 2);
    for (kind, reference) in [
        (ImageCollectionKind::Runway, "58096"),
        (ImageCollectionKind::Details, "58097"),
    ] {
        let found = image_collections
            .iter()
            .find(|image_collection| image_collection.kind == kind)
            .unwrap_or_else(|| panic!("the {kind:?} Image Collection is stored"));
        assert_eq!(found.source_ref, reference);
        assert_eq!(
            found.source_url,
            format!("{}/collection_images.php?id={reference}", fake.base_url()),
            "the Source Link holds firstVIEW's id and URL"
        );
        assert!(
            found.reported_count.is_some(),
            "the Fetch recorded the reported count"
        );
        assert!(
            found.checked_at.is_some(),
            "the Fetch recorded when it checked"
        );
    }

    // Every row of both listings is discovered, page 0 included.
    let mut all_refs = Vec::new();
    let mut kinds = Vec::new();
    let mut collection_count = 0;
    let mut men_refs = Vec::new();
    for designer in &designers {
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            collection_count += 1;
            for image_collection in storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
            {
                all_refs.push(image_collection.source_ref.clone());
                if !kinds.contains(&image_collection.kind) {
                    kinds.push(image_collection.kind);
                }
                if collection.gender == Gender::Men {
                    men_refs.push(image_collection.source_ref);
                }
            }
        }
    }
    all_refs.sort();
    assert_eq!(
        all_refs,
        [
            "1001", "1002", "1003", "2046", "2063", "3001", "3421", "4102", "54773", "57818",
            "57819", "57861", "57865", "57879", "57934", "58096", "58097", "58101", "58102",
            "58103", "58104", "58105", "58106",
        ],
        "every listing row but the Street Style one, both pages of Women and the Men page"
    );
    assert_eq!(collection_count, 21);
    assert_eq!(kinds.len(), 5, "rows cover every kind: {kinds:?}");
    men_refs.sort();
    assert_eq!(men_refs, ["57861", "57865", "57879"], "the Men's rows");

    let year_only = designs_with(&storage, &designers, "Victoria's Secret").await;
    assert_eq!(year_only.len(), 1);
    assert_eq!(
        year_only[0].season,
        Season {
            year: 2011,
            term: SeasonTerm::YearOnly,
        },
        "a year alone is a Season of its own"
    );

    assert_eq!(
        completed_walks(&env.settings).await,
        ["men", "women"],
        "both listings record a completed walk"
    );
}

async fn designs_with(
    storage: &Storage,
    designers: &[runway_storage::Designer],
    name: &str,
) -> Vec<runway_storage::Collection> {
    let designer = designers
        .iter()
        .find(|designer| designer.name.trim() == name)
        .unwrap_or_else(|| panic!("the crawl stores {name}"));
    storage
        .designer_collections(designer.id)
        .await
        .expect("read a Designer's Collections")
}

#[tokio::test]
async fn a_second_crawl_creates_no_duplicates_and_no_second_pending_fetch() {
    let env = fresh_env().await;
    crawl(&env.settings).await;
    age_walks(&env.settings, "7 hours").await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");
    assert_eq!(designers.len(), 15);

    let mut collection_count = 0;
    let mut image_collection_count = 0;
    for designer in &designers {
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            collection_count += 1;
            image_collection_count += storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
                .len();
        }
    }
    assert_eq!(collection_count, 21, "the second crawl adds no Collection");
    assert_eq!(image_collection_count, 23);

    assert_eq!(
        fetch_work(&env.settings).await,
        (23, 0),
        "the first crawl fetched every Image Collection, so no Fetch is pending"
    );
}

#[tokio::test]
async fn a_refresh_discovers_an_image_collection_added_to_a_later_listing_page() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // firstVIEW adds rows to old Seasons, so the new Image Collection is
    // appended to a page the first walk already knew completely, not to page
    // 0. Here that is the Women listing's second and last page. It appears
    // only after that page has been served once, so the first walk cannot see
    // it however long the test or the first round takes.
    fake.add_listing_row_after(
        "Women",
        "1",
        1,
        r#"<div class="col-sm-6"><div class="fresult"><div class="ruler"></div><div class="collecListInfo">
<h3 class="collectTitle"><a href="collection_images.php?id=9001" title="9001"><strong>Chanel</strong> - <span class="seasonX">Fall / Winter 2026</span> - <span class="gender">Women</span></a></h3>
<p class="collecInfo"><span class="nature">Ready-to-Wear</span>, <span class="type">Runway Collection</span>, <span class="place">Paris</span></p>
</div></div></div>"#,
    );
    let mut worker =
        Worker::start_with_env(&env.settings, &fake, &[("RUNWAY_REFRESH_INTERVAL", "10s")]).await;
    let first_discovered = worker.until_discovered().await;

    let storage = connect_storage(&env.settings).await;
    // Wait for the next walk, which is the Refresh after the first round.
    let second_discovered = worker.until_discovered().await;
    assert_eq!(
        second_discovered,
        first_discovered + 1,
        "the first walk does not know the new row, and the Refresh discovers it"
    );

    wait_for_new_image_collection(&storage, "9001").await;
    wait_for_collection_requests(&fake, "9001", 0).await;

    let designers = storage.designers().await.expect("read the Designers");
    assert!(
        image_collection_refs(&storage, &designers)
            .await
            .contains(&"9001".to_string()),
        "the Refresh discovers the row added since the first walk"
    );
    assert_eq!(
        fake.image_collection_requests()
            .iter()
            .filter(|request| request.contains("id=9001"))
            .count(),
        1,
        "the new Image Collection's page is fetched once"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_refresh_creates_no_duplicate_designer_collection_or_image_collection() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    let mut worker =
        Worker::start_with_env(&env.settings, &fake, &[("RUNWAY_REFRESH_INTERVAL", "10s")]).await;
    // Discovery stores the catalogue structure, so the baseline does not wait
    // for the first Fetch and download round to finish.
    worker.until_discovered().await;
    let listings_before = fake.listing_requests().len();

    let storage = connect_storage(&env.settings).await;
    let before = catalogue_structure_snapshot(&storage).await;
    let walk_before = latest_listing_walk(&env.settings).await;

    until_async(
        || async {
            fake.listing_requests().len() > listings_before
                && latest_listing_walk(&env.settings).await > walk_before
        },
        "the Refresh walks the listings again",
    )
    .await;

    assert!(
        fake.listing_requests().len() > listings_before,
        "the Refresh walks the listings again"
    );
    assert_eq!(
        catalogue_structure_snapshot(&storage).await,
        before,
        "a Refresh of unchanged listings adds no Designer, Collection or Image Collection"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_failed_fetch_is_retried_at_the_next_refresh_and_its_images_are_stored() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // The fake answers 500 for every try of the first Fetch, so it ends failed.
    fake.fail_collection("58097", 3);
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_REFRESH_INTERVAL", "10s"),
            ("RUNWAY_MAX_ATTEMPTS", "3"),
            ("RUNWAY_BACKOFF_BASE", "10ms"),
            ("RUNWAY_BACKOFF_CAP", "20ms"),
        ],
    )
    .await;
    worker.until_discovered().await;

    until_async(
        || async { failed_fetch_work(&env.settings, "58097", 3).await.is_some() },
        "the Fetch ends failed with all its attempts used",
    )
    .await;
    let failed_id = failed_fetch_work(&env.settings, "58097", 3)
        .await
        .expect("the failed Fetch is recorded");

    // The fake has recovered by now, so the Refresh's new unit succeeds.
    until_async(
        || async { later_done_fetch(&env.settings, "58097", failed_id).await },
        "the next Refresh retries the failed Fetch and stores its Images",
    )
    .await;
    assert_a_refresh_walk_precedes_the_retry(&fake, "id=58097", "failed Fetch");

    let storage = connect_storage(&env.settings).await;
    wait_for_checked(&storage, "58097").await;
    until_async(
        || async {
            image_renditions(&storage, &env.settings, "9234582")
                .await
                .len()
                == 2
        },
        "the retried Fetch's Images are stored after the fake recovers",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_refresh_discovers_and_fetches_a_new_image_collection_while_downloads_are_queued() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // One 25 s Image at a time, so the backlog outlives the interval.
    slow_backlog(&fake);
    // The new row appears only once the first walk has asked for the page.
    fake.add_listing_row_after(
        "Women",
        "1",
        1,
        r#"<div class="col-sm-6"><div class="fresult"><div class="ruler"></div><div class="collecListInfo">
<h3 class="collectTitle"><a href="collection_images.php?id=9001" title="9001"><strong>Chanel</strong> - <span class="seasonX">Fall / Winter 1989</span> - <span class="gender">Women</span></a></h3>
<p class="collecInfo"><span class="nature">Ready-to-Wear</span>, <span class="type">Runway Collection</span>, <span class="place">Paris</span></p>
</div></div></div>"#,
    );
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_REFRESH_INTERVAL", "10s"),
            ("RUNWAY_REQUEST_TIMEOUT", "1m"),
        ],
    )
    .await;

    // The first Image request means the first walk is complete and its
    // downloads are running.
    let before = fake.image_requests().len();
    wait_for_image_requests(&fake, before).await;

    // The suite's 25 s Images download one at a time, so the backlog left at
    // the deadline is still queued when the Refresh begins.
    worker.until_step("refresh").await;
    assert!(
        pending_downloads(&env.settings).await > 0,
        "Image downloads are still queued at the Refresh"
    );

    wait_for_collection_requests(&fake, "9001", 0).await;
    assert!(
        pending_downloads(&env.settings).await > 0,
        "earlier Image downloads are still queued when the new Image Collection is fetched"
    );

    let storage = connect_storage(&env.settings).await;
    wait_for_checked(&storage, "9001").await;
    assert!(
        image_collection(&storage, "9001")
            .await
            .checked_at
            .is_some(),
        "the Refresh fetched the Image Collection added since the first walk"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_failed_fetch_is_retried_at_a_refresh_while_downloads_are_queued() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    slow_backlog(&fake);
    // The fake answers 500 for every try of the first Fetch, so it ends failed.
    // 54773 is the second-oldest Season, so its retry is claimed first in the
    // next Fetch phase, before the long walk through the empty collections.
    fake.fail_collection("54773", 3);
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_REFRESH_INTERVAL", "10s"),
            ("RUNWAY_REQUEST_TIMEOUT", "1m"),
            ("RUNWAY_MAX_ATTEMPTS", "3"),
            ("RUNWAY_BACKOFF_BASE", "10ms"),
            ("RUNWAY_BACKOFF_CAP", "20ms"),
        ],
    )
    .await;

    let before = fake.image_requests().len();
    wait_for_image_requests(&fake, before).await;
    until_async(
        || async { failed_fetch_work(&env.settings, "54773", 3).await.is_some() },
        "the first Fetch ends failed with all its attempts used",
    )
    .await;
    let failed_id = failed_fetch_work(&env.settings, "54773", 3)
        .await
        .expect("the failed Fetch is recorded");

    worker.until_step("refresh").await;
    assert!(
        pending_downloads(&env.settings).await > 0,
        "Image downloads are still queued at the Refresh"
    );

    until_async(
        || async { collection_page_requests(&fake, "54773").len() > 3 },
        "the failed Fetch is requested again",
    )
    .await;
    assert!(
        pending_downloads(&env.settings).await > 0,
        "the failed Fetch is enqueued again while Image downloads are still queued"
    );
    until_async(
        || async { later_done_fetch(&env.settings, "54773", failed_id).await },
        "the retried Fetch finishes",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_stale_image_collection_is_rechecked_at_a_refresh_while_downloads_are_queued() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    slow_backlog(&fake);
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_REFRESH_INTERVAL", "10s"),
            ("RUNWAY_REQUEST_TIMEOUT", "1m"),
            ("RUNWAY_RECHECK_AGE", "1s"),
        ],
    )
    .await;

    let before = fake.image_requests().len();
    wait_for_image_requests(&fake, before).await;
    let storage = connect_storage(&env.settings).await;
    wait_for_checked(&storage, "1001").await;
    let first_checked = image_collection(&storage, "1001")
        .await
        .checked_at
        .expect("the first Fetch stored the check");
    let checked = collection_page_requests(&fake, "1001").len();

    worker.until_step("refresh").await;
    assert!(
        pending_downloads(&env.settings).await > 0,
        "Image downloads are still queued at the Refresh"
    );

    wait_for_collection_requests(&fake, "1001", checked).await;
    assert!(
        pending_downloads(&env.settings).await > 0,
        "the stale check is rechecked while Image downloads are still queued"
    );
    until_async(
        || async {
            image_collection(&storage, "1001")
                .await
                .checked_at
                .is_some_and(|checked_at| checked_at > first_checked)
        },
        "the recheck stores the new check time",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_failed_fetch_of_a_checked_image_collection_is_not_retried() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    // A failed unit can outlive the check it was waiting for, when a newer
    // unit fetched the collection first. Leave one behind for a checked
    // collection: there is nothing left for a retry to fetch.
    sqlx::query(
        "INSERT INTO image_collection_fetch_work
             (source_id, image_collection_ref, order_key, state, attempts, last_error)
         SELECT ic.source_id, ic.ref, 0, 'failed', 3, 'the fake failed'
           FROM image_collection ic WHERE ic.ref = '58096'",
    )
    .execute(&mut connection(&env.settings).await)
    .await
    .expect("record the failed Fetch");
    let requests_before = collection_page_requests(&fake, "58096").len();

    let mut worker = Worker::start_with_env(&env.settings, &fake, &[]).await;
    worker.until_step("fetch").await;

    assert_eq!(
        collection_page_requests(&fake, "58096").len(),
        requests_before,
        "an Image Collection with a check is not fetched again from a failed unit"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_failed_image_download_is_retried_at_the_next_refresh_and_stored() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // The fake answers 500 for every try of the first download, so it fails.
    fake.fail_image("9234467", 3);
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_REFRESH_INTERVAL", "10s"),
            ("RUNWAY_MAX_ATTEMPTS", "3"),
            ("RUNWAY_BACKOFF_BASE", "10ms"),
            ("RUNWAY_BACKOFF_CAP", "20ms"),
        ],
    )
    .await;
    worker.until_discovered().await;

    until_async(
        || async {
            failed_download_work(&env.settings, "9234467", 3)
                .await
                .is_some()
        },
        "the Image download ends failed with all its attempts used",
    )
    .await;
    let failed_id = failed_download_work(&env.settings, "9234467", 3)
        .await
        .expect("the failed download is recorded");

    // The fake has recovered by now, so the Refresh's new unit succeeds.
    until_async(
        || async { later_done_download(&env.settings, "9234467", failed_id).await },
        "the next Refresh retries the failed download",
    )
    .await;
    assert_a_refresh_walk_precedes_the_retry(&fake, "/files/58096/9234467-", "failed download");

    let storage = connect_storage(&env.settings).await;
    until_async(
        || async {
            image_renditions(&storage, &env.settings, "9234467")
                .await
                .len()
                == 2
        },
        "the retried download stores both Renditions after the fake recovers",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn an_image_whose_download_failed_after_storing_its_full_rendition_is_retried() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    // A download stores the full Rendition before the thumbnail, so a unit can
    // end failed with the full Rendition already stored: a thumbnail error on
    // the unit's last attempt. Leave the Image in exactly that state.
    let image_id = image_id(&env.settings, "9234467").await;
    let mut connection = connection(&env.settings).await;
    sqlx::query("DELETE FROM rendition WHERE image_id = $1 AND kind = 'thumbnail'")
        .bind(image_id)
        .execute(&mut connection)
        .await
        .expect("drop the Image's thumbnail");
    sqlx::query(
        "INSERT INTO image_download_work
             (source_id, image_ref, order_key, state, attempts, last_error)
         SELECT id, '9234467', 0, 'failed', 3, 'the thumbnail failed'
           FROM source WHERE name = 'firstview'",
    )
    .execute(&mut connection)
    .await
    .expect("record the failed download");

    // The full Rendition does not mark the Image finished: the retry enqueues a
    // new unit, which stores the thumbnail the failed one never did.
    let mut worker = Worker::start_with_env(&env.settings, &fake, &[]).await;
    worker.until_step("fetch").await;

    let storage = connect_storage(&env.settings).await;
    assert_eq!(
        image_renditions(&storage, &env.settings, "9234467")
            .await
            .len(),
        2,
        "the retried download stores the thumbnail beside the full Rendition"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_restart_before_the_interval_starts_no_walk_and_walks_once_it_passes() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    // The walk is fresh, so a restart has nothing to walk yet.
    age_walks(&env.settings, "0 seconds").await;
    let listings_before = fake.listing_requests().len();
    let mut worker =
        Worker::start_with_env(&env.settings, &fake, &[("RUNWAY_REFRESH_INTERVAL", "30s")]).await;
    // The first Discovery summary reports no walk, however long the rest of
    // the first round takes.
    let discovered = worker.until_discovered().await;
    assert_eq!(
        discovered, 0,
        "a restart before the interval has passed starts no walk"
    );
    assert_eq!(
        completed_walks(&env.settings).await,
        ["men", "women"],
        "the completed walks stay where they were"
    );

    until_async(
        || async { fake.listing_requests().len() > listings_before },
        "once the interval has passed, the listings are walked again",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_re_crawl_follows_a_merged_designer_to_the_survivor() {
    let env = fresh_env().await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");
    let merged = chanel(&designers).id;

    // Fold the crawled CHANEL into a Designer created by hand, as a Merge
    // command would. The Designer and its Source Link need one transaction:
    // the link trigger is deferred to commit.
    let mut connection = connection(&env.settings).await;
    let mut tx = sqlx::Connection::begin(&mut connection)
        .await
        .expect("start the Merge setup");
    let survivor: DesignerId =
        sqlx::query_scalar("INSERT INTO designer (name) VALUES ('CHANEL Paris') RETURNING id")
            .fetch_one(&mut *tx)
            .await
            .expect("create the survivor");
    sqlx::query(
        "INSERT INTO designer_source_link (designer_id, source_id, name)
         SELECT $1, id, 'CHANEL Paris' FROM source WHERE name = 'firstview'",
    )
    .bind(survivor)
    .execute(&mut *tx)
    .await
    .expect("link the survivor");
    sqlx::query("UPDATE designer SET merged_into_id = $1 WHERE id = $2")
        .bind(survivor)
        .bind(merged)
        .execute(&mut *tx)
        .await
        .expect("merge the crawled Designer into the survivor");
    tx.commit().await.expect("commit the Merge setup");

    age_walks(&env.settings, "7 hours").await;
    crawl(&env.settings).await;

    let designers = storage.designers().await.expect("read the Designers");
    assert_eq!(designers.len(), 15, "the Merge changed no surviving count");
    assert!(
        designers.iter().any(|designer| designer.id == survivor),
        "the survivor is read"
    );
    assert!(
        !designers.iter().any(|designer| designer.id == merged),
        "a merged Designer is not read"
    );

    let collections = storage
        .designer_collections(survivor)
        .await
        .expect("read the survivor's Collections");
    assert_eq!(
        collections.len(),
        1,
        "the re-crawl attaches the Collection to the survivor"
    );
    assert_eq!(
        storage
            .collection_image_collections(collections[0].id)
            .await
            .expect("read the survivor's Image Collections")
            .len(),
        2
    );

    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM designer")
        .fetch_one(&mut connection)
        .await
        .expect("count every Designer");
    assert_eq!(total, 16, "the re-crawl creates no Designer");
}

#[tokio::test]
async fn a_re_crawl_keeps_the_survivors_own_collection() {
    let env = fresh_env().await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");
    let merged = chanel(&designers).id;

    // Both Designers presented the same Season, Category and Gender, so a Merge
    // leaves the survivor holding a Collection of the identity Discovery is
    // about to find again.
    let mut connection = connection(&env.settings).await;
    let mut tx = sqlx::Connection::begin(&mut connection)
        .await
        .expect("start the Merge setup");
    let survivor: DesignerId =
        sqlx::query_scalar("INSERT INTO designer (name) VALUES ('CHANEL Paris') RETURNING id")
            .fetch_one(&mut *tx)
            .await
            .expect("create the survivor");
    sqlx::query(
        "INSERT INTO designer_source_link (designer_id, source_id, name)
         SELECT $1, id, 'CHANEL Paris' FROM source WHERE name = 'firstview'",
    )
    .bind(survivor)
    .execute(&mut *tx)
    .await
    .expect("link the survivor");
    let survivors_collection: CollectionId = sqlx::query_scalar(
        "INSERT INTO collection (designer_id, season_year, season_term, category, gender)
         VALUES ($1, 2027, 'spring_summer', 'ready_to_wear', 'women')
         RETURNING id",
    )
    .bind(survivor)
    .fetch_one(&mut *tx)
    .await
    .expect("give the survivor the same Collection");
    sqlx::query(
        "INSERT INTO collection_source_link (collection_id, source_id)
         SELECT $1, id FROM source WHERE name = 'firstview'",
    )
    .bind(survivors_collection)
    .execute(&mut *tx)
    .await
    .expect("link the survivor's Collection");
    sqlx::query("UPDATE designer SET merged_into_id = $1 WHERE id = $2")
        .bind(survivor)
        .bind(merged)
        .execute(&mut *tx)
        .await
        .expect("merge the crawled Designer into the survivor");
    tx.commit().await.expect("commit the Merge setup");

    age_walks(&env.settings, "7 hours").await;
    crawl(&env.settings).await;

    let collections = storage
        .designer_collections(survivor)
        .await
        .expect("read the survivor's Collections");
    assert_eq!(
        collections.len(),
        1,
        "the survivor keeps its own Collection"
    );
    assert_eq!(
        collections[0].id, survivors_collection,
        "the rows go to the survivor's own Collection, not the merged one"
    );

    let mut refs: Vec<String> = storage
        .collection_image_collections(survivors_collection)
        .await
        .expect("read the survivor's Collection's Image Collections")
        .into_iter()
        .map(|image_collection| image_collection.source_ref)
        .collect();
    refs.sort();
    assert_eq!(refs, ["58096", "58097"], "both CHANEL rows land here");

    let failed: i64 =
        sqlx::query_scalar("SELECT count(*) FROM listing_page_work WHERE state = 'failed'")
            .fetch_one(&mut connection)
            .await
            .expect("count the failed pages");
    assert_eq!(failed, 0, "no page fails: {failed}");
}

fn city(country: &str, name: &str) -> City {
    City {
        country: country.to_string(),
        name: name.to_string(),
    }
}

/// Whether the Worker logged a warning that contains the fragment.
fn warned(logs: &[String], fragment: &str) -> bool {
    logs.iter().any(|line| {
        let value: Value = serde_json::from_str(line).expect("a JSON log line");
        value.get("level").and_then(Value::as_str) == Some("WARN") && line.contains(fragment)
    })
}

async fn image_collection_refs(
    storage: &Storage,
    designers: &[runway_storage::Designer],
) -> Vec<String> {
    let mut refs = Vec::new();
    for designer in designers {
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            for image_collection in storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
            {
                refs.push(image_collection.source_ref);
            }
        }
    }
    refs.sort();
    refs
}

async fn checked_image_collections(storage: &Storage) -> usize {
    let mut checked = 0;
    for designer in storage.designers().await.expect("read the Designers") {
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            checked += storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
                .into_iter()
                .filter(|image_collection| image_collection.checked_at.is_some())
                .count();
        }
    }
    checked
}

#[tokio::test]
async fn a_crawl_gives_each_collection_the_city_of_its_place() {
    let env = fresh_env().await;
    let logs = crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");

    let chanel = designs_with(&storage, &designers, "CHANEL").await;
    assert_eq!(
        chanel[0].city,
        Some(city("France", "Paris")),
        "the s_p label gives the place's country"
    );

    let fashion_east = designs_with(&storage, &designers, "Fashion East").await;
    assert_eq!(
        fashion_east[0].city,
        Some(city("Peru", "Lima")),
        "the fallback table gives Lima its country"
    );

    let loewe = designs_with(&storage, &designers, "Loewe").await;
    assert_eq!(loewe[0].city, None, "an empty place means no City");

    let fendi = designs_with(&storage, &designers, "Fendi").await;
    assert_eq!(fendi[0].city, None, "an unknown place means no City");
    assert!(
        warned(&logs, "Atlantis"),
        "the Worker warns, naming the place: {logs:?}"
    );
}

#[tokio::test]
async fn a_bridal_row_is_a_bridal_collection_of_kind_runway() {
    let env = fresh_env().await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");

    let amarca = designs_with(&storage, &designers, "Amarca").await;
    assert_eq!(
        amarca.len(),
        2,
        "the Bridal presentation is apart from the Ready-to-Wear one"
    );
    let bridal = amarca
        .iter()
        .find(|collection| collection.category == Category::Bridal)
        .expect("nature Ready-to-Wear gives Category Bridal");
    let ready_to_wear = amarca
        .iter()
        .find(|collection| collection.category == Category::ReadyToWear)
        .expect("the Runway Collection row gives Category Ready-to-Wear");
    assert_ne!(bridal.id, ready_to_wear.id);
    for collection in [bridal, ready_to_wear] {
        assert_eq!(
            collection.season,
            Season {
                year: 2027,
                term: SeasonTerm::SpringSummer
            }
        );
        assert_eq!(collection.gender, Gender::Women);
        assert_eq!(collection.city, Some(city("Spain", "Barcelona")));
    }
    let bridal_images = storage
        .collection_image_collections(bridal.id)
        .await
        .expect("read the Bridal Collection's Image Collections");
    assert_eq!(bridal_images.len(), 1);
    assert_eq!(bridal_images[0].kind, ImageCollectionKind::Runway);

    let angel_sanchez = designs_with(&storage, &designers, "Angel Sanchez").await;
    assert_eq!(angel_sanchez.len(), 1);
    assert_eq!(
        angel_sanchez[0].category,
        Category::Bridal,
        "an empty nature gives Category Bridal too"
    );
    assert_eq!(
        angel_sanchez[0].season,
        Season {
            year: 2004,
            term: SeasonTerm::YearOnly
        }
    );
    assert_eq!(angel_sanchez[0].city, Some(city("USA", "New York")));
    let images = storage
        .collection_image_collections(angel_sanchez[0].id)
        .await
        .expect("read the Bridal Collection's Image Collections");
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].kind, ImageCollectionKind::Runway);
}

#[tokio::test]
async fn a_street_style_row_stores_nothing() {
    let env = fresh_env().await;
    crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");
    let designers = storage.designers().await.expect("read the Designers");
    assert!(
        designers
            .iter()
            .all(|designer| !designer.name.trim().eq_ignore_ascii_case("Off-White")),
        "the skipped row creates no Designer"
    );

    let refs = image_collection_refs(&storage, &designers).await;
    assert!(
        !refs.contains(&"58100".to_string()),
        "the Street Style row stores no Image Collection: {refs:?}"
    );
}

#[tokio::test]
async fn a_second_crawl_creates_no_duplicate_city_and_keeps_the_first() {
    let env = fresh_env().await;
    crawl(&env.settings).await;
    age_walks(&env.settings, "7 hours").await;
    let logs = crawl(&env.settings).await;

    let storage = Storage::connect(&env.settings)
        .await
        .expect("the storage crate connects");

    let cities: i64 = sqlx::query_scalar("SELECT count(*) FROM city")
        .fetch_one(&mut connection(&env.settings).await)
        .await
        .expect("count the Cities");
    assert_eq!(cities, 6, "the second crawl adds no City");

    let designers = storage.designers().await.expect("read the Designers");
    let prada = designs_with(&storage, &designers, "Prada").await;
    let spring_2027 = prada
        .iter()
        .find(|collection| {
            collection.season
                == Season {
                    year: 2027,
                    term: SeasonTerm::SpringSummer,
                }
        })
        .expect("Prada's Spring / Summer 2027 Collection");
    assert_eq!(
        spring_2027.city,
        Some(city("France", "Paris")),
        "page 0's City stays when page 1 gives another"
    );
    assert!(
        warned(&logs, "Milan"),
        "the later row's City is logged: {logs:?}"
    );
}

/// Everything Discovery stores, named in Source terms so two crawls can be
/// compared without their database ids.
async fn catalogue_structure_snapshot(storage: &Storage) -> Vec<String> {
    let mut lines = Vec::new();
    for designer in storage.designers().await.expect("read the Designers") {
        let name = designer.name.trim().to_string();
        lines.push(format!("designer {name}"));
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            lines.push(format!(
                "collection {name} {:?} {:?} {:?} {:?}",
                collection.season, collection.category, collection.gender, collection.city
            ));
            for image_collection in storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
            {
                lines.push(format!(
                    "image_collection {} {:?} {}",
                    image_collection.source_ref, image_collection.kind, image_collection.source_url
                ));
            }
        }
    }
    lines
}

/// Everything a crawl stores, named in Source terms so two crawls can be
/// compared without their database ids.
async fn catalogue_snapshot(storage: &Storage, settings: &Settings) -> Vec<String> {
    let mut lines = Vec::new();
    for designer in storage.designers().await.expect("read the Designers") {
        let name = designer.name.trim().to_string();
        lines.push(format!("designer {name}"));
        for collection in storage
            .designer_collections(designer.id)
            .await
            .expect("read a Designer's Collections")
        {
            lines.push(format!(
                "collection {name} {:?} {:?} {:?} {:?}",
                collection.season, collection.category, collection.gender, collection.city
            ));
            for image_collection in storage
                .collection_image_collections(collection.id)
                .await
                .expect("read a Collection's Image Collections")
            {
                lines.push(format!(
                    "image_collection {} {:?} {:?} {}",
                    image_collection.source_ref,
                    image_collection.kind,
                    image_collection.reported_count,
                    image_collection.source_url
                ));
                for image in storage
                    .image_collection_images(image_collection.id)
                    .await
                    .expect("read an Image Collection's Images")
                {
                    lines.push(format!(
                        "image {} {} {} {}",
                        image.source_ref, image.position, image.listed, image.source_url
                    ));
                    for rendition in image_renditions(storage, settings, &image.source_ref).await {
                        lines.push(format!(
                            "rendition {} {:?} {}x{} {} {} {}",
                            image.source_ref,
                            rendition.kind,
                            rendition.width,
                            rendition.height,
                            rendition.byte_size,
                            rendition.content_type,
                            hex(&rendition.sha256)
                        ));
                    }
                }
            }
        }
    }
    for key in object_keys(settings).await {
        lines.push(format!("object {key}"));
    }
    lines.sort();
    lines
}

/// Wait until the fake has served more Images than `before` already served,
/// which means the Worker is in the middle of an Image download.
async fn wait_for_image_requests(fake: &FakeFirstView, before: usize) {
    let deadline = Instant::now() + WAIT_LIMIT;
    while fake.image_requests().len() <= before {
        assert!(
            Instant::now() < deadline,
            "the Worker never requested another Image"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// How many Image downloads are still queued or running.
async fn pending_downloads(settings: &Settings) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM image_download_work
          WHERE state IN ('queued', 'running')",
    )
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("count the pending Image downloads")
}

/// Fill the oldest Image Collection with seven 25 s Images. The suite
/// downloads one at a time, so the backlog a Refresh inherits cannot drain
/// inside the next interval.
fn slow_backlog(fake: &FakeFirstView) {
    fake.set_image_collection_page("1001", &collection_page_with_images(7));
    fake.set_image_delay(Duration::from_millis(25000));
}

/// An Image Collection page with `count` Images, enough for the parser.
fn collection_page_with_images(count: usize) -> String {
    let mut page = format!(r#"<span class="info">{count} picture(s)</span>"#);
    for image in 1..=count {
        let image_ref = 7_100_000 + image;
        page.push_str(&format!(
            r#"<img src="/files/1001/thumb_{image_ref}-0.jpg">"#
        ));
    }
    page
}

/// Wait until the fake has served more requests for an Image Collection than
/// `before`, so a test can catch the Worker in a later Fetch of it.
async fn wait_for_collection_requests(fake: &FakeFirstView, reference: &str, before: usize) {
    let deadline = Instant::now() + WAIT_LIMIT;
    while collection_page_requests(fake, reference).len() <= before {
        assert!(
            Instant::now() < deadline,
            "the Worker never requested Image Collection {reference} again"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until a Refresh has stored an Image Collection. The Refresh logs its
/// step before it walks the listings again, so a read after the step can race
/// the walk's writes.
async fn wait_for_new_image_collection(storage: &Storage, reference: &str) {
    let deadline = Instant::now() + WAIT_LIMIT;
    loop {
        let designers = storage.designers().await.expect("read the Designers");
        if image_collection_refs(storage, &designers)
            .await
            .contains(&reference.to_string())
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the Refresh discovers the row added since the first walk"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Wait until the Fetch has stored its check of an Image Collection. The fake
/// logs a request before it answers it, so a request alone does not mean the
/// response has been parsed and stored.
async fn wait_for_checked(storage: &Storage, reference: &str) {
    let deadline = Instant::now() + WAIT_LIMIT;
    while image_collection(storage, reference)
        .await
        .checked_at
        .is_none()
    {
        assert!(
            Instant::now() < deadline,
            "the Fetch never stored the check of Image Collection {reference}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn connect_storage(settings: &Settings) -> Storage {
    Storage::connect(settings)
        .await
        .expect("the storage crate connects")
}

#[tokio::test]
async fn sigterm_mid_crawl_releases_work_and_a_restart_completes_the_crawl() {
    // One fake serves the reference and the interrupted crawl, so their
    // stored Source URLs are the same.
    let fake = FakeFirstView::start();
    let reference = fresh_env().await;
    crawl_with(&reference.settings, &fake).await;

    fake.set_image_delay(Duration::from_secs(8));
    let interrupted = fresh_env().await;
    let images_before = fake.image_requests().len();
    let mut worker = Worker::start_with(&interrupted.settings, &fake).await;
    worker.until_step("discovery").await;
    wait_for_image_requests(&fake, images_before).await;

    let started = Instant::now();
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    let elapsed = started.elapsed();
    assert!(
        status.success(),
        "SIGTERM mid-crawl exits 0, got {status}; stderr: {stderr}"
    );
    assert!(
        elapsed < Duration::from_secs(10),
        "SIGTERM exits within 10 seconds, took {elapsed:?}"
    );
    assert_every_line_is_json(&logs);

    let storage = connect_storage(&interrupted.settings).await;
    let source_id = storage
        .register_source("firstview")
        .await
        .expect("read the firstview Source id");
    assert_eq!(
        storage
            .running_work(source_id)
            .await
            .expect("read the running work"),
        0,
        "the Worker leaves no unit running"
    );

    fake.set_image_delay(Duration::ZERO);
    let mut restarted = Worker::start_with(&interrupted.settings, &fake).await;
    restarted.until_ready().await;
    let (status, _logs, stderr) = restarted.sigterm_and_wait().await;
    assert!(status.success(), "the restart exits 0; stderr: {stderr}");

    assert_eq!(
        catalogue_snapshot(&storage, &interrupted.settings).await,
        catalogue_snapshot(
            &connect_storage(&reference.settings).await,
            &reference.settings
        )
        .await,
        "the restart completes the crawl exactly as an uninterrupted crawl"
    );
}

#[tokio::test]
async fn sigkill_mid_crawl_resumes_the_work_after_its_lease_expires() {
    let fake = FakeFirstView::start();
    let reference = fresh_env().await;
    crawl_with(&reference.settings, &fake).await;

    fake.set_image_delay(Duration::from_secs(8));
    let crashed = fresh_env().await;
    let images_before = fake.image_requests().len();
    let mut worker = Worker::start_with_lease(&crashed.settings, &fake, Some("2s")).await;
    worker.until_step("discovery").await;
    wait_for_image_requests(&fake, images_before).await;
    let status = worker.sigkill_and_wait().await;
    assert!(!status.success(), "SIGKILL does not exit 0");

    let storage = connect_storage(&crashed.settings).await;
    let running_downloads: i64 =
        sqlx::query_scalar("SELECT count(*) FROM image_download_work WHERE state = 'running'")
            .fetch_one(&mut connection(&crashed.settings).await)
            .await
            .expect("read the running downloads");
    assert_eq!(
        running_downloads, 1,
        "the crash leaves the Image download it was running"
    );

    fake.set_image_delay(Duration::ZERO);
    let mut restarted = Worker::start_with_lease(&crashed.settings, &fake, Some("2s")).await;
    restarted.until_ready().await;
    let (status, _logs, stderr) = restarted.sigterm_and_wait().await;
    assert!(status.success(), "the restart exits 0; stderr: {stderr}");

    assert_eq!(
        catalogue_snapshot(&storage, &crashed.settings).await,
        catalogue_snapshot(
            &connect_storage(&reference.settings).await,
            &reference.settings
        )
        .await,
        "the restart completes the crawl after the lease expires, with no duplicate"
    );
}

/// ADR 0004's User-Agent: a common browser, which never names the project.
const DEFAULT_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/159.0.0.0 Safari/537.36";

/// The most requests the fake answered at once.
fn most_in_flight(served: &[Served]) -> usize {
    served
        .iter()
        .map(|request| request.in_flight)
        .max()
        .unwrap_or(0)
}

#[tokio::test]
async fn the_source_sees_at_most_the_configured_concurrency() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // Slow answers, so a concurrent pool has several requests in flight.
    fake.set_delay(Duration::from_millis(50));
    crawl_with_env(&env.settings, &fake, &[("RUNWAY_CONCURRENCY", "4")]).await;

    let served = fake.served();
    assert!(
        served.len() > 20,
        "the crawl made its requests: {}",
        served.len()
    );
    let most = most_in_flight(&served);
    assert!(
        most <= 4,
        "at most RUNWAY_CONCURRENCY requests are in flight: {most}"
    );
    assert!(
        most > 1,
        "the task pools run requests concurrently, not one at a time: {most}"
    );
}

#[tokio::test]
async fn a_pushback_pauses_the_source_halves_the_limit_and_it_climbs_back() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.set_delay(Duration::from_millis(50));
    fake.push_back_once(2);
    let mut envs = FAST_RETRIES.to_vec();
    envs.push(("RUNWAY_CONCURRENCY", "2"));
    crawl_with_env(&env.settings, &fake, &envs).await;

    let served = fake.served();
    let pushed = served
        .iter()
        .find(|request| request.status == 429)
        .expect("the fake pushed back once");
    let quiet = Duration::from_millis(1900);
    let during_pause = served
        .iter()
        .filter(|request| request.started > pushed.sent && request.started < pushed.sent + quiet)
        .count();
    assert_eq!(
        during_pause, 0,
        "no request reaches the Source for the Retry-After's 2 seconds"
    );

    let after = served
        .iter()
        .filter(|request| request.started >= pushed.sent)
        .collect::<Vec<_>>();
    assert!(
        after.len() > 20,
        "the crawl goes on after the push-back: {} requests",
        after.len()
    );
    let halved = after.iter().take(20).map(|request| request.in_flight);
    assert!(
        halved.clone().all(|in_flight| in_flight == 1),
        "in flight drops to the halved limit of 1: {:?}",
        halved.collect::<Vec<_>>()
    );
    assert!(
        after.iter().any(|request| request.in_flight == 2),
        "a run of successes grows the limit back to 2"
    );

    assert_eq!(
        completed_walks(&env.settings).await,
        ["men", "women"],
        "the crawl still completes"
    );
    assert_eq!(
        fake.image_collection_requests().len(),
        23,
        "every Image Collection was fetched"
    );
}

#[tokio::test]
async fn every_request_sends_the_configured_user_agent() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with_env(
        &env.settings,
        &fake,
        &[("RUNWAY_USER_AGENT", "SomeBrowser/2.0")],
    )
    .await;

    let agents = fake.user_agents();
    assert!(agents.len() > 20, "the crawl made its requests");
    assert!(
        agents.iter().all(|agent| agent == "SomeBrowser/2.0"),
        "every request carries RUNWAY_USER_AGENT: {agents:?}"
    );
}

#[tokio::test]
async fn the_default_user_agent_is_a_common_browser() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    crawl_with(&env.settings, &fake).await;

    let agents = fake.user_agents();
    assert!(agents.len() > 20, "the crawl made its requests");
    assert!(
        agents.iter().all(|agent| agent == DEFAULT_USER_AGENT),
        "the default User-Agent is the Chrome string: {agents:?}"
    );
}

#[tokio::test]
async fn an_invalid_concurrency_exits_non_zero_and_names_it() {
    let env = fresh_env().await;
    let output = worker_command(&env.settings)
        .env("RUNWAY_CONCURRENCY", "0")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the Worker binary starts")
        .wait_with_output()
        .await
        .expect("the Worker exits");

    assert!(
        !output.status.success(),
        "RUNWAY_CONCURRENCY=0 exits non-zero, got {}",
        output.status
    );
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("RUNWAY_CONCURRENCY"),
        "the error names RUNWAY_CONCURRENCY: {text}"
    );
}

/// One Worker instance's Heartbeat, as the Worker wrote it.
#[derive(Debug, sqlx::FromRow)]
struct HeartbeatRow {
    instance_id: String,
    state: String,
    started_at: chrono::DateTime<chrono::Utc>,
    reported_at: chrono::DateTime<chrono::Utc>,
    concurrency: i64,
    images_stored: i64,
    stored_bytes: i64,
}

async fn heartbeats(settings: &Settings) -> Result<Vec<HeartbeatRow>, sqlx::Error> {
    sqlx::query_as::<_, HeartbeatRow>(
        "SELECT instance_id::text AS instance_id, state::text AS state,
                started_at, reported_at,
                concurrency::bigint AS concurrency,
                images_stored::bigint AS images_stored,
                stored_bytes::bigint AS stored_bytes
           FROM worker_heartbeat
          ORDER BY started_at",
    )
    .fetch_all(&mut connection(settings).await)
    .await
}

/// The Heartbeat row, once the Worker has migrated the fresh database.
async fn heartbeat(settings: &Settings) -> Option<HeartbeatRow> {
    match heartbeats(settings).await {
        Ok(rows) => rows.into_iter().next_back(),
        // 42P01: the Worker has not applied the migrations yet.
        Err(sqlx::Error::Database(err)) if err.code().as_deref() == Some("42P01") => None,
        Err(err) => panic!("read the Heartbeats: {err}"),
    }
}

/// Poll until the Worker's Heartbeat reports `wanted`, or panic naming the
/// states it did report.
async fn until_heartbeat_state(settings: &Settings, wanted: &str) -> HeartbeatRow {
    let deadline = Instant::now() + WAIT_LIMIT;
    let mut seen = Vec::new();
    loop {
        if let Some(row) = heartbeat(settings).await {
            if !seen.contains(&row.state) {
                seen.push(row.state.clone());
            }
            if row.state == wanted {
                return row;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the Heartbeat never reported {wanted}; it reported {seen:?}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// The Storage Budget the Heartbeat's instance applies, if it wrote one.
async fn heartbeat_budget(settings: &Settings) -> Option<i64> {
    sqlx::query_scalar("SELECT budget::bigint FROM worker_heartbeat_budget")
        .fetch_optional(&mut connection(settings).await)
        .await
        .expect("read the Heartbeat's Storage Budget")
}

#[tokio::test]
async fn the_heartbeat_appears_and_its_figures_advance_through_the_crawl() {
    let env = fresh_env().await;
    // A delay per response keeps Discovery and Fetch long enough that a
    // Heartbeat lands in each.
    let fake = FakeFirstView::start();
    fake.set_delay(Duration::from_millis(100));
    let worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[("RUNWAY_HEARTBEAT_INTERVAL", "20ms")],
    )
    .await;

    let discovering = until_heartbeat_state(&env.settings, "discovering").await;
    assert!(
        uuid::Uuid::parse_str(&discovering.instance_id).is_ok(),
        "the Heartbeat is keyed by a uuid instance id: {}",
        discovering.instance_id
    );
    assert!(
        discovering.reported_at >= discovering.started_at,
        "a report cannot predate the start: {discovering:?}"
    );
    assert_eq!(
        discovering.concurrency, 1,
        "the Heartbeat carries the concurrency"
    );
    until_heartbeat_state(&env.settings, "fetching").await;
    let waiting = until_heartbeat_state(&env.settings, "waiting_for_refresh").await;

    assert!(
        waiting.reported_at > discovering.reported_at,
        "the reported time advances: {:?} then {:?}",
        discovering.reported_at,
        waiting.reported_at
    );
    assert!(
        waiting.images_stored > discovering.images_stored
            && waiting.stored_bytes > discovering.stored_bytes,
        "the figures advance: {:?} then {:?}",
        discovering,
        waiting
    );
    assert_eq!(
        heartbeat_budget(&env.settings).await,
        None,
        "a Worker with no Storage Budget writes no budget row"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
    assert!(
        heartbeat(&env.settings)
            .await
            .is_some_and(|row| row.state == "stopping"),
        "a clean stop writes a final stopping Heartbeat"
    );
}

#[tokio::test]
async fn the_heartbeat_holds_the_storage_budget_and_stops_when_the_worker_stops() {
    let env = fresh_env().await;
    let budget = 10_000_000_000_i64;
    let worker = Worker::start_with_options(
        &env.settings,
        fake_firstview(),
        &[("RUNWAY_HEARTBEAT_INTERVAL", "20ms")],
        None,
        Some(budget),
    )
    .await;

    until_heartbeat_state(&env.settings, "waiting_for_refresh").await;
    assert_eq!(
        heartbeat_budget(&env.settings).await,
        Some(budget),
        "the budget row holds the Storage Budget the Worker applies"
    );

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "SIGTERM exits 0; stderr: {stderr}");
    let stopping = heartbeat(&env.settings)
        .await
        .expect("the Worker left its Heartbeat row");
    assert_eq!(stopping.state, "stopping");
}

#[tokio::test]
async fn an_invalid_heartbeat_interval_exits_non_zero_and_names_it() {
    let env = fresh_env().await;
    for value in ["soon", "0s"] {
        let output = worker_command(&env.settings)
            .env("RUNWAY_HEARTBEAT_INTERVAL", value)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("the Worker binary starts")
            .wait_with_output()
            .await
            .expect("the Worker exits");

        assert!(
            !output.status.success(),
            "RUNWAY_HEARTBEAT_INTERVAL={value} exits non-zero, got {}",
            output.status
        );
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            text.contains("RUNWAY_HEARTBEAT_INTERVAL"),
            "the error names RUNWAY_HEARTBEAT_INTERVAL: {text}"
        );
    }
}

/// A password hash the `argon2id_phc` domain accepts; these tests never sign in.
const ADMIN_PASSWORD_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$c29tZWhhc2hzb21laGFzaA";

/// An Admin for the Console's pause and override rows, which name one.
async fn seed_admin(settings: &Settings) -> i64 {
    sqlx::query_scalar(
        "INSERT INTO admin (login, password_hash) VALUES ('tester', $1::text)
         ON CONFLICT (login) DO UPDATE SET login = EXCLUDED.login
         RETURNING id",
    )
    .bind(ADMIN_PASSWORD_HASH)
    .fetch_one(&mut connection(settings).await)
    .await
    .expect("seed an Admin")
}

/// Pause the firstview Source's crawl, as the Admin Console's INSERT does.
async fn pause_source(settings: &Settings) -> i16 {
    let admin = seed_admin(settings).await;
    let source_id = sqlx::query_scalar("SELECT id FROM source WHERE name = 'firstview'")
        .fetch_one(&mut connection(settings).await)
        .await
        .expect("read the firstview Source");
    sqlx::query(
        "INSERT INTO source_pause (source_id, paused_by) VALUES ($1, $2)
         ON CONFLICT (source_id) DO NOTHING",
    )
    .bind(source_id)
    .bind(admin)
    .execute(&mut connection(settings).await)
    .await
    .expect("pause the Source");
    source_id
}

/// Resume the firstview Source's crawl, as the Console's DELETE does.
async fn resume_source(settings: &Settings) {
    sqlx::query("DELETE FROM source_pause")
        .execute(&mut connection(settings).await)
        .await
        .expect("resume the Source");
}

/// Set the catalogue-wide Storage Budget override on `connection`, as the
/// Console's upsert does.
async fn upsert_budget_override(connection: &mut sqlx::PgConnection, admin: i64, budget: i64) {
    sqlx::query(
        "INSERT INTO storage_budget_override (budget, set_by)
         VALUES ($1::bigint::byte_budget, $2)
         ON CONFLICT ((true)) DO UPDATE
            SET budget = EXCLUDED.budget,
                set_by = EXCLUDED.set_by,
                set_at = EXCLUDED.set_at",
    )
    .bind(budget)
    .bind(admin)
    .execute(connection)
    .await
    .expect("set the Storage Budget override");
}

/// Set the catalogue-wide Storage Budget override, as the Console's upsert does.
async fn set_budget_override(settings: &Settings, budget: i64) {
    let admin = seed_admin(settings).await;
    upsert_budget_override(&mut connection(settings).await, admin, budget).await;
}

/// Clear the override, after which RUNWAY_STORAGE_BUDGET applies again.
async fn clear_budget_override(settings: &Settings) {
    sqlx::query("DELETE FROM storage_budget_override")
        .execute(&mut connection(settings).await)
        .await
        .expect("clear the Storage Budget override");
}

/// Poll until `condition` holds, or panic naming what never happened.
async fn until_async<F, Fut>(mut condition: F, what: &str)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let deadline = Instant::now() + WAIT_LIMIT;
    while !condition().await {
        assert!(Instant::now() < deadline, "timed out waiting until {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn a_source_pause_stops_new_work_and_deleting_it_resumes_the_crawl() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // Slow downloads, so the pause lands in the middle of the crawl.
    fake.set_image_delay(Duration::from_millis(100));
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[("RUNWAY_HEARTBEAT_INTERVAL", "50ms")],
    )
    .await;
    worker.until_discovered().await;
    let fake_ref = &fake;
    until_async(
        || async { !fake_ref.image_requests().is_empty() },
        "the crawl starts downloading",
    )
    .await;

    pause_source(&env.settings).await;
    until_heartbeat_state(&env.settings, "paused").await;
    // A pause lets claimed work finish; wait until no claimed unit is still
    // running and the fake has seen no new request, so a slow claim or request
    // cannot arrive after the snapshot.
    let deadline = Instant::now() + WAIT_LIMIT;
    let requests = loop {
        let requests = fake.requests().len();
        tokio::time::sleep(Duration::from_millis(200)).await;
        if running_work(&env.settings).await == 0 && fake.requests().len() == requests {
            break requests;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting until the paused Source finishes claimed work"
        );
    };
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        fake.requests().len(),
        requests,
        "a paused Source claims no new listing page, Fetch or download"
    );

    resume_source(&env.settings).await;
    until_async(
        || async { download_states(&env.settings).await == (7, 0) },
        "deleting the pause finishes the crawl",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the Worker exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_worker_started_on_a_paused_source_claims_nothing_until_the_pause_is_deleted() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    // The Worker registers the Source; do it first so the pause can name it,
    // which needs the migrations applied.
    apply_migrations(&env.settings, None).await;
    let storage = connect_storage(&env.settings).await;
    storage
        .register_source("firstview")
        .await
        .expect("register the firstview Source");
    pause_source(&env.settings).await;

    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[("RUNWAY_HEARTBEAT_INTERVAL", "50ms")],
    )
    .await;
    until_heartbeat_state(&env.settings, "paused").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        fake.requests().is_empty(),
        "a paused Source is not contacted: {:?}",
        fake.requests()
    );

    resume_source(&env.settings).await;
    let discovered = worker.until_discovered().await;
    assert!(discovered > 0, "the resumed crawl walks the listings");

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the Worker exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn an_admin_budget_override_below_the_stored_bytes_stops_downloads_until_it_is_raised() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.set_image_delay(Duration::from_millis(100));
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[("RUNWAY_HEARTBEAT_INTERVAL", "50ms")],
    )
    .await;
    worker.until_discovered().await;
    let fake_ref = &fake;
    until_async(
        || async { !fake_ref.image_requests().is_empty() },
        "the crawl starts downloading",
    )
    .await;
    let storage = connect_storage(&env.settings).await;
    let storage_ref = &storage;
    until_async(
        || async {
            storage_ref
                .stored_bytes()
                .await
                .is_ok_and(|bytes| bytes > 0)
        },
        "the crawl stores bytes",
    )
    .await;

    let stored = storage.stored_bytes().await.expect("read the bytes stored");
    let budget = stored / 2;
    set_budget_override(&env.settings, budget).await;

    until_heartbeat_state(&env.settings, "at_storage_budget").await;
    assert_eq!(
        heartbeat_budget(&env.settings).await,
        Some(budget),
        "the Heartbeat holds the effective budget, the override"
    );
    let requests = fake.image_requests().len();
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        fake.image_requests().len(),
        requests,
        "no new download starts at the budget"
    );
    let (_, pending) = download_states(&env.settings).await;
    assert!(pending > 0, "the downloads stay queued");

    // Raising the override resumes the downloads without a restart.
    set_budget_override(&env.settings, stored + 10_000_000_000).await;
    until_async(
        || async { download_states(&env.settings).await == (7, 0) },
        "raising the budget resumes the downloads",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the Worker exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn clearing_the_budget_override_brings_back_the_environment_budget() {
    let env = fresh_env().await;
    let fake = FakeFirstView::start();
    fake.set_image_delay(Duration::from_millis(100));
    let env_budget = 10_000_000_000_i64;
    let mut worker = Worker::start_with_options(
        &env.settings,
        &fake,
        &[("RUNWAY_HEARTBEAT_INTERVAL", "50ms")],
        None,
        Some(env_budget),
    )
    .await;
    worker.until_discovered().await;
    let fake_ref = &fake;
    until_async(
        || async { !fake_ref.image_requests().is_empty() },
        "the crawl starts downloading",
    )
    .await;
    let storage = connect_storage(&env.settings).await;
    let storage_ref = &storage;
    until_async(
        || async {
            storage_ref
                .stored_bytes()
                .await
                .is_ok_and(|bytes| bytes > 0)
        },
        "the crawl stores bytes",
    )
    .await;

    let stored = storage.stored_bytes().await.expect("read the bytes stored");
    let override_budget = stored / 2;
    set_budget_override(&env.settings, override_budget).await;
    until_heartbeat_state(&env.settings, "at_storage_budget").await;
    assert_eq!(
        heartbeat_budget(&env.settings).await,
        Some(override_budget),
        "the override overrules the environment"
    );

    clear_budget_override(&env.settings).await;
    until_async(
        || async { heartbeat_budget(&env.settings).await == Some(env_budget) },
        "the Heartbeat budget returns to RUNWAY_STORAGE_BUDGET",
    )
    .await;
    until_async(
        || async { download_states(&env.settings).await == (7, 0) },
        "the crawl finishes below the environment's budget",
    )
    .await;

    let (status, _logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the Worker exits 0; stderr: {stderr}");
}

#[tokio::test]
async fn a_budget_raised_while_a_fetch_is_in_backoff_resumes_downloads_before_the_refresh() {
    let env = fresh_env().await;
    apply_migrations(&env.settings, None).await;
    // A budget no stored byte fits blocks every download from the start, so the
    // first phase's downloads wait only on the raise below.
    set_budget_override(&env.settings, 0).await;
    let fake = FakeFirstView::start();
    fake.set_image_delay(Duration::from_millis(50));
    // 58097 keeps answering 500, so its Fetch is in backoff when the budget
    // changes and the fetch phase outlives the change.
    fake.fail_collection("58097", usize::MAX);
    let mut worker = Worker::start_with_env(
        &env.settings,
        &fake,
        &[
            ("RUNWAY_HEARTBEAT_INTERVAL", "50ms"),
            // Generous headroom under load for the resume before the Refresh;
            // the test proves the order by the log, not the clock.
            ("RUNWAY_REFRESH_INTERVAL", "180s"),
            // Each failed try queues the Fetch behind up to a second of
            // backoff, and enough tries let the test catch one in backoff
            // before the Fetch exhausts its tries; the phase deadline still
            // caps the retries at the Refresh interval (180 s).
            ("RUNWAY_MAX_ATTEMPTS", "9"),
            ("RUNWAY_BACKOFF_BASE", "1s"),
            ("RUNWAY_BACKOFF_CAP", "1s"),
        ],
    )
    .await;
    worker.until_discovered().await;
    until_async(
        || async { pending_downloads(&env.settings).await > 0 },
        "the blocked crawl queues downloads",
    )
    .await;
    // Raised and checked in one transaction on an open connection: the
    // transaction time is fixed, and locking the Fetch row keeps the Worker
    // from claiming it between the raise and the assertion.
    let admin = seed_admin(&env.settings).await;
    let mut raise_connection = connection(&env.settings).await;
    let raise_deadline = Instant::now() + WAIT_LIMIT;
    let (state, in_backoff): (String, bool) = loop {
        let mut tx = sqlx::Connection::begin(&mut raise_connection)
            .await
            .expect("begin the budget raise transaction");
        let ready: Option<bool> = sqlx::query_scalar(
            "SELECT state = 'queued' AND last_error IS NOT NULL
                    AND not_before > now() + interval '300 milliseconds'
               FROM image_collection_fetch_work
              WHERE image_collection_ref = '58097'
              ORDER BY id DESC LIMIT 1
              FOR UPDATE",
        )
        .fetch_optional(&mut *tx)
        .await
        .expect("read whether the Fetch is queued in backoff");
        if ready == Some(true) {
            upsert_budget_override(&mut tx, admin, 10_000_000_000).await;
            let checked: (String, bool) = sqlx::query_as(
                "SELECT state::text, not_before > now()
                   FROM image_collection_fetch_work
                  WHERE image_collection_ref = '58097'
                  ORDER BY id DESC LIMIT 1",
            )
            .fetch_one(&mut *tx)
            .await
            .expect("read the Fetch's state after raising the budget");
            tx.commit().await.expect("commit the budget raise");
            break checked;
        }
        tx.rollback().await.expect("release the Fetch row");
        assert!(
            Instant::now() < raise_deadline,
            "timed out waiting until the Fetch is queued in backoff with time to raise the budget"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        state, "queued",
        "the Fetch is still queued for another try when the budget is raised"
    );
    assert!(
        in_backoff,
        "the Fetch is still in backoff when the budget is raised"
    );
    until_async(
        || async {
            let (done, pending) = download_states(&env.settings).await;
            done > 0 && pending == 0
        },
        "raising the budget resumes the downloads",
    )
    .await;

    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the Worker exits 0; stderr: {stderr}");
    assert!(
        !logs
            .iter()
            .any(|line| json_step(line).as_deref() == Some("refresh")),
        "the downloads resumed before the Refresh: {logs:?}"
    );
}

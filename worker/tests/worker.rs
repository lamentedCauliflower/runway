//! The Worker's seam: the real binary against Postgres 18 and RustFS in
//! containers, driven by its environment, asserted through the storage crate
//! and S3.

use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use aws_sdk_s3::Client as S3;
use aws_sdk_s3::config::{Credentials, Region};
use runway_storage::{
    Category, City, Gender, ImageCollectionKind, Season, SeasonTerm, Settings, Storage,
};
use serde_json::Value;
use testcontainers::core::IntoContainerPort;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::OnceCell;

const PASSWORD: &str = "runway";
const ACCESS_KEY: &str = "runway";
const SECRET_KEY: &str = "runway-secret";

/// One Postgres and one RustFS per test binary, as the ticket asks.
struct Containers {
    _postgres: ContainerAsync<GenericImage>,
    _rustfs: ContainerAsync<GenericImage>,
    pg_port: u16,
    s3_endpoint: String,
}

static CONTAINERS: OnceCell<Containers> = OnceCell::const_new();
static FAKE_FIRSTVIEW: std::sync::OnceLock<FakeFirstView> = std::sync::OnceLock::new();

/// A tiny HTTP server on loopback serving trimmed, saved firstVIEW pages.
/// Tests never contact the real firstVIEW. It runs on its own thread and
/// runtime, because a `#[tokio::test]` runtime dies with its test and other
/// tests' workers still need pages.
struct FakeFirstView {
    base_url: String,
}

impl FakeFirstView {
    fn base_url(&self) -> &str {
        &self.base_url
    }
}

fn fake_firstview() -> &'static FakeFirstView {
    FAKE_FIRSTVIEW.get_or_init(|| {
        let (addresses, address) = std::sync::mpsc::channel();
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
                        let (status, reason, body) = route_firstview(target);
                        let response = format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=UTF-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                    });
                }
            });
        });
        let address = address.recv().expect("the fake firstVIEW starts");
        FakeFirstView {
            base_url: format!("http://{address}"),
        }
    })
}

fn route_firstview(target: &str) -> (u16, &'static str, &'static str) {
    let query = target.split_once('?').map(|(_, query)| query).unwrap_or("");
    let parameter = |name: &str| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
    };
    match (parameter("s_g"), parameter("page").unwrap_or("0")) {
        (Some("Women"), "0") => (200, "OK", include_str!("fixtures/firstview/women-0.html")),
        (Some("Women"), "1") => (200, "OK", include_str!("fixtures/firstview/women-1.html")),
        (Some("Men"), "0") => (200, "OK", include_str!("fixtures/firstview/men-0.html")),
        _ => (404, "Not Found", ""),
    }
}

async fn containers() -> &'static Containers {
    CONTAINERS
        .get_or_init(|| async {
            let postgres = GenericImage::new("docker.io/library/postgres", "18")
                .with_exposed_port(5432.tcp())
                .with_env_var("POSTGRES_USER", PASSWORD)
                .with_env_var("POSTGRES_PASSWORD", PASSWORD)
                .with_env_var("POSTGRES_DB", "runway")
                .with_startup_timeout(Duration::from_secs(300))
                .start()
                .await
                .expect("postgres:18 starts");
            let pg_port = postgres
                .get_host_port_ipv4(5432)
                .await
                .expect("the Postgres port");
            wait_for_tcp(pg_port).await;

            let rustfs = GenericImage::new("docker.io/rustfs/rustfs", "1.0.7")
                .with_exposed_port(9000.tcp())
                .with_env_var("RUSTFS_ACCESS_KEY", ACCESS_KEY)
                .with_env_var("RUSTFS_SECRET_KEY", SECRET_KEY)
                .with_startup_timeout(Duration::from_secs(300))
                .start()
                .await
                .expect("rustfs/rustfs:1.0.7 starts");
            let s3_port = rustfs
                .get_host_port_ipv4(9000)
                .await
                .expect("the RustFS port");
            wait_for_health(s3_port).await;

            Containers {
                pg_port,
                s3_endpoint: format!("http://127.0.0.1:{s3_port}"),
                _postgres: postgres,
                _rustfs: rustfs,
            }
        })
        .await
}

/// The image's first start runs a temporary server that listens on the Unix
/// socket only, so a TCP connection means the real one is up.
async fn wait_for_tcp(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "nothing listens on 127.0.0.1:{port}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn wait_for_health(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)).await {
            let request = "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n";
            let mut response = String::new();
            if stream.write_all(request.as_bytes()).await.is_ok()
                && stream.read_to_string(&mut response).await.is_ok()
                && response.starts_with("HTTP/1.1 200")
            {
                return;
            }
        }
        assert!(
            Instant::now() < deadline,
            "RustFS never answered /health on 127.0.0.1:{port}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// A fresh database and a fresh bucket for one test.
struct TestEnv {
    settings: Settings,
}

async fn fresh_env() -> TestEnv {
    let containers = containers().await;
    let id = unique();
    let database = format!("runway_test_{id}");

    let mut admin = admin_connection(containers.pg_port).await;
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .execute(&mut admin)
        .await
        .expect("create a fresh database");

    TestEnv {
        settings: Settings {
            database_url: format!(
                "postgres://{PASSWORD}:{PASSWORD}@127.0.0.1:{}/{database}",
                containers.pg_port
            ),
            s3_endpoint: containers.s3_endpoint.clone(),
            s3_region: "us-east-1".to_string(),
            s3_bucket: format!("runway-test-{id}"),
            s3_access_key_id: ACCESS_KEY.to_string(),
            s3_secret_access_key: SECRET_KEY.to_string(),
        },
    }
}

fn unique() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed) + 1
}

/// The image's temporary first-start server can reset a fresh TCP connection,
/// so a query that succeeds is what says the real server is up.
async fn admin_connection(pg_port: u16) -> sqlx::PgConnection {
    let url = format!("postgres://{PASSWORD}:{PASSWORD}@127.0.0.1:{pg_port}/runway");
    let deadline = Instant::now() + Duration::from_secs(120);
    loop {
        if let Ok(mut connection) = <sqlx::PgConnection as sqlx::Connection>::connect(&url).await
            && sqlx::query("SELECT 1")
                .execute(&mut connection)
                .await
                .is_ok()
        {
            return connection;
        }
        assert!(
            Instant::now() < deadline,
            "Postgres on 127.0.0.1:{pg_port} never answered"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn worker_command(settings: &Settings) -> Command {
    let fake = fake_firstview();
    let mut command = Command::new(env!("CARGO_BIN_EXE_runway-worker"));
    command
        .env("DATABASE_URL", &settings.database_url)
        .env("RUNWAY_S3_ENDPOINT", &settings.s3_endpoint)
        .env("RUNWAY_S3_REGION", &settings.s3_region)
        .env("RUNWAY_S3_BUCKET", &settings.s3_bucket)
        .env("RUNWAY_S3_ACCESS_KEY_ID", &settings.s3_access_key_id)
        .env(
            "RUNWAY_S3_SECRET_ACCESS_KEY",
            &settings.s3_secret_access_key,
        )
        .env("RUNWAY_FIRSTVIEW_BASE_URL", fake.base_url())
        .env("RUST_LOG", "info");
    command
}

struct Worker {
    child: Child,
    stdout: tokio::io::Lines<BufReader<ChildStdout>>,
    logs: Vec<String>,
    stderr: tokio::task::JoinHandle<String>,
}

impl Worker {
    async fn start(settings: &Settings) -> Self {
        let mut child = worker_command(settings)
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
        match tokio::time::timeout(Duration::from_secs(120), self.stdout.next_line()).await {
            Ok(Ok(line)) => line,
            Ok(Err(err)) => panic!("reading the Worker's stdout: {err}"),
            Err(_) => panic!("the Worker wrote no log line for 120 seconds"),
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
        &settings.s3_secret_access_key,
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

#[tokio::test]
async fn fresh_worker_migrates_creates_the_bucket_and_registers_firstview() {
    let env = fresh_env().await;
    let mut worker = Worker::start(&env.settings).await;
    worker.until_ready().await;

    assert_eq!(
        migrated_versions(&env.settings).await,
        (1..=7).collect::<Vec<i64>>(),
        "the Worker applies migrations 0001 to 0007"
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

/// Run one full crawl: the Worker walks both listings, then waits for SIGTERM.
/// Returns the JSON log lines, for the warnings Discovery logs.
async fn crawl(settings: &Settings) -> Vec<String> {
    let mut worker = Worker::start(settings).await;
    worker.until_step("discovery").await;
    let (status, logs, stderr) = worker.sigterm_and_wait().await;
    assert!(status.success(), "the crawl exits 0; stderr: {stderr}");
    logs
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

fn chanel(designers: &[runway_storage::Designer]) -> &runway_storage::Designer {
    designers
        .iter()
        .find(|designer| designer.name.trim().eq_ignore_ascii_case("chanel"))
        .expect("the two CHANEL spellings give one Designer")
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
        assert_eq!(found.reported_count, None, "nothing checked it yet");
        assert_eq!(found.checked_at, None);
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
            "2046", "2063", "3001", "3421", "4102", "54773", "57818", "57819", "57861", "57865",
            "57879", "57934", "58096", "58097", "58101", "58102", "58103", "58104", "58105",
            "58106",
        ],
        "every listing row but the Street Style one, both pages of Women and the Men page"
    );
    assert_eq!(collection_count, 18);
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
    assert_eq!(collection_count, 18, "the second crawl adds no Collection");
    assert_eq!(image_collection_count, 20);

    assert_eq!(
        fetch_work(&env.settings).await,
        (20, 20),
        "one pending Fetch per Image Collection, never a second"
    );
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
    let survivor: i64 =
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
    let survivor: i64 =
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
    let survivors_collection: i64 = sqlx::query_scalar(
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

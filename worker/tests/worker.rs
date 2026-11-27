//! The Worker's seam: the real binary against Postgres 18 and RustFS in
//! containers, driven by its environment, asserted through the storage crate
//! and S3.

use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use aws_sdk_s3::Client as S3;
use aws_sdk_s3::config::{Credentials, Region};
use runway_storage::{Settings, Storage};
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
        loop {
            match self.next_line().await {
                Some(line) => {
                    let ready = json_step(&line) == Some("ready".to_string());
                    self.logs.push(line);
                    if ready {
                        return;
                    }
                }
                None => panic!("the Worker exited before it was ready"),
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

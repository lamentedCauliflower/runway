//! The Benchmark: seed a synthetic catalogue, measure every Catalogue API
//! endpoint through `runway-api`, and write a report.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow, bail};
use aws_sdk_s3::config::{Credentials, Region};
use aws_sdk_s3::primitives::ByteStream;
use chrono::Utc;
use clap::Parser;
use reqwest::Client;
use reqwest::header;
use runway_storage::{Settings, Storage};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::process::{Child, Command};

mod cpu;

/// The canonical catalogue size at `--scale 1`.
const FULL_DESIGNERS: i64 = 8700;
const FULL_COLLECTIONS: i64 = 34_800;
const FULL_IMAGE_COLLECTIONS: i64 = 56_000;
const FULL_IMAGES: i64 = 8_000_000;

/// How many warm-up requests each variant gets before measuring.
const WARMUP_REQUESTS: u64 = 10;
/// How many timed requests each variant gets.
const MEASURED_REQUESTS: u64 = 200;
/// How many clock reads the clock-read cost loop times.
const CLOCK_READ_LOOP: u64 = 1_000_000;
/// How many Postgres statements the report ranks by total execution time.
const TOP_STATEMENTS_LIMIT: i64 = 10;
/// How many cursor steps a deep page is in.
const DEEP_PAGE_DEPTH: u32 = 10;
/// A deep page's tiny page size keeps it deep enough even at smoke scale.
const DEEP_PAGE_SIZE: i64 = 1;
/// The number of ids in a full `/v1/images/batch` request.
const BATCH_SIZE: usize = 100;
/// The number of seeded Cities.
const CITY_COUNT: i64 = 54;
/// The tiny smoke scale still needs enough Designers for a deep page.
const MIN_DESIGNERS: i64 = 12;

/// The Request Budget: p95 CPU Time and p95 Database Time per variant.
const CPU_BUDGET_MS: f64 = 1.0;
const DB_BUDGET_MS: f64 = 10.0;

/// The catalogue size and seed a fresh run uses without flags.
const DEFAULT_SEED: i64 = 2026;
const DEFAULT_SCALE: f64 = 0.25;

/// What `bench` does, from the command line.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "bench",
    about = "Seed a catalogue, measure every Catalogue API endpoint and write a report"
)]
pub struct Args {
    /// The catalogue seed; the same seed and scale produce the same catalogue.
    #[arg(long)]
    pub seed: Option<i64>,
    /// The fraction of firstVIEW's catalogue size to seed (1 is about 8M Images).
    #[arg(long)]
    pub scale: Option<f64>,
    /// Where to write the Markdown report (default: `docs/benchmark/<date>-catalogue-api.md`).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Write the report to a temporary path and omit the Request Budget verdict.
    #[arg(long)]
    pub smoke: bool,
    /// A git revision to build and measure beside the working tree on the same seeded catalogue.
    #[arg(long, value_name = "REV")]
    pub baseline: Option<String>,
    /// Keep the seeded database and bucket instead of dropping them.
    #[arg(long, conflicts_with = "reuse")]
    pub keep: bool,
    /// Measure a database kept by `--keep`, applying this commit's migrations.
    #[arg(long, value_name = "DATABASE")]
    pub reuse: Option<String>,
}

/// The row counts the seed creates, derived from the scale alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Counts {
    designers: i64,
    collections: i64,
    image_collections: i64,
    images: i64,
}

impl Counts {
    fn for_scale(scale: f64) -> Result<Self> {
        if !scale.is_finite() || scale <= 0.0 {
            bail!("--scale must be a positive finite number: {scale}");
        }
        Ok(Self {
            designers: scaled(FULL_DESIGNERS, scale).max(MIN_DESIGNERS),
            collections: scaled(FULL_COLLECTIONS, scale),
            image_collections: scaled(FULL_IMAGE_COLLECTIONS, scale),
            images: scaled(FULL_IMAGES, scale),
        })
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "row counts are far below f64's exact integer range and the product is rounded to a whole count"
)]
fn scaled(base: i64, scale: f64) -> i64 {
    ((base as f64 * scale).round() as i64).max(1)
}

/// The per-Designer and per-Image-Collection row counts: derived from the seed
/// and scale, summing to `Counts`, and shaped like firstVIEW's.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Shape {
    /// Image Collections of each Designer, indexed by `id - 1`.
    designer_image_collections: Vec<i64>,
    /// Collections of each Designer, indexed by `id - 1`.
    designer_collections: Vec<i64>,
    /// Images of each Image Collection, indexed by `id - 1`.
    image_collection_images: Vec<i64>,
}

impl Shape {
    fn new(seed: i64, args_scale: f64, counts: Counts) -> Result<Self> {
        let designers = usize::try_from(counts.designers).context("designer count fits usize")?;
        let image_collections = usize::try_from(counts.image_collections)
            .context("Image Collection count fits usize")?;

        let mut designer_image_collections = vec![1_i64; designers];
        if designers > 0 {
            let chanel = scaled(285, args_scale);
            let chanel = chanel.min(counts.image_collections - (counts.designers - 1));
            designer_image_collections[0] = chanel;
            if designers > 1 {
                let weights: Vec<i64> = (1..designers)
                    .map(|index| designer_weight(seed, index + 1))
                    .collect();
                let extra = counts.image_collections - counts.designers - (chanel - 1);
                let allocated = allocate_proportional(seed, "designer-images", &weights, extra);
                for (index, extra) in allocated.into_iter().enumerate() {
                    designer_image_collections[index + 1] = 1 + extra;
                }
            }
        }

        let collection_extra = counts.collections - counts.designers;
        let collection_weights: Vec<i64> = designer_image_collections
            .iter()
            .map(|&count| (count - 1).max(0))
            .collect();
        let allocated = allocate_proportional(
            seed,
            "designer-collections",
            &collection_weights,
            collection_extra,
        );
        let designer_collections: Vec<i64> = allocated.into_iter().map(|extra| 1 + extra).collect();

        let image_collection_images = image_counts(seed, counts.images, image_collections)?;

        debug_assert_eq!(
            designer_image_collections.iter().sum::<i64>(),
            counts.image_collections
        );
        debug_assert_eq!(designer_collections.iter().sum::<i64>(), counts.collections);
        debug_assert_eq!(image_collection_images.iter().sum::<i64>(), counts.images);
        for (ic, &collections) in designer_image_collections.iter().zip(&designer_collections) {
            debug_assert!((1..=*ic).contains(&collections));
        }
        Ok(Self {
            designer_image_collections,
            designer_collections,
            image_collection_images,
        })
    }
}

fn digest(seed: i64, domain: &str, row: i64) -> [u8; 32] {
    let hash = Sha256::digest(format!("{seed}:{domain}:{row}").as_bytes());
    let mut bytes = [0_u8; 32];
    bytes.copy_from_slice(&hash);
    bytes
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a 53-bit integer is represented exactly by f64"
)]
fn unit(seed: i64, domain: &str, row: i64) -> f64 {
    let bytes = digest(seed, domain, row);
    let mut head = [0_u8; 8];
    head.copy_from_slice(&bytes[..8]);
    let value = u64::from_be_bytes(head) >> 11;
    value as f64 / (1_u64 << 53) as f64
}

fn digest_tie(seed: i64, domain: &str, index: usize) -> u64 {
    let row = i64::try_from(index).expect("an index fits in i64");
    let bytes = digest(seed, domain, row);
    let mut head = [0_u8; 8];
    head.copy_from_slice(&bytes[..8]);
    u64::from_be_bytes(head)
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    reason = "Designer ids and weights are small positive numbers"
)]
fn designer_weight(seed: i64, designer_id: usize) -> i64 {
    let base = 1.0 + 284.0 / (designer_id as f64).powf(0.515);
    let variation = 0.75 + 0.5 * unit(seed, "designer-weight", designer_id as i64);
    ((base * variation * 1000.0).round() as i64).max(1)
}

/// Split `extra` whole rows over `weights` by proportional allocation, giving
/// the remainders to the largest fractional parts (ties broken by hash).
fn allocate_proportional(seed: i64, domain: &str, weights: &[i64], extra: i64) -> Vec<i64> {
    let mut allocated = vec![0_i64; weights.len()];
    if weights.is_empty() || extra <= 0 {
        return allocated;
    }
    let total_weight: i128 = weights.iter().map(|&weight| i128::from(weight)).sum();
    if total_weight <= 0 {
        return allocated;
    }
    let extra = i128::from(extra);
    let mut remainders = Vec::with_capacity(weights.len());
    let mut used = 0_i128;
    for (index, &weight) in weights.iter().enumerate() {
        let numerator = extra * i128::from(weight);
        let base = numerator / total_weight;
        let remainder = numerator % total_weight;
        allocated[index] = i64::try_from(base).expect("the share fits in i64");
        used += base;
        remainders.push((remainder, index));
    }
    let mut order: Vec<usize> = (0..weights.len()).collect();
    order.sort_by(|&left, &right| {
        remainders[right]
            .0
            .cmp(&remainders[left].0)
            .then_with(|| digest_tie(seed, domain, left).cmp(&digest_tie(seed, domain, right)))
    });
    let leftover = usize::try_from(extra - used).expect("the leftover is non-negative");
    for &index in order.iter().take(leftover) {
        allocated[index] += 1;
    }
    allocated
}

/// 20 to about 400 Images per Image Collection, skewed low (mean about 143),
/// adjusted to sum exactly to `total`.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "Image and Image Collection counts are small positive numbers"
)]
fn image_counts(seed: i64, total: i64, image_collections: usize) -> Result<Vec<i64>> {
    if image_collections == 0 {
        bail!("the catalogue needs at least one Image Collection");
    }
    let n = i64::try_from(image_collections).context("Image Collection count fits i64")?;
    let min = if total >= 20 * n {
        20
    } else {
        (total / n).max(1)
    };
    let mean = total as f64 / n as f64;
    let spread = ((mean - min as f64) * 3.0).max(0.0);
    let mut counts = Vec::with_capacity(image_collections);
    for index in 0..image_collections {
        let row = i64::try_from(index + 1).context("Image Collection index fits i64")?;
        let u = unit(seed, "image-count", row);
        let count = min + (spread * u * u).floor() as i64;
        counts.push(count.clamp(min, 400_i64.max(min)));
    }
    let mut difference = total - counts.iter().sum::<i64>();
    let start = usize::try_from(
        digest_tie(seed, "image-count-adjust", 0) % u64::try_from(n).expect("n is positive"),
    )
    .expect("the start index fits usize");
    let mut offset = 0_usize;
    let max = 400_i64.max(min);
    while difference != 0 {
        let index = (start + offset) % image_collections;
        if difference > 0 && counts[index] < max {
            counts[index] += 1;
            difference -= 1;
        } else if difference < 0 && counts[index] > min {
            counts[index] -= 1;
            difference += 1;
        }
        offset += 1;
        if offset > image_collections.saturating_mul(1000) {
            bail!("could not adjust Image counts to sum to {total}");
        }
    }
    Ok(counts)
}

/// Postgres and `RustFS` as devenv exports them.
struct Services {
    pg_host: String,
    pg_port: u16,
    pgdata: String,
    s3_endpoint: String,
    access_key: String,
    secret_key: SecretString,
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Services")
            .field("pg_host", &self.pg_host)
            .field("pg_port", &self.pg_port)
            .field("pgdata", &self.pgdata)
            .field("s3_endpoint", &self.s3_endpoint)
            .field("access_key", &self.access_key)
            .field("secret_key", &"[REDACTED]")
            .finish()
    }
}

impl Services {
    fn from_env() -> Result<Self> {
        Ok(Self {
            pg_host: env("PGHOST")?,
            pg_port: env("PGPORT")?
                .parse()
                .context("PGPORT is not a port number")?,
            pgdata: env("PGDATA")?,
            s3_endpoint: format!("http://{}", env("RUSTFS_ADDRESS")?),
            access_key: env("RUSTFS_ACCESS_KEY")?,
            secret_key: env("RUSTFS_SECRET_KEY")?.into(),
        })
    }

    fn s3_client(&self) -> aws_sdk_s3::Client {
        let credentials = Credentials::new(
            &self.access_key,
            self.secret_key.expose_secret(),
            None,
            None,
            "runway-bench",
        );
        let config = aws_sdk_s3::Config::builder()
            .behavior_version_latest()
            .region(Region::new("us-east-1"))
            .endpoint_url(&self.s3_endpoint)
            .force_path_style(true)
            .credentials_provider(credentials)
            .build();
        aws_sdk_s3::Client::from_conf(config)
    }
}

fn env(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| {
        format!("missing {name}: run bench under devenv (`devenv shell -- bench`)")
    })
}

fn database_url(services: &Services, database: &str) -> String {
    format!(
        "postgres:///{database}?host={}&port={}&user=runway",
        services.pg_host, services.pg_port
    )
}

/// A URL that connects as the shell's OS user, which `initdb` made superuser.
fn superuser_url(services: &Services, database: &str) -> String {
    format!(
        "postgres:///{database}?host={}&port={}",
        services.pg_host, services.pg_port
    )
}

fn unique_token() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("the clock reads past the Unix epoch")
        .as_nanos()
}

fn repo_root() -> Result<PathBuf> {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .map(Path::to_path_buf)
        .context("the bench crate sits in the repository root")
}

/// The names of the bench database and bucket this run owns.
#[derive(Debug, Clone)]
struct Resources {
    database: String,
    bucket: String,
}

impl Resources {
    fn new() -> Self {
        let pid = std::process::id();
        let token = unique_token();
        Self {
            database: format!("runway_bench_{pid}_{token}"),
            bucket: format!("runway-bench-{pid}-{token}"),
        }
    }
}

/// What a kept database remembers about the seed that created it.
#[derive(Debug, Clone)]
struct CatalogueMetadata {
    seed: i64,
    scale: f64,
    seeded_commit: String,
    bucket: String,
}

/// The row counts read from the measured database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowCounts {
    designers: i64,
    collections: i64,
    image_collections: i64,
    images: i64,
    renditions: i64,
    stored_objects: i64,
}

/// What a successful benchmark run produced.
#[derive(Debug)]
struct Measurement {
    conditions: Vec<(String, String)>,
    results: Vec<VariantResult>,
    top_statements: Vec<StatementStat>,
    clock_cost: ClockCost,
    baseline: Option<BaselineReport>,
}

/// The baseline build's measurement beside the working tree's.
#[derive(Debug)]
struct BaselineReport {
    results: Vec<VariantResult>,
}

/// The baseline checkout, removed after the run, and its build directory, kept
/// in `target/bench-baseline/<commit>` so a later run of the same commit
/// reuses its compiled dependencies instead of a release build from scratch.
#[derive(Debug)]
struct Baseline {
    rev: String,
    repo: PathBuf,
    root: PathBuf,
    checkout: PathBuf,
    target_dir: PathBuf,
    commit: String,
}

impl Baseline {
    async fn prepare(repo: &Path, rev: &str) -> Result<Self> {
        let commit = resolve_revision(repo, rev).await?;
        let root = std::env::temp_dir().join(format!(
            "runway-bench-baseline-{}-{}",
            std::process::id(),
            unique_token()
        ));
        let checkout = root.join("checkout");
        let target_dir = cargo_target_dir(repo).join("bench-baseline").join(&commit);
        tokio::fs::create_dir_all(&root)
            .await
            .with_context(|| format!("creating the baseline workspace {}", root.display()))?;
        let output = Command::new("git")
            .current_dir(repo)
            .args(["worktree", "add", "--detach", "--quiet"])
            .arg(&checkout)
            .arg(&commit)
            .output()
            .await
            .context("checking out the baseline revision with git worktree")?;
        if !output.status.success() {
            let _ = tokio::fs::remove_dir_all(&root).await;
            bail!(
                "checking out baseline revision {rev:?} ({commit}) failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            );
        }
        let baseline = Self {
            rev: rev.to_string(),
            repo: repo.to_path_buf(),
            root,
            checkout,
            target_dir,
            commit,
        };
        if let Err(err) = baseline.check_migrations() {
            let _ = baseline.cleanup().await;
            return Err(err);
        }
        Ok(baseline)
    }

    fn check_migrations(&self) -> Result<()> {
        let differing = migrations_differ(
            &self.repo.join("migrations"),
            &self.checkout.join("migrations"),
        )
        .with_context(|| format!("comparing migrations with baseline revision {:?}", self.rev))?;
        if !differing.is_empty() {
            bail!(
                "baseline revision {:?} ({}) has different migrations/ from the working tree: {}",
                self.rev,
                self.commit,
                differing.join(", ")
            );
        }
        Ok(())
    }

    async fn cleanup(&self) -> Result<()> {
        let output = Command::new("git")
            .current_dir(&self.repo)
            .args(["worktree", "remove", "--force"])
            .arg(&self.checkout)
            .output()
            .await;
        let mut error = match output {
            Ok(output) if output.status.success() => None,
            Ok(output) => Some(anyhow!(
                "git worktree remove for the baseline checkout failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )),
            Err(err) => Some(anyhow::Error::new(err).context("removing the baseline checkout")),
        };
        if self.root.exists()
            && let Err(err) = tokio::fs::remove_dir_all(&self.root).await
        {
            let message = format!(
                "removing the baseline workspace {}: {err}",
                self.root.display()
            );
            error = Some(match error {
                Some(err) => err.context(message),
                None => anyhow!(message),
            });
        }
        if error.is_some() {
            let _ = Command::new("git")
                .current_dir(&self.repo)
                .args(["worktree", "prune"])
                .output()
                .await;
        }
        match error {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

async fn resolve_revision(repo: &Path, rev: &str) -> Result<String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "--verify", "--quiet", "--end-of-options"])
        .arg(format!("{rev}^{{commit}}"))
        .output()
        .await
        .with_context(|| format!("running git rev-parse for baseline revision {rev:?}"))?;
    let commit = String::from_utf8(output.stdout)
        .context("reading the baseline commit from git")?
        .trim()
        .to_string();
    if !output.status.success() || commit.is_empty() {
        bail!("baseline revision {rev:?} does not resolve to a commit");
    }
    Ok(commit)
}

fn migrations_differ(working: &Path, baseline: &Path) -> Result<Vec<String>> {
    let working = read_migration_files(working)?;
    let baseline = read_migration_files(baseline)?;
    let mut differing = BTreeSet::new();
    for (path, bytes) in &working {
        if baseline.get(path) != Some(bytes) {
            differing.insert(path.clone());
        }
    }
    for path in baseline.keys() {
        if !working.contains_key(path) {
            differing.insert(path.clone());
        }
    }
    Ok(differing.into_iter().collect())
}

fn read_migration_files(root: &Path) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut files = BTreeMap::new();
    match std::fs::metadata(root) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => bail!("{} is not a directory", root.display()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(files),
        Err(err) => return Err(err).with_context(|| format!("reading {}", root.display())),
    }
    collect_migration_files(root, root, &mut files)?;
    Ok(files)
}

fn collect_migration_files(
    root: &Path,
    directory: &Path,
    files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for entry in std::fs::read_dir(directory)
        .with_context(|| format!("reading directory {}", directory.display()))?
    {
        let entry = entry
            .with_context(|| format!("reading a directory entry in {}", directory.display()))?;
        let path = entry.path();
        let file_type = entry
            .file_type()
            .with_context(|| format!("reading the file type of {}", path.display()))?;
        if file_type.is_dir() {
            collect_migration_files(root, &path, files)?;
        } else if file_type.is_file() {
            let relative = path
                .strip_prefix(root)
                .context("a migration file is under the migrations directory")?
                .to_string_lossy()
                .replace('\\', "/");
            let bytes = std::fs::read(&path)
                .with_context(|| format!("reading migration file {}", path.display()))?;
            files.insert(relative, bytes);
        }
    }
    Ok(())
}

/// One row of `pg_stat_statements` for the Benchmark's own database.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
struct StatementStat {
    query: String,
    calls: i64,
    total_exec_time: f64,
    mean_exec_time: f64,
    shared_blks_hit: i64,
    shared_blks_read: i64,
}

/// The measured CPU clock read cost and how many reads a request makes.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ClockCost {
    per_read: Duration,
    reads_per_request: f64,
}

/// The variant results and request log figures one API run produced.
#[derive(Debug)]
struct MeasuredApi {
    results: Vec<VariantResult>,
    clock_reads_per_request: f64,
}

/// The working tree's measurement and, with `--baseline`, the baseline's results.
#[derive(Debug)]
struct MeasuredApis {
    working: MeasuredApi,
    baseline: Option<Vec<VariantResult>>,
}

/// The migrated, seeded bench database pool.
#[derive(Debug)]
struct Seeded {
    pool: PgPool,
    seeding_time: Duration,
}

/// The database URL and API key a run measures against.
#[derive(Debug)]
struct ApiRun<'a> {
    db_url: &'a str,
    key: &'a str,
    designer_ids: &'a [i64],
}

/// One benchmark run's inputs and resources.
#[derive(Debug)]
struct Bench {
    args: Args,
    services: Services,
    repo: PathBuf,
    resources: Resources,
    seed: i64,
    scale: f64,
    counts: Counts,
    existing: Option<CatalogueMetadata>,
}

impl Bench {
    async fn create_database(&self) -> Result<()> {
        let database = &self.resources.database;
        let mut admin = PgConnection::connect(&database_url(&self.services, "runway"))
            .await
            .context("connecting to Postgres (run bench under devenv)")?;
        sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
            .execute(&mut admin)
            .await
            .with_context(|| format!("creating the bench database {database}"))?;
        for setting in [
            "SET synchronous_commit = off",
            "SET work_mem = '64MB'",
            "SET jit = off",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "ALTER DATABASE {database} {setting}"
            )))
            .execute(&mut admin)
            .await
            .with_context(|| format!("configuring the bench database: {setting}"))?;
        }
        admin.close().await.context("closing the admin connection")
    }

    async fn measure(&self, baseline: Option<&Baseline>) -> Result<Measurement> {
        let db_url = database_url(&self.services, &self.resources.database);
        let (pool, key, seeding_time, metadata) = if let Some(metadata) = &self.existing {
            let pool = self.reuse_database(&db_url, metadata).await?;
            (pool, bench_key(self.seed), Duration::ZERO, metadata.clone())
        } else {
            let seeded = self.seed_database(&db_url).await?;
            let key = seed_client(&seeded.pool, self.seed).await?;
            let seeded_commit = git_commit(&self.repo)
                .await
                .unwrap_or_else(|_| "unknown".to_string());
            let metadata = CatalogueMetadata {
                seed: self.seed,
                scale: self.scale,
                seeded_commit,
                bucket: self.resources.bucket.clone(),
            };
            write_metadata(&seeded.pool, &metadata).await?;
            (seeded.pool, key, seeded.seeding_time, metadata)
        };
        let row_counts = read_row_counts(&pool).await?;
        let designer_ids: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM designer WHERE designer_visible(id) ORDER BY id")
                .fetch_all(&pool)
                .await
                .context("reading the visible Designers")?;
        if designer_ids.is_empty() {
            bail!("the seeded catalogue has no visible Designer");
        }
        self.prepare_postgres().await?;
        let clk_tck = cpu::clock_ticks_per_second()?;
        let clock_read = tokio::task::spawn_blocking(|| cpu::clock_read_cost(CLOCK_READ_LOOP))
            .await
            .context("joining the clock read cost measurement")??;
        let conditions = conditions(&ConditionInput {
            repo: &self.repo,
            seed: self.seed,
            scale: self.scale,
            counts: row_counts,
            catalogue: if self.existing.is_some() {
                "reused"
            } else {
                "seeded"
            },
            seeded_commit: &metadata.seeded_commit,
            database: (self.args.keep || self.args.reuse.is_some())
                .then_some(self.resources.database.as_str()),
            seeding_time,
            clk_tck,
            baseline_commit: baseline.map(|baseline| baseline.commit.as_str()),
        })
        .await;
        let measured = match filter_values(&pool, self.seed, self.counts, &designer_ids).await {
            Ok(filters) => {
                self.measure_api(
                    &ApiRun {
                        db_url: &db_url,
                        key: &key,
                        designer_ids: &designer_ids,
                    },
                    &filters,
                    baseline,
                )
                .await
            }
            Err(err) => Err(err),
        };
        pool.close().await;
        let measured = measured?;
        let top_statements = self.top_statements().await?;
        let baseline = measured.baseline.map(|results| BaselineReport { results });
        Ok(Measurement {
            conditions,
            results: measured.working.results,
            top_statements,
            clock_cost: ClockCost {
                per_read: clock_read,
                reads_per_request: measured.working.clock_reads_per_request,
            },
            baseline,
        })
    }

    async fn reuse_database(&self, db_url: &str, metadata: &CatalogueMetadata) -> Result<PgPool> {
        let storage_settings = Settings {
            database_url: db_url.to_string(),
            s3_endpoint: self.services.s3_endpoint.clone(),
            s3_region: "us-east-1".to_string(),
            s3_bucket: metadata.bucket.clone(),
            s3_access_key_id: self.services.access_key.clone(),
            s3_secret_access_key: self.services.secret_key.clone(),
        };
        let storage = Storage::connect(&storage_settings)
            .await
            .context("connecting to the reused bench database and bucket")?;
        storage
            .migrate()
            .await
            .context("applying the current commit's migrations to the reused bench database")?;
        storage
            .ensure_bucket()
            .await
            .context("ensuring the reused bench bucket")?;
        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(db_url)
            .await
            .context("opening the reused bench database pool")?;
        sqlx::query("ANALYZE")
            .execute(&pool)
            .await
            .context("analysing the reused catalogue")?;
        Ok(pool)
    }

    async fn prepare_postgres(&self) -> Result<()> {
        let mut conn =
            PgConnection::connect(&superuser_url(&self.services, &self.resources.database))
                .await
                .context("connecting to the bench database as the shell's superuser")?;
        sqlx::query("CREATE EXTENSION IF NOT EXISTS pg_stat_statements")
            .execute(&mut conn)
            .await
            .context("creating pg_stat_statements in the bench database")?;
        sqlx::query("CHECKPOINT")
            .execute(&mut conn)
            .await
            .context("checkpointing Postgres after the seed")?;
        conn.close()
            .await
            .context("closing the superuser connection")
    }

    async fn reset_statements(&self) -> Result<()> {
        let mut conn =
            PgConnection::connect(&superuser_url(&self.services, &self.resources.database))
                .await
                .context("connecting to the bench database as the shell's superuser")?;
        sqlx::query("SELECT pg_stat_statements_reset()")
            .execute(&mut conn)
            .await
            .context("resetting pg_stat_statements before the measured runs")?;
        conn.close()
            .await
            .context("closing the superuser connection")
    }

    async fn top_statements(&self) -> Result<Vec<StatementStat>> {
        let mut conn =
            PgConnection::connect(&superuser_url(&self.services, &self.resources.database))
                .await
                .context("connecting to the bench database as the shell's superuser")?;
        let statements = sqlx::query_as::<_, StatementStat>(
            "SELECT query, calls, total_exec_time, mean_exec_time,
                    shared_blks_hit, shared_blks_read
               FROM pg_stat_statements
              WHERE dbid = (SELECT oid FROM pg_database WHERE datname = current_database())
                AND query NOT ILIKE '%pg_stat_statements%'
              ORDER BY total_exec_time DESC
              LIMIT $1",
        )
        .bind(TOP_STATEMENTS_LIMIT)
        .fetch_all(&mut conn)
        .await
        .context("reading pg_stat_statements for the bench database")?;
        conn.close()
            .await
            .context("closing the superuser connection")?;
        Ok(statements)
    }

    async fn seed_database(&self, db_url: &str) -> Result<Seeded> {
        let storage_settings = Settings {
            database_url: db_url.to_string(),
            s3_endpoint: self.services.s3_endpoint.clone(),
            s3_region: "us-east-1".to_string(),
            s3_bucket: self.resources.bucket.clone(),
            s3_access_key_id: self.services.access_key.clone(),
            s3_secret_access_key: self.services.secret_key.clone(),
        };
        let storage = Storage::connect(&storage_settings)
            .await
            .context("connecting to the bench database and bucket")?;
        storage
            .migrate()
            .await
            .context("applying the embedded migrations")?;
        storage
            .ensure_bucket()
            .await
            .context("ensuring the bench bucket")?;

        let pool = PgPoolOptions::new()
            .max_connections(2)
            .connect(db_url)
            .await
            .context("opening the bench database pool")?;

        let seed_started = Instant::now();
        let s3 = self.services.s3_client();
        seed_catalogue(SeedTarget {
            pool: &pool,
            seed: self.seed,
            scale: self.scale,
            counts: self.counts,
            s3: &s3,
            bucket: &self.resources.bucket,
        })
        .await?;
        let seeding_time = seed_started.elapsed();
        Ok(Seeded { pool, seeding_time })
    }

    async fn measure_api(
        &self,
        run: &ApiRun<'_>,
        filters: &FilterValues,
        baseline: Option<&Baseline>,
    ) -> Result<MeasuredApis> {
        let working_binary = build_api(&self.repo, None).await?;
        let baseline_binary = match baseline {
            Some(baseline) => Some(
                build_api(&baseline.checkout, Some(&baseline.target_dir))
                    .await
                    .with_context(|| format!("building baseline revision {}", baseline.commit))?,
            ),
            None => None,
        };
        let working_api = Api::start(&ApiStart {
            binary: &working_binary,
            services: &self.services,
            db_url: run.db_url,
            bucket: &self.resources.bucket,
        })
        .await?;
        let baseline_api = match &baseline_binary {
            Some(binary) => match Api::start(&ApiStart {
                binary,
                services: &self.services,
                db_url: run.db_url,
                bucket: &self.resources.bucket,
            })
            .await
            {
                Ok(api) => Some(api),
                Err(err) => {
                    return match working_api.stop().await {
                        Ok(()) => Err(err),
                        Err(stop) => Err(err.context(format!(
                            "stopping the working-tree API also failed: {stop:#}"
                        ))),
                    };
                }
            },
            None => None,
        };
        let measured = self
            .measure_started_apis(run, filters, &working_api, baseline_api.as_ref())
            .await;
        let working_stopped = working_api.stop().await;
        let baseline_stopped = match baseline_api {
            Some(api) => api.stop().await,
            None => Ok(()),
        };
        let measured = measured?;
        working_stopped?;
        baseline_stopped?;
        Ok(measured)
    }

    async fn measure_started_apis(
        &self,
        run: &ApiRun<'_>,
        filters: &FilterValues,
        working_api: &Api,
        baseline_api: Option<&Api>,
    ) -> Result<MeasuredApis> {
        let working_pid = working_api.pid()?;
        let baseline_pid = baseline_api.map(Api::pid).transpose()?;
        let postmaster_pid = cpu::postmaster_pid(Path::new(&self.services.pgdata)).await?;
        let clk_tck = cpu::clock_ticks_per_second()?;
        self.reset_statements().await?;
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("building the HTTP client")?;
        let mut working_context = MeasurementContext {
            client: &client,
            base_url: &working_api.base_url,
            key: run.key,
            seed: self.seed,
            designer_ids: run.designer_ids,
            filters,
            deep: HashMap::new(),
            api_pid: working_pid,
            postmaster_pid,
            clk_tck,
            log: &working_api.log,
        };
        match (baseline_api, baseline_pid) {
            (Some(baseline_api), Some(baseline_pid)) => {
                let mut baseline_context = MeasurementContext {
                    client: &client,
                    base_url: &baseline_api.base_url,
                    key: run.key,
                    seed: self.seed,
                    designer_ids: run.designer_ids,
                    filters,
                    deep: HashMap::new(),
                    api_pid: baseline_pid,
                    postmaster_pid,
                    clk_tck,
                    log: &baseline_api.log,
                };
                resolve_deep_pages(&mut working_context).await?;
                resolve_deep_pages(&mut baseline_context).await?;
                let (working, baseline) =
                    measure_variants_pair(&working_context, &baseline_context).await?;
                Ok(MeasuredApis {
                    working,
                    baseline: Some(baseline),
                })
            }
            (None, None) => {
                resolve_deep_pages(&mut working_context).await?;
                Ok(MeasuredApis {
                    working: measure_variants(&working_context).await?,
                    baseline: None,
                })
            }
            _ => unreachable!("a baseline API has a process id"),
        }
    }

    async fn write_report(&self, measurement: &Measurement) -> Result<()> {
        let verdict = if self.args.smoke {
            Verdict::Omit
        } else {
            Verdict::Include
        };
        let markdown = render_report(measurement, verdict)?;
        let path = self.report_path();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("creating the report directory {}", parent.display()))?;
        }
        tokio::fs::write(&path, markdown)
            .await
            .with_context(|| format!("writing the report {}", path.display()))?;
        println!("wrote {}", path.display());
        Ok(())
    }

    fn report_path(&self) -> PathBuf {
        if let Some(out) = &self.args.out {
            out.clone()
        } else if self.args.smoke {
            std::env::temp_dir().join(format!("runway-bench-smoke-{}.md", std::process::id()))
        } else {
            self.repo.join("docs").join("benchmark").join(format!(
                "{}-catalogue-api.md",
                Utc::now().format("%Y-%m-%d")
            ))
        }
    }
}

/// Run the Benchmark: seed, measure, write the report and clean up after itself.
///
/// # Errors
///
/// Returns an error when the scale is invalid, the devenv environment is
/// missing, creating or seeding the bench database or bucket fails, the API
/// cannot be built, started, stopped or measured, cleanup fails, or the report
/// cannot be rendered or written.
pub async fn run(args: Args) -> Result<()> {
    let services = Services::from_env()?;
    let repo = repo_root()?;
    let (bench, reused) = if let Some(database) = args.reuse.clone() {
        let metadata = read_metadata(&services, &database).await?;
        check_reuse_request(&database, &metadata, args.seed, args.scale)?;
        let seed = metadata.seed;
        let scale = metadata.scale;
        let counts = Counts::for_scale(scale)?;
        let resources = Resources {
            database,
            bucket: metadata.bucket.clone(),
        };
        let bench = Bench {
            args,
            services,
            repo,
            resources,
            seed,
            scale,
            counts,
            existing: Some(metadata),
        };
        (bench, true)
    } else {
        let seed = args.seed.unwrap_or(DEFAULT_SEED);
        let scale = args.scale.unwrap_or(DEFAULT_SCALE);
        let counts = Counts::for_scale(scale)?;
        let bench = Bench {
            args,
            services,
            repo,
            resources: Resources::new(),
            seed,
            scale,
            counts,
            existing: None,
        };
        (bench, false)
    };
    let baseline = match bench.args.baseline.as_deref() {
        Some(rev) => Some(Baseline::prepare(&bench.repo, rev).await?),
        None => None,
    };
    let created = if reused {
        Ok(())
    } else {
        bench.create_database().await
    };
    let (work, cleaned) = match created {
        Ok(()) => {
            let work = bench.measure(baseline.as_ref()).await;
            let cleaned = if reused || bench.args.keep {
                Ok(())
            } else {
                cleanup_resources(&bench.services, &bench.resources).await
            };
            if bench.args.keep {
                println!("kept database {}", bench.resources.database);
                println!("kept bucket {}", bench.resources.bucket);
            }
            (work, Some(cleaned))
        }
        Err(err) => (Err(err), None),
    };
    let baseline_cleaned = match &baseline {
        Some(baseline) => Some(baseline.cleanup().await),
        None => None,
    };
    let measurement = finish_after_cleanup(work, cleaned, baseline_cleaned)?;
    bench.write_report(&measurement).await
}

fn finish_after_cleanup(
    work: Result<Measurement>,
    cleaned: Option<Result<()>>,
    baseline_cleaned: Option<Result<()>>,
) -> Result<Measurement> {
    let mut cleanup_errors = Vec::new();
    if let Some(Err(err)) = cleaned {
        cleanup_errors.push(format!("bench resources: {err:#}"));
    }
    if let Some(Err(err)) = baseline_cleaned {
        cleanup_errors.push(format!("baseline: {err:#}"));
    }
    match work {
        Ok(measurement) if cleanup_errors.is_empty() => Ok(measurement),
        Ok(_) => bail!("cleaning up also failed: {}", cleanup_errors.join("; ")),
        Err(work) if cleanup_errors.is_empty() => Err(work),
        Err(work) => Err(work.context(format!(
            "cleaning up also failed: {}",
            cleanup_errors.join("; ")
        ))),
    }
}

fn check_reuse_request(
    database: &str,
    metadata: &CatalogueMetadata,
    seed: Option<i64>,
    scale: Option<f64>,
) -> Result<()> {
    if let Some(seed) = seed
        && seed != metadata.seed
    {
        bail!(
            "bench database {database} was seeded with --seed {} but --seed {seed} was requested",
            metadata.seed
        );
    }
    if let Some(scale) = scale
        && scale.to_bits() != metadata.scale.to_bits()
    {
        bail!(
            "bench database {database} was seeded at --scale {} but --scale {scale} was requested",
            metadata.scale
        );
    }
    Ok(())
}

async fn read_metadata(services: &Services, database: &str) -> Result<CatalogueMetadata> {
    let mut admin = PgConnection::connect(&database_url(services, "runway"))
        .await
        .context("connecting to Postgres (run bench under devenv)")?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_database WHERE datname = $1)")
            .bind(database)
            .fetch_one(&mut admin)
            .await
            .context("looking for the reused bench database")?;
    admin
        .close()
        .await
        .context("closing the admin connection")?;
    if !exists {
        bail!(
            "bench database {database} does not exist; --reuse needs a database kept by bench --keep"
        );
    }

    let mut conn = PgConnection::connect(&database_url(services, database))
        .await
        .with_context(|| format!("connecting to bench database {database}"))?;
    let has_metadata: bool =
        sqlx::query_scalar("SELECT to_regclass('bench_catalogue') IS NOT NULL")
            .fetch_one(&mut conn)
            .await
            .context("looking for the bench catalogue metadata")?;
    if !has_metadata {
        conn.close()
            .await
            .context("closing the metadata connection")?;
        bail!(
            "bench database {database} is not a kept Benchmark catalogue (no bench_catalogue metadata)"
        );
    }
    let row: Option<(i64, f64, String, String)> = sqlx::query_as(
        "SELECT seed, scale, seeded_commit, bucket
           FROM bench_catalogue
          WHERE singleton",
    )
    .fetch_optional(&mut conn)
    .await
    .with_context(|| format!("reading the metadata of bench database {database}"))?;
    conn.close()
        .await
        .context("closing the metadata connection")?;
    let Some((seed, scale, seeded_commit, bucket)) = row else {
        bail!("bench database {database} has no bench_catalogue metadata row");
    };
    Ok(CatalogueMetadata {
        seed,
        scale,
        seeded_commit,
        bucket,
    })
}

async fn write_metadata(pool: &PgPool, metadata: &CatalogueMetadata) -> Result<()> {
    sqlx::query(
        "CREATE TABLE IF NOT EXISTS bench_catalogue (
             singleton boolean PRIMARY KEY DEFAULT true CHECK (singleton),
             seed bigint NOT NULL,
             scale double precision NOT NULL,
             seeded_commit text NOT NULL,
             bucket text NOT NULL
         )",
    )
    .execute(pool)
    .await
    .context("creating the bench catalogue metadata table")?;
    sqlx::query(
        "INSERT INTO bench_catalogue (singleton, seed, scale, seeded_commit, bucket)
         VALUES (true, $1, $2, $3, $4)
         ON CONFLICT (singleton) DO UPDATE SET
             seed = EXCLUDED.seed,
             scale = EXCLUDED.scale,
             seeded_commit = EXCLUDED.seeded_commit,
             bucket = EXCLUDED.bucket",
    )
    .bind(metadata.seed)
    .bind(metadata.scale)
    .bind(&metadata.seeded_commit)
    .bind(&metadata.bucket)
    .execute(pool)
    .await
    .context("writing the bench catalogue metadata")?;
    Ok(())
}

async fn read_row_counts(pool: &PgPool) -> Result<RowCounts> {
    let (designers, collections, image_collections, images, renditions, stored_objects): (
        i64,
        i64,
        i64,
        i64,
        i64,
        i64,
    ) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM designer),
                (SELECT count(*) FROM collection),
                (SELECT count(*) FROM image_collection),
                (SELECT count(*) FROM image),
                (SELECT count(*) FROM rendition),
                (SELECT count(*) FROM stored_object)",
    )
    .fetch_one(pool)
    .await
    .context("counting the rows of the measured catalogue")?;
    Ok(RowCounts {
        designers,
        collections,
        image_collections,
        images,
        renditions,
        stored_objects,
    })
}

async fn seed_source(pool: &PgPool) -> Result<i16> {
    sqlx::query_scalar("INSERT INTO source (name) VALUES ('firstview') RETURNING id")
        .fetch_one(pool)
        .await
        .context("seeding the Source")
}

/// The Cities the synthetic catalogue presents in, about firstVIEW's 54.
const CITY_PAIRS: [(&str, &str); 54] = [
    ("France", "Paris"),
    ("France", "Lyon"),
    ("Italy", "Milan"),
    ("Italy", "Rome"),
    ("Italy", "Florence"),
    ("England", "London"),
    ("USA", "New York"),
    ("USA", "Los Angeles"),
    ("USA", "Miami"),
    ("Japan", "Tokyo"),
    ("Japan", "Kyoto"),
    ("Spain", "Madrid"),
    ("Spain", "Barcelona"),
    ("Germany", "Berlin"),
    ("Germany", "Munich"),
    ("Belgium", "Antwerp"),
    ("Belgium", "Brussels"),
    ("Netherlands", "Amsterdam"),
    ("Denmark", "Copenhagen"),
    ("Sweden", "Stockholm"),
    ("Norway", "Oslo"),
    ("Switzerland", "Zurich"),
    ("Switzerland", "Geneva"),
    ("Austria", "Vienna"),
    ("Portugal", "Lisbon"),
    ("Brazil", "Sao Paulo"),
    ("Brazil", "Rio de Janeiro"),
    ("Mexico", "Mexico City"),
    ("Canada", "Toronto"),
    ("Canada", "Montreal"),
    ("Australia", "Sydney"),
    ("Australia", "Melbourne"),
    ("New Zealand", "Auckland"),
    ("China", "Shanghai"),
    ("China", "Beijing"),
    ("South Korea", "Seoul"),
    ("India", "Mumbai"),
    ("India", "New Delhi"),
    ("Singapore", "Singapore"),
    ("Thailand", "Bangkok"),
    ("Indonesia", "Jakarta"),
    ("Malaysia", "Kuala Lumpur"),
    ("Turkey", "Istanbul"),
    ("Russia", "Moscow"),
    ("Poland", "Warsaw"),
    ("Czechia", "Prague"),
    ("Greece", "Athens"),
    ("Hungary", "Budapest"),
    ("Romania", "Bucharest"),
    ("Argentina", "Buenos Aires"),
    ("Chile", "Santiago"),
    ("South Africa", "Cape Town"),
    ("South Africa", "Johannesburg"),
    ("Peru", "Lima"),
];

#[derive(Debug)]
struct Catalogue<'a> {
    pool: &'a PgPool,
    seed: i64,
    seed_text: &'a str,
    source_id: i16,
    admin_id: i64,
    shape: &'a Shape,
    counts: Counts,
    s3: &'a aws_sdk_s3::Client,
    bucket: &'a str,
}

#[derive(Debug, sqlx::FromRow)]
struct Distribution {
    ic_per_designer_max: i64,
    ic_per_designer_median: f64,
    images_per_ic_min: i64,
    images_per_ic_median: f64,
    images_per_ic_max: i64,
    season_min: i32,
    season_max: i32,
    cities: i64,
    hidden_designer_share: f64,
    hidden_collection_share: f64,
    hidden_image_collection_share: f64,
    hidden_image_share: f64,
    merged_designer_share: f64,
    merged_collection_share: f64,
    unlisted_image_share: f64,
}

const DISTRIBUTION_QUERY: &str = r"
        WITH ic_per_designer AS (
            SELECT d.id, count(ic.id)::bigint AS n
              FROM designer d
              LEFT JOIN collection c ON c.designer_id = d.id
              LEFT JOIN image_collection ic ON ic.collection_id = c.id
             GROUP BY d.id
        ),
        images_per_ic AS (
            SELECT ic.id, count(i.id)::bigint AS n
              FROM image_collection ic
              LEFT JOIN image i
                ON i.source_id = ic.source_id
               AND i.image_collection_ref = ic.ref
             GROUP BY ic.id
        )
        SELECT
            (SELECT max(n) FROM ic_per_designer) AS ic_per_designer_max,
            (SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY n)
               FROM ic_per_designer) AS ic_per_designer_median,
            (SELECT min(n) FROM images_per_ic) AS images_per_ic_min,
            (SELECT percentile_cont(0.5) WITHIN GROUP (ORDER BY n)
               FROM images_per_ic) AS images_per_ic_median,
            (SELECT max(n) FROM images_per_ic) AS images_per_ic_max,
            (SELECT min(season_year)::int FROM collection) AS season_min,
            (SELECT max(season_year)::int FROM collection) AS season_max,
            (SELECT count(*) FROM city) AS cities,
            (SELECT count(*) FROM designer_hidden)::float8
                / greatest(1, (SELECT count(*) FROM designer)) AS hidden_designer_share,
            (SELECT count(*) FROM collection_hidden)::float8
                / greatest(1, (SELECT count(*) FROM collection)) AS hidden_collection_share,
            (SELECT count(*) FROM image_collection_hidden)::float8
                / greatest(1, (SELECT count(*) FROM image_collection))
                AS hidden_image_collection_share,
            (SELECT count(*) FROM image_hidden)::float8
                / greatest(1, (SELECT count(*) FROM image)) AS hidden_image_share,
            (SELECT count(*) FROM designer WHERE merged_into_id IS NOT NULL)::float8
                / greatest(1, (SELECT count(*) FROM designer)) AS merged_designer_share,
            (SELECT count(*) FROM collection WHERE merged_into_id IS NOT NULL)::float8
                / greatest(1, (SELECT count(*) FROM collection)) AS merged_collection_share,
            (SELECT count(*) FROM image WHERE NOT listed)::float8
                / greatest(1, (SELECT count(*) FROM image)) AS unlisted_image_share
        ";

impl Catalogue<'_> {
    async fn seed_designers(&self) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting the Designer seed")?;
        sqlx::query(
            r"
        INSERT INTO designer (id, name) OVERRIDING SYSTEM VALUE
        SELECT g.n,
               CASE WHEN g.n = 1 THEN 'Chanel'
                    ELSE 'House ' || lpad(g.n::text, 6, '0') || ' '
                         || substr(encode(x.h, 'hex'), 1, 8)
               END
          FROM generate_series(1::bigint, $1::bigint) AS g(n)
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to($2::text || ':designer:' || g.n::text, 'UTF8')) AS h
          ) x
         ORDER BY g.n
        ",
        )
        .bind(self.counts.designers)
        .bind(self.seed_text)
        .execute(&mut *tx)
        .await
        .context("seeding Designers")?;

        sqlx::query(
            "INSERT INTO designer_source_link (designer_id, source_id, name)
         SELECT d.id, $1::smallint, d.name FROM designer d ORDER BY d.id",
        )
        .bind(self.source_id)
        .execute(&mut *tx)
        .await
        .context("linking Designers to their Source")?;
        tx.commit().await.context("committing the Designer seed")
    }

    async fn merge_designers(&self) -> Result<()> {
        // Below 100 Designers the shares are too small to verify, and the smoke
        // scale needs enough surviving Designers for the deep page.
        if self.counts.designers < 100 {
            return Ok(());
        }
        sqlx::query(
            r"
        WITH losers AS (
            SELECT d.id,
                   (hashint8extended(d.id, $1 + 1001) & 2147483647) % (d.id - 1) + 1 AS target
              FROM designer d
             WHERE d.id > 1
               AND (hashint8extended(d.id, $1 + 1001) & 1023) < 31
        )
        UPDATE designer d
           SET merged_into_id = losers.target
          FROM losers
         WHERE d.id = losers.id
        ",
        )
        .bind(self.seed)
        .execute(self.pool)
        .await
        .context("merging some Designers")?;
        Ok(())
    }

    async fn seed_collections(&self) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting the Collection seed")?;
        sqlx::query(
            r"
        WITH counts AS (
            SELECT ord::bigint AS designer_id,
                   cnt,
                   coalesce(sum(cnt) OVER (
                       ORDER BY ord ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                   ), 0) AS before
              FROM unnest($1::bigint[]) WITH ORDINALITY AS u(cnt, ord)
        ),
        expanded AS (
            SELECT c.designer_id,
                   g.n AS seq,
                   c.before + g.n + 1 AS id,
                   ((get_byte(x.h, 0)::int * 256 + get_byte(x.h, 1)::int) % 1560
                    + g.n * 97) % 1560 AS slot
              FROM counts c
              CROSS JOIN LATERAL generate_series(0, c.cnt - 1) AS g(n)
              CROSS JOIN LATERAL (
                  SELECT sha256(convert_to(
                      $2::text || ':collection-offset:' || c.designer_id::text, 'UTF8'
                  )) AS h
              ) x
        )
        INSERT INTO collection
            (id, designer_id, season_year, season_term, category, gender)
        OVERRIDING SYSTEM VALUE
        SELECT id,
               designer_id,
               1989 + (slot / 40),
               (ARRAY['year_only', 'cruise', 'spring_summer', 'prefall', 'fall_winter'])
                   [1 + ((slot / 8) % 5)]::season_term,
               (ARRAY['ready_to_wear', 'haute_couture', 'swim', 'bridal'])
                   [1 + ((slot / 2) % 4)]::category,
               (ARRAY['women', 'men'])[1 + (slot % 2)]::gender
          FROM expanded
         ORDER BY id
        ",
        )
        .bind(self.shape.designer_collections.as_slice())
        .bind(self.seed_text)
        .execute(&mut *tx)
        .await
        .context("seeding Collections")?;

        sqlx::query(
            "INSERT INTO collection_source_link (collection_id, source_id)
         SELECT c.id, $1::smallint FROM collection c ORDER BY c.id",
        )
        .bind(self.source_id)
        .execute(&mut *tx)
        .await
        .context("linking Collections to their Source")?;
        tx.commit().await.context("committing the Collection seed")
    }

    async fn seed_cities(&self) -> Result<()> {
        for &(country, name) in &CITY_PAIRS {
            sqlx::query("INSERT INTO city (country, name) VALUES ($1, $2)")
                .bind(country)
                .bind(name)
                .execute(self.pool)
                .await
                .with_context(|| format!("seeding city {name}"))?;
        }
        Ok(())
    }

    async fn seed_collection_cities(&self) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO collection_city (collection_id, city_id)
        SELECT c.id,
               1 + (get_byte(x.h, 0)::int * 256 + get_byte(x.h, 1)::int) % 54
          FROM collection c
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to(
                  $1::text || ':collection-city:' || c.id::text, 'UTF8'
              )) AS h
          ) x
         WHERE get_byte(x.h, 2)::int % 100 >= 5
        ",
        )
        .bind(self.seed_text)
        .execute(self.pool)
        .await
        .context("seeding Collection Cities")?;
        Ok(())
    }

    async fn merge_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        WITH losers AS (
            SELECT c.id,
                   (hashint8extended(c.id, $1 + 1004) & 2147483647) % (c.id - 1) + 1 AS target
              FROM collection c
             WHERE c.id > 1
               AND (hashint8extended(c.id, $1 + 1004) & 1023) < 31
        )
        UPDATE collection c
           SET merged_into_id = losers.target
          FROM losers
         WHERE c.id = losers.id
        ",
        )
        .bind(self.seed)
        .execute(self.pool)
        .await
        .context("merging some Collections")?;
        Ok(())
    }

    async fn seed_image_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        WITH d AS (
            SELECT ord::bigint AS designer_id,
                   ic_cnt,
                   col_cnt,
                   coalesce(sum(col_cnt) OVER (
                       ORDER BY ord ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                   ), 0) AS col_before
              FROM unnest($1::bigint[], $2::bigint[])
                   WITH ORDINALITY AS u(ic_cnt, col_cnt, ord)
        ),
        expanded AS (
            SELECT d.designer_id,
                   g.n,
                   d.col_before + 1 + ((g.n - 1) % d.col_cnt) AS collection_id,
                   CASE
                       WHEN g.n <= d.col_cnt THEN 'runway'::image_collection_kind
                       ELSE (ARRAY['details', 'atmosphere', 'backstage', 'lookbook'])
                           [1 + ((g.n - 1 - d.col_cnt) % 4)]::image_collection_kind
                   END AS kind
              FROM d
              CROSS JOIN LATERAL generate_series(1, d.ic_cnt) AS g(n)
        ),
        numbered AS (
            SELECT row_number() OVER (ORDER BY designer_id, n) AS id,
                   collection_id,
                   kind
              FROM expanded
        )
        INSERT INTO image_collection (id, source_id, ref, url, collection_id, kind)
        OVERRIDING SYSTEM VALUE
        SELECT n.id,
               $3::smallint,
               'ic-' || lpad(n.id::text, 10, '0') || '-' || substr(encode(x.h, 'hex'), 1, 16),
               'https://bench.example/image-collections/'
                   || lpad(n.id::text, 10, '0') || '-'
                   || substr(encode(x.h, 'hex'), 1, 16),
               n.collection_id,
               n.kind
          FROM numbered n
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to(
                  $4::text || ':image_collection:' || n.id::text, 'UTF8'
              )) AS h
          ) x
         ORDER BY n.id
        ",
        )
        .bind(self.shape.designer_image_collections.as_slice())
        .bind(self.shape.designer_collections.as_slice())
        .bind(self.source_id)
        .bind(self.seed_text)
        .execute(self.pool)
        .await
        .context("seeding Image Collections")?;
        Ok(())
    }

    async fn hide_records(&self) -> Result<()> {
        if self.counts.designers >= 100 {
            sqlx::query(
                r"
        INSERT INTO designer_hidden (designer_id, hidden_by)
        SELECT d.id, $2
          FROM designer d
         WHERE d.merged_into_id IS NULL
           AND (hashint8extended(d.id, $1 + 1003) & 1023) < 31
        ",
            )
            .bind(self.seed)
            .bind(self.admin_id)
            .execute(self.pool)
            .await
            .context("hiding some Designers")?;
        }

        sqlx::query(
            r"
        INSERT INTO collection_hidden (collection_id, hidden_by)
        SELECT c.id, $2
          FROM collection c
         WHERE c.merged_into_id IS NULL
           AND (hashint8extended(c.id, $1 + 1006) & 1023) < 31
        ",
        )
        .bind(self.seed)
        .bind(self.admin_id)
        .execute(self.pool)
        .await
        .context("hiding some Collections")?;

        sqlx::query(
            r"
        INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
        SELECT ic.id, $2
          FROM image_collection ic
         WHERE (hashint8extended(ic.id, $1 + 1007) & 1023) < 31
        ",
        )
        .bind(self.seed)
        .bind(self.admin_id)
        .execute(self.pool)
        .await
        .context("hiding some Image Collections")?;
        Ok(())
    }

    // Renditions are inserted while every Collection is Hidden so the Cover
    // triggers do not refresh a Collection's Cover once per Image. Unhiding
    // afterwards refreshes each Collection's Cover once.
    async fn hide_all_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO collection_hidden (collection_id, hidden_by)
        SELECT c.id, $1
          FROM collection c
         WHERE c.merged_into_id IS NULL
           AND NOT EXISTS (
               SELECT 1 FROM collection_hidden h WHERE h.collection_id = c.id
           )
        ",
        )
        .bind(self.admin_id)
        .execute(self.pool)
        .await
        .context("hiding all Collections while seeding Renditions")?;
        Ok(())
    }

    // Image Collections stay Hidden while Renditions are seeded so the Cover
    // trigger's image_visible check stops at image_collection_hidden instead
    // of walking the Collection and Designer Merge chains for every Image.
    async fn hide_all_image_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO image_collection_hidden (image_collection_id, hidden_by)
        SELECT ic.id, $1
          FROM image_collection ic
         WHERE NOT EXISTS (
             SELECT 1 FROM image_collection_hidden h
              WHERE h.image_collection_id = ic.id
           )
        ",
        )
        .bind(self.admin_id)
        .execute(self.pool)
        .await
        .context("hiding all Image Collections while seeding Renditions")?;
        Ok(())
    }

    async fn restore_hidden_image_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        DELETE FROM image_collection_hidden h
         USING image_collection ic
         WHERE h.image_collection_id = ic.id
           AND (hashint8extended(ic.id, $1 + 1007) & 1023) >= 31
        ",
        )
        .bind(self.seed)
        .execute(self.pool)
        .await
        .context("restoring the hidden Image Collections after seeding Renditions")?;
        Ok(())
    }

    async fn restore_hidden_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        DELETE FROM collection_hidden h
         USING collection c
         WHERE h.collection_id = c.id
           AND (hashint8extended(c.id, $1 + 1006) & 1023) >= 31
        ",
        )
        .bind(self.seed)
        .execute(self.pool)
        .await
        .context("restoring the hidden Collections after seeding Renditions")?;
        Ok(())
    }

    async fn seed_images(&self) -> Result<()> {
        sqlx::query(
            r"
        WITH ic AS (
            SELECT ic.id,
                   ic.source_id,
                   ic.ref,
                   u.cnt,
                   coalesce(sum(u.cnt) OVER (
                       ORDER BY u.ord ROWS BETWEEN UNBOUNDED PRECEDING AND 1 PRECEDING
                   ), 0) AS start_before
              FROM unnest($1::bigint[]) WITH ORDINALITY AS u(cnt, ord)
              JOIN image_collection ic ON ic.id = u.ord
        ),
        expanded AS (
            SELECT ic.id AS ic_id,
                   ic.source_id,
                   ic.ref,
                   ic.start_before + 1 + g.pos AS image_id,
                   g.pos
              FROM ic
              CROSS JOIN LATERAL generate_series(0, ic.cnt - 1) AS g(pos)
        )
        INSERT INTO image
            (id, source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
        OVERRIDING SYSTEM VALUE
        SELECT e.image_id,
               e.source_id,
               'img-' || lpad(e.image_id::text, 10, '0') || '-' || $3::text,
               'https://bench.example/images/' || lpad(e.image_id::text, 10, '0')
                   || '-' || $3::text,
               e.ref,
               e.pos,
               (hashint8extended(e.image_id::bigint, $3 + 1009) & 1023) >= 52,
               '2026-01-01T00:00:00Z'::timestamptz
          FROM expanded e
         ORDER BY e.image_id
        ",
        )
        .bind(self.shape.image_collection_images.as_slice())
        .bind(self.seed_text)
        .bind(self.seed)
        .execute(self.pool)
        .await
        .context("seeding Images")?;

        sqlx::query(
            r"
        INSERT INTO image_hidden (image_id, hidden_by)
        SELECT i.id, $2
          FROM image i
         WHERE (hashint8extended(i.id, $1 + 1008) & 1023) < 31
        ",
        )
        .bind(self.seed)
        .bind(self.admin_id)
        .execute(self.pool)
        .await
        .context("hiding some Images")?;
        Ok(())
    }

    async fn seed_stored_objects(&self) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
        SELECT x.h,
               CASE k.kind
                   WHEN 'full' THEN 250000 + get_byte(x.h, 0)::bigint * 1500
                   ELSE 12000 + get_byte(x.h, 0)::bigint * 40
               END,
               CASE k.kind
                   WHEN 'full' THEN 1200 + get_byte(x.h, 1)::int * 4
                   ELSE 400 + get_byte(x.h, 1)::int
               END,
               CASE k.kind
                   WHEN 'full' THEN 1800 + get_byte(x.h, 2)::int * 6
                   ELSE 600 + get_byte(x.h, 2)::int * 2
               END,
               'image/jpeg'
          FROM generate_series(1::bigint, $1::bigint) AS g(n)
          CROSS JOIN (VALUES ('full'::text, 0::bigint), ('thumbnail'::text, 1::bigint)) AS k(kind, ord)
          CROSS JOIN LATERAL (
              SELECT int8send($3::bigint) || int8send(g.n * 2 + k.ord)
                     || decode(md5(convert_to(
                         $2::text || ':object:' || k.kind || ':' || g.n::text, 'UTF8'
                     )), 'hex') AS h
          ) x
          ORDER BY g.n, k.ord
        ",
        )
        .bind(self.counts.images)
        .bind(self.seed_text)
        .bind(self.seed)
        .execute(self.pool)
        .await
        .context("seeding stored objects")?;
        Ok(())
    }

    async fn analyze_before_renditions(&self) -> Result<()> {
        sqlx::query(
            "ANALYZE designer, collection, collection_city, image_collection, image, \
             rendition, collection_cover, designer_hidden, collection_hidden, \
             image_collection_hidden, image_hidden",
        )
        .execute(self.pool)
        .await
        .context("analysing before seeding Renditions")?;
        Ok(())
    }

    async fn seed_renditions(&self) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO rendition (image_id, kind, sha256)
        SELECT g.n,
               'thumbnail'::rendition_kind,
               int8send($2::bigint) || int8send(g.n * 2 + 1)
                   || decode(md5(convert_to(
                       $3::text || ':object:thumbnail:' || g.n::text, 'UTF8'
                   )), 'hex')
          FROM generate_series(1::bigint, $1::bigint) AS g(n)
         ORDER BY g.n
        ",
        )
        .bind(self.counts.images)
        .bind(self.seed)
        .bind(self.seed_text)
        .execute(self.pool)
        .await
        .context("seeding thumbnail Renditions")?;

        sqlx::query(
            r"
        INSERT INTO rendition (image_id, kind, sha256)
        SELECT g.n,
               'full'::rendition_kind,
               int8send($2::bigint) || int8send(g.n * 2)
                   || decode(md5(convert_to(
                       $3::text || ':object:full:' || g.n::text, 'UTF8'
                   )), 'hex')
          FROM generate_series(1::bigint, $1::bigint) AS g(n)
         ORDER BY g.n
        ",
        )
        .bind(self.counts.images)
        .bind(self.seed)
        .bind(self.seed_text)
        .execute(self.pool)
        .await
        .context("seeding full Renditions")?;
        Ok(())
    }

    async fn replace_requested_renditions(&self) -> Result<()> {
        let image_id = pick_visible_rendition_image(self.pool, self.seed, self.counts).await?;
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting the requested Rendition replacement")?;
        for kind in [RenditionKind::Thumbnail, RenditionKind::Full] {
            let bytes = rendition_bytes(self.seed, image_id, kind);
            let sha = Sha256::digest(&bytes);
            let sha_hex = hex(&sha);
            let key = format!("objects/{}/{sha_hex}", &sha_hex[..2]);
            self.s3
                .put_object()
                .bucket(self.bucket)
                .key(&key)
                .content_type("image/jpeg")
                .body(ByteStream::from(bytes.clone()))
                .send()
                .await
                .with_context(|| format!("putting the rendition object {key}"))?;
            let byte_size = i64::try_from(bytes.len()).context("the byte size fits in i64")?;
            let (width, height) = kind.dimensions();
            let old_sha: Vec<u8> = sqlx::query_scalar(
                "SELECT sha256::bytea
                   FROM rendition
                  WHERE image_id = $1 AND kind = $2::text::rendition_kind",
            )
            .bind(image_id)
            .bind(kind.as_str())
            .fetch_one(&mut *tx)
            .await
            .context("reading the replaced generic Rendition's digest")?;
            sqlx::query(
                "INSERT INTO stored_object (sha256, byte_size, width, height, content_type)
                 VALUES ($1::bytea::sha256_digest, $2::bigint::byte_count,
                         $3::int::pixel_count, $4::int::pixel_count,
                         $5::text::image_media_type)
                 ON CONFLICT (sha256) DO NOTHING",
            )
            .bind(&sha[..])
            .bind(byte_size)
            .bind(width)
            .bind(height)
            .bind("image/jpeg")
            .execute(&mut *tx)
            .await
            .context("recording the requested rendition's stored object")?;
            sqlx::query(
                "UPDATE rendition
                    SET sha256 = $1::bytea::sha256_digest
                  WHERE image_id = $2 AND kind = $3::text::rendition_kind",
            )
            .bind(&sha[..])
            .bind(image_id)
            .bind(kind.as_str())
            .execute(&mut *tx)
            .await
            .context("pointing the requested Rendition at its bytes")?;
            sqlx::query("DELETE FROM stored_object WHERE sha256 = $1::bytea::sha256_digest")
                .bind(&old_sha[..])
                .execute(&mut *tx)
                .await
                .context("removing the replaced generic stored object")?;
        }
        tx.commit()
            .await
            .context("committing the requested Rendition replacement")
    }

    async fn advance_sequences(&self) -> Result<()> {
        for (table, max) in [
            ("designer", self.counts.designers),
            ("collection", self.counts.collections),
            ("image_collection", self.counts.image_collections),
            ("image", self.counts.images),
            ("city", CITY_COUNT),
        ] {
            sqlx::query("SELECT setval(pg_get_serial_sequence($1::text, 'id'), $2::bigint, true)")
                .bind(table)
                .bind(max)
                .execute(self.pool)
                .await
                .with_context(|| format!("advancing the {table} id sequence"))?;
        }
        Ok(())
    }

    // Only statistics are needed: the seed leaves no dead tuples to reclaim,
    // and VACUUM's full scan of every table and index dominates at scale.
    async fn analyze(&self) -> Result<()> {
        sqlx::query("ANALYZE")
            .execute(self.pool)
            .await
            .context("analysing the seeded catalogue")?;
        Ok(())
    }

    async fn verify_counts(&self) -> Result<()> {
        let (designers, collections, image_collections, images, renditions, stored_objects): (
            i64,
            i64,
            i64,
            i64,
            i64,
            i64,
        ) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM designer),
                (SELECT count(*) FROM collection),
                (SELECT count(*) FROM image_collection),
                (SELECT count(*) FROM image),
                (SELECT count(*) FROM rendition),
                (SELECT count(*) FROM stored_object)",
        )
        .fetch_one(self.pool)
        .await
        .context("counting the seeded catalogue")?;
        if (designers, collections, image_collections, images)
            != (
                self.counts.designers,
                self.counts.collections,
                self.counts.image_collections,
                self.counts.images,
            )
            || renditions != images * 2
            || stored_objects != images * 2
        {
            bail!(
                "the seeded catalogue has {designers} Designers, {collections} Collections, \
                 {image_collections} Image Collections, {images} Images, {renditions} Renditions \
                 and {stored_objects} stored objects; expected {:?}",
                self.counts
            );
        }
        Ok(())
    }

    async fn verify_collection_covers(&self) -> Result<()> {
        let mismatches: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
            r"
        WITH sampled AS (
            (SELECT id FROM collection ORDER BY id LIMIT 20)
            UNION
            (SELECT id FROM collection ORDER BY id DESC LIMIT 20)
            UNION
            (SELECT collection_id FROM collection_hidden LIMIT 20)
            UNION
            (SELECT id FROM collection WHERE merged_into_id IS NOT NULL LIMIT 20)
            UNION
            (SELECT id FROM collection
              ORDER BY md5(id::text || ':cover:' || $1::text) LIMIT 160)
        )
        SELECT c.id, collection_cover(c.id), collection_cover_rule(c.id)
          FROM collection c
         WHERE c.id IN (SELECT id FROM sampled)
           AND collection_cover(c.id) IS DISTINCT FROM collection_cover_rule(c.id)
         LIMIT 10
        ",
        )
        .bind(self.seed)
        .fetch_all(self.pool)
        .await
        .context("comparing stored Collection Covers with the rule")?;
        if !mismatches.is_empty() {
            bail!("some stored Collection Covers disagree with the Cover rule: {mismatches:?}");
        }
        Ok(())
    }

    async fn verify_designer_covers(&self) -> Result<()> {
        let mismatches: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
            r"
        WITH RECURSIVE sampled AS (
            (SELECT id FROM designer ORDER BY id LIMIT 10)
            UNION
            (SELECT id FROM designer ORDER BY id DESC LIMIT 10)
            UNION
            (SELECT designer_id FROM designer_hidden LIMIT 10)
            UNION
            (SELECT id FROM designer WHERE merged_into_id IS NOT NULL LIMIT 10)
            UNION
            (SELECT id FROM designer
              ORDER BY md5(id::text || ':designer-cover:' || $1::text) LIMIT 40)
        ),
        chain (origin, id, merged_into_id) AS (
            SELECT s.id, d.id, d.merged_into_id
              FROM sampled s
              JOIN designer d ON d.id = s.id
            UNION
            SELECT ch.origin, d.id, d.merged_into_id
              FROM chain ch
              JOIN designer d ON d.id = ch.merged_into_id
        ),
        designers (origin, id) AS (
            SELECT ch.origin, ch.id
              FROM chain ch
             WHERE ch.merged_into_id IS NULL
               AND designer_visible(ch.origin)
            UNION ALL
            SELECT ds.origin, d.id
              FROM designer d
              JOIN designers ds ON d.merged_into_id = ds.id
        ),
        collections (origin, id, merged_into_id, season_year, season_term) AS (
            SELECT ds.origin, c.id, c.merged_into_id, c.season_year, c.season_term
              FROM designers ds
              JOIN collection c ON c.designer_id = ds.id
            UNION
            SELECT col.origin, c.id, c.merged_into_id, c.season_year, c.season_term
              FROM collections col
              JOIN collection c ON c.id = col.merged_into_id
        ),
        ranked AS (
            SELECT origin, id,
                   row_number() OVER (
                       PARTITION BY origin
                       ORDER BY season_year DESC, season_term DESC, id DESC
                   ) AS rn
              FROM collections
             WHERE merged_into_id IS NULL
        ),
        covers AS (
            SELECT origin, rn, collection_cover_rule(id) AS image_id
              FROM ranked
        ),
        expected AS (
            SELECT DISTINCT ON (origin) origin, image_id
              FROM covers
             WHERE image_id IS NOT NULL
             ORDER BY origin, rn
        )
        SELECT s.id, designer_cover(s.id), e.image_id
          FROM sampled s
          LEFT JOIN expected e ON e.origin = s.id
         WHERE designer_cover(s.id) IS DISTINCT FROM e.image_id
         LIMIT 10
        ",
        )
        .bind(self.seed)
        .fetch_all(self.pool)
        .await
        .context("comparing Designer Covers with the rule")?;
        if !mismatches.is_empty() {
            bail!("some Designer Covers disagree with the Cover rule: {mismatches:?}");
        }
        Ok(())
    }

    async fn read_distribution(&self) -> Result<Distribution> {
        sqlx::query_as(DISTRIBUTION_QUERY)
            .fetch_one(self.pool)
            .await
            .context("reading the catalogue distribution")
    }

    async fn verify_distribution(&self) -> Result<()> {
        let stats = self.read_distribution().await?;

        let expected_min = if self.counts.images >= 20 * self.counts.image_collections {
            20
        } else {
            (self.counts.images / self.counts.image_collections).max(1)
        };
        if stats.images_per_ic_min < expected_min || stats.images_per_ic_max > 400 {
            bail!(
                "Images per Image Collection range {}/{}, expected {expected_min} to 400",
                stats.images_per_ic_min,
                stats.images_per_ic_max
            );
        }
        if stats.cities != i64::try_from(CITY_PAIRS.len()).expect("the City list fits i64") {
            bail!("the catalogue has {} Cities, expected 54", stats.cities);
        }
        if stats.season_min < 1989 || stats.season_max > 2027 {
            bail!(
                "Season range {}..{} is outside 1989..2027",
                stats.season_min,
                stats.season_max
            );
        }
        if self.counts.collections >= 1000 && (stats.season_min != 1989 || stats.season_max != 2027)
        {
            bail!(
                "Season range {}..{} misses 1989 or 2027",
                stats.season_min,
                stats.season_max
            );
        }
        if self.counts.designers >= 100 {
            for (name, share) in [
                ("hidden Designers", stats.hidden_designer_share),
                ("hidden Collections", stats.hidden_collection_share),
                (
                    "hidden Image Collections",
                    stats.hidden_image_collection_share,
                ),
                ("hidden Images", stats.hidden_image_share),
                ("merged Designers", stats.merged_designer_share),
                ("merged Collections", stats.merged_collection_share),
                ("unlisted Images", stats.unlisted_image_share),
            ] {
                if !(0.005..=0.1).contains(&share) {
                    bail!("{name} share is {share:.3}, expected a few percent");
                }
            }
        }

        println!(
            "seeded catalogue: Image Collections per Designer max {}, median {:.0}; \
             Images per Image Collection min {}, median {:.0}, max {}; \
             Seasons {}..{}; {} Cities; \
             hidden Designers {:.1}%, Collections {:.1}%, Image Collections {:.1}%, Images {:.1}%; \
             merged Designers {:.1}%, Collections {:.1}%; unlisted Images {:.1}%",
            stats.ic_per_designer_max,
            stats.ic_per_designer_median,
            stats.images_per_ic_min,
            stats.images_per_ic_median,
            stats.images_per_ic_max,
            stats.season_min,
            stats.season_max,
            stats.cities,
            stats.hidden_designer_share * 100.0,
            stats.hidden_collection_share * 100.0,
            stats.hidden_image_collection_share * 100.0,
            stats.hidden_image_share * 100.0,
            stats.merged_designer_share * 100.0,
            stats.merged_collection_share * 100.0,
            stats.unlisted_image_share * 100.0,
        );
        Ok(())
    }
}

async fn seed_admin(pool: &PgPool) -> Result<i64> {
    sqlx::query_scalar(
        r"
        INSERT INTO admin (login, password_hash)
        VALUES (
            'bench',
            '$argon2id$v=19$m=65536,t=3,p=4$' || md5('bench-salt') || '$' || md5('bench-hash')
        )
        RETURNING id
        ",
    )
    .fetch_one(pool)
    .await
    .context("seeding the bench Admin")
}

#[derive(Debug)]
struct SeedTarget<'a> {
    pool: &'a PgPool,
    seed: i64,
    scale: f64,
    counts: Counts,
    s3: &'a aws_sdk_s3::Client,
    bucket: &'a str,
}

async fn seed_catalogue(target: SeedTarget<'_>) -> Result<Counts> {
    let SeedTarget {
        pool,
        seed,
        scale,
        counts,
        s3,
        bucket,
    } = target;
    let seed_text = seed.to_string();
    for table in [
        "designer",
        "collection",
        "collection_city",
        "image_collection",
        "image",
        "stored_object",
        "rendition",
        "collection_cover",
        "designer_hidden",
        "collection_hidden",
        "image_collection_hidden",
        "image_hidden",
    ] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {table} SET (autovacuum_enabled = false)"
        )))
        .execute(pool)
        .await
        .with_context(|| format!("disabling autovacuum on {table} during the seed"))?;
    }
    let source_id = seed_source(pool).await?;
    let admin_id = seed_admin(pool).await?;
    let shape = Shape::new(seed, scale, counts)?;
    let catalogue = Catalogue {
        pool,
        seed,
        seed_text: &seed_text,
        source_id,
        admin_id,
        shape: &shape,
        counts,
        s3,
        bucket,
    };
    catalogue.seed_designers().await?;
    catalogue.merge_designers().await?;
    catalogue.seed_collections().await?;
    catalogue.seed_cities().await?;
    catalogue.seed_collection_cities().await?;
    catalogue.merge_collections().await?;
    catalogue.seed_image_collections().await?;
    catalogue.hide_records().await?;
    catalogue.seed_images().await?;
    catalogue.seed_stored_objects().await?;
    catalogue.analyze_before_renditions().await?;
    catalogue.hide_all_collections().await?;
    catalogue.hide_all_image_collections().await?;
    catalogue.seed_renditions().await?;
    catalogue.restore_hidden_image_collections().await?;
    catalogue.restore_hidden_collections().await?;
    catalogue.replace_requested_renditions().await?;
    catalogue.advance_sequences().await?;
    catalogue.analyze().await?;
    catalogue.verify_counts().await?;
    catalogue.verify_collection_covers().await?;
    catalogue.verify_designer_covers().await?;
    catalogue.verify_distribution().await?;
    Ok(counts)
}

fn bench_key(seed: i64) -> String {
    hex(&Sha256::digest(format!("{seed}:bench-key").as_bytes()))
}

async fn seed_client(pool: &PgPool, seed: i64) -> Result<String> {
    let key = bench_key(seed);
    let hash = Sha256::digest(key.as_bytes());
    let client_id: i64 =
        sqlx::query_scalar("INSERT INTO client (name) VALUES ('bench') RETURNING id")
            .fetch_one(pool)
            .await
            .context("seeding the bench Client")?;
    sqlx::query(
        "INSERT INTO api_key (client_id, key_hash, prefix)
         VALUES ($1, $2::sha256_digest, $3::text)",
    )
    .bind(client_id)
    .bind(hash.to_vec())
    .bind(&key[..8])
    .execute(pool)
    .await
    .context("issuing the bench API key")?;
    Ok(key)
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(text, "{byte:02x}").expect("writing to a String cannot fail");
    }
    text
}

/// Cargo's target directory for a build in `repo`: `CARGO_TARGET_DIR`, taken
/// relative to `repo` when relative, or `repo/target`.
fn cargo_target_dir(repo: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map_or_else(
            || repo.join("target"),
            |path| {
                if path.is_absolute() {
                    path
                } else {
                    repo.join(path)
                }
            },
        )
}

async fn build_api(repo: &Path, target_dir: Option<&Path>) -> Result<PathBuf> {
    let mut command = Command::new("cargo");
    command
        .current_dir(repo)
        .args(["build", "--release", "-p", "runway-api"])
        .env("SQLX_OFFLINE", "true");
    if let Some(target_dir) = target_dir {
        command.env("CARGO_TARGET_DIR", target_dir);
    }
    let status = command.status().await.with_context(|| {
        format!(
            "running cargo build --release -p runway-api in {}",
            repo.display()
        )
    })?;
    if !status.success() {
        bail!(
            "cargo build --release -p runway-api in {} failed: {status}",
            repo.display()
        );
    }
    let target = target_dir.map_or_else(|| cargo_target_dir(repo), Path::to_path_buf);
    let binary = target.join("release").join("runway-api");
    let metadata = tokio::fs::metadata(&binary)
        .await
        .with_context(|| format!("reading the release binary at {}", binary.display()))?;
    if !metadata.is_file() {
        bail!("the release binary is missing at {}", binary.display());
    }
    Ok(binary)
}

/// What `Api::start` needs to launch `runway-api` against the bench resources.
#[derive(Debug)]
struct ApiStart<'a> {
    binary: &'a Path,
    services: &'a Services,
    db_url: &'a str,
    bucket: &'a str,
}

#[derive(Debug, Clone, Copy, Default)]
struct RequestLogTotals {
    requests: u64,
    clock_reads: u64,
}

#[derive(Debug, Clone, Default)]
struct RequestLog {
    totals: Arc<Mutex<RequestLogTotals>>,
}

impl RequestLog {
    fn record(&self, clock_reads: u64) {
        let mut totals = self
            .totals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        totals.requests += 1;
        totals.clock_reads = totals.clock_reads.saturating_add(clock_reads);
    }

    fn totals(&self) -> RequestLogTotals {
        *self
            .totals
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn wait_for_requests(&self, expected: u64) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let seen = self.totals().requests;
            if seen >= expected {
                return Ok(());
            }
            if Instant::now() >= deadline {
                bail!("runway-api logged {seen} requests, expected {expected}");
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[derive(Debug)]
struct Api {
    child: Child,
    base_url: String,
    log: RequestLog,
    log_reader: tokio::task::JoinHandle<()>,
}

impl Api {
    async fn start(settings: &ApiStart<'_>) -> Result<Self> {
        let port = free_port().await?;
        let admin_port = free_port().await?;
        let base_url = format!("http://127.0.0.1:{port}");
        let mut command = Command::new(settings.binary);
        command
            .env_clear()
            .env("DATABASE_URL", settings.db_url)
            .env("RUNWAY_S3_ENDPOINT", &settings.services.s3_endpoint)
            .env("RUNWAY_S3_REGION", "us-east-1")
            .env("RUNWAY_S3_BUCKET", settings.bucket)
            .env("RUNWAY_S3_ACCESS_KEY_ID", &settings.services.access_key)
            .env(
                "RUNWAY_S3_SECRET_ACCESS_KEY",
                settings.services.secret_key.expose_secret(),
            )
            .env("RUNWAY_API_LISTEN", format!("127.0.0.1:{port}"))
            .env("RUNWAY_ADMIN_LISTEN", format!("127.0.0.1:{admin_port}"))
            .env("RUNWAY_API_PUBLIC_URL", &base_url)
            .env("RUNWAY_API_CORS_ORIGINS", "")
            .env("RUST_LOG", "warn,runway_api::request=info")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        let mut child = command.spawn().context("starting runway-api")?;
        let stdout = child.stdout.take().context("capturing runway-api stdout")?;
        let log = RequestLog::default();
        let reader_log = log.clone();
        let log_reader = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(value) = serde_json::from_str::<serde_json::Value>(&line) else {
                    continue;
                };
                let fields = &value["fields"];
                if fields["step"] == "request" {
                    let clock_reads = fields["clock_reads"].as_u64().unwrap_or(0);
                    reader_log.record(clock_reads);
                }
            }
        });
        let client = Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .context("building the readiness client")?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().context("reading runway-api status")? {
                log_reader.abort();
                bail!("runway-api exited before it was ready: {status}");
            }
            let ready = match client
                .get(format!("{base_url}/v1/openapi.json"))
                .send()
                .await
            {
                Ok(response) if response.status().is_success() => response.bytes().await.is_ok(),
                _ => false,
            };
            if ready {
                log.wait_for_requests(1).await?;
                return Ok(Self {
                    child,
                    base_url,
                    log,
                    log_reader,
                });
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                log_reader.abort();
                bail!("runway-api did not become ready at {base_url}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    fn pid(&self) -> Result<u32> {
        self.child.id().context("runway-api has no process id")
    }

    async fn stop(mut self) -> Result<()> {
        let stopped = self.child.kill().await.context("stopping runway-api");
        let _ = self.log_reader.await;
        stopped
    }
}

async fn free_port() -> Result<u16> {
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .context("finding a free loopback port")?;
    Ok(listener
        .local_addr()
        .context("reading the free loopback port")?
        .port())
}

/// The Catalogue API variants the Benchmark measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Variant {
    DesignersFirstPage,
    DesignersDeepPage,
    DesignersSearchFirstPage,
    DesignersSearchDeepPage,
    CollectionsFirstPage,
    CollectionsDeepPage,
    ImageCollectionImagesFirstPage,
    ImageCollectionImagesDeepPage,
    ImagesNewestFirstPage,
    ImagesNewestDeepPage,
    ImagesShuffledFirstPage,
    ImagesShuffledDeepPage,
    ImagesFilterDesigner,
    ImagesFilterSeason,
    ImagesFilterCategory,
    ImagesFilterGender,
    ImagesFilterCity,
    ImagesFilterKind,
    ImagesBatch,
    DesignerDetail,
    CollectionDetail,
    ImageDetail,
    Seasons,
    Cities,
    RenditionThumbnail,
    RenditionFull,
    RenditionConditional,
}

impl Variant {
    fn list() -> [Self; 27] {
        [
            Self::DesignersFirstPage,
            Self::DesignersDeepPage,
            Self::DesignersSearchFirstPage,
            Self::DesignersSearchDeepPage,
            Self::CollectionsFirstPage,
            Self::CollectionsDeepPage,
            Self::ImageCollectionImagesFirstPage,
            Self::ImageCollectionImagesDeepPage,
            Self::ImagesNewestFirstPage,
            Self::ImagesNewestDeepPage,
            Self::ImagesShuffledFirstPage,
            Self::ImagesShuffledDeepPage,
            Self::ImagesFilterDesigner,
            Self::ImagesFilterSeason,
            Self::ImagesFilterCategory,
            Self::ImagesFilterGender,
            Self::ImagesFilterCity,
            Self::ImagesFilterKind,
            Self::ImagesBatch,
            Self::DesignerDetail,
            Self::CollectionDetail,
            Self::ImageDetail,
            Self::Seasons,
            Self::Cities,
            Self::RenditionThumbnail,
            Self::RenditionFull,
            Self::RenditionConditional,
        ]
    }

    fn expected_status(self) -> u16 {
        if matches!(self, Self::RenditionConditional) {
            304
        } else {
            200
        }
    }

    fn status_matches(self, status: u16) -> bool {
        status == self.expected_status()
    }

    fn is_rendition(self) -> bool {
        matches!(
            self,
            Self::RenditionThumbnail | Self::RenditionFull | Self::RenditionConditional
        )
    }

    fn deep_base(self) -> Option<Self> {
        Some(match self {
            Self::DesignersDeepPage => Self::DesignersFirstPage,
            Self::DesignersSearchDeepPage => Self::DesignersSearchFirstPage,
            Self::CollectionsDeepPage => Self::CollectionsFirstPage,
            Self::ImageCollectionImagesDeepPage => Self::ImageCollectionImagesFirstPage,
            Self::ImagesNewestDeepPage => Self::ImagesNewestFirstPage,
            Self::ImagesShuffledDeepPage => Self::ImagesShuffledFirstPage,
            _ => return None,
        })
    }

    fn name(self, context: &MeasurementContext<'_>) -> String {
        let filters = context.filters;
        let deep = DEEP_PAGE_DEPTH;
        match self {
            Self::DesignersFirstPage => "GET /v1/designers (first page)".to_string(),
            Self::DesignersDeepPage => {
                format!("GET /v1/designers (deep page, depth {deep})")
            }
            Self::DesignersSearchFirstPage => {
                format!("GET /v1/designers?q={} (first page)", filters.q)
            }
            Self::DesignersSearchDeepPage => {
                format!(
                    "GET /v1/designers?q={} (deep page, depth {deep})",
                    filters.q
                )
            }
            Self::CollectionsFirstPage => "GET /v1/collections (first page)".to_string(),
            Self::CollectionsDeepPage => {
                format!("GET /v1/collections (deep page, depth {deep})")
            }
            Self::ImageCollectionImagesFirstPage => format!(
                "GET /v1/image-collections/{}/images (first page)",
                filters.image_collection
            ),
            Self::ImageCollectionImagesDeepPage => format!(
                "GET /v1/image-collections/{}/images (deep page, depth {deep})",
                filters.image_collection
            ),
            Self::ImagesNewestFirstPage => "GET /v1/images?order=newest (first page)".to_string(),
            Self::ImagesNewestDeepPage => {
                format!("GET /v1/images?order=newest (deep page, depth {deep})")
            }
            Self::ImagesShuffledFirstPage => format!(
                "GET /v1/images?order=shuffle&seed={} (first page)",
                context.seed
            ),
            Self::ImagesShuffledDeepPage => format!(
                "GET /v1/images?order=shuffle&seed={} (deep page, depth {deep})",
                context.seed
            ),
            Self::ImagesFilterDesigner => {
                format!("GET /v1/images?designer={}", filters.designer)
            }
            Self::ImagesFilterSeason => format!(
                "GET /v1/images?season_year={}&season_term={}",
                filters.season_year, filters.season_term
            ),
            Self::ImagesFilterCategory => {
                format!("GET /v1/images?category={}", filters.category)
            }
            Self::ImagesFilterGender => {
                format!("GET /v1/images?gender={}", filters.gender)
            }
            Self::ImagesFilterCity => {
                format!("GET /v1/images?city={}", filters.city)
            }
            Self::ImagesFilterKind => format!("GET /v1/images?kind={}", filters.kind),
            Self::ImagesBatch => format!("GET /v1/images/batch ({} ids)", filters.batch_ids.len()),
            Self::DesignerDetail => "GET /v1/designers/{id}".to_string(),
            Self::CollectionDetail => "GET /v1/collections/{id}".to_string(),
            Self::ImageDetail => "GET /v1/images/{id}".to_string(),
            Self::Seasons => "GET /v1/seasons".to_string(),
            Self::Cities => "GET /v1/cities".to_string(),
            Self::RenditionThumbnail => "GET /v1/renditions/{sha256} (thumbnail)".to_string(),
            Self::RenditionFull => "GET /v1/renditions/{sha256} (full)".to_string(),
            Self::RenditionConditional => {
                "GET /v1/renditions/{sha256} (If-None-Match, 304)".to_string()
            }
        }
    }

    fn list_request_path(
        self,
        context: &MeasurementContext<'_>,
        cursor: Option<&str>,
        page_size: Option<i64>,
    ) -> String {
        let filters = context.filters;
        let base = self.deep_base().unwrap_or(self);
        let mut pairs: Vec<(&str, String)> = Vec::new();
        let path = match base {
            Self::DesignersFirstPage => "/v1/designers".to_string(),
            Self::DesignersSearchFirstPage => {
                pairs.push(("q", filters.q.clone()));
                "/v1/designers".to_string()
            }
            Self::CollectionsFirstPage => "/v1/collections".to_string(),
            Self::ImageCollectionImagesFirstPage => {
                format!("/v1/image-collections/{}/images", filters.image_collection)
            }
            Self::ImagesNewestFirstPage => {
                pairs.push(("order", "newest".to_string()));
                "/v1/images".to_string()
            }
            Self::ImagesShuffledFirstPage => {
                pairs.push(("order", "shuffle".to_string()));
                pairs.push(("seed", context.seed.to_string()));
                "/v1/images".to_string()
            }
            Self::ImagesFilterDesigner => {
                pairs.push(("order", "newest".to_string()));
                pairs.push(("designer", filters.designer.to_string()));
                "/v1/images".to_string()
            }
            Self::ImagesFilterSeason => {
                pairs.push(("order", "newest".to_string()));
                pairs.push(("season_year", filters.season_year.to_string()));
                pairs.push(("season_term", filters.season_term.clone()));
                "/v1/images".to_string()
            }
            Self::ImagesFilterCategory => {
                pairs.push(("order", "newest".to_string()));
                pairs.push(("category", filters.category.clone()));
                "/v1/images".to_string()
            }
            Self::ImagesFilterGender => {
                pairs.push(("order", "newest".to_string()));
                pairs.push(("gender", filters.gender.clone()));
                "/v1/images".to_string()
            }
            Self::ImagesFilterCity => {
                pairs.push(("order", "newest".to_string()));
                pairs.push(("city", filters.city.to_string()));
                "/v1/images".to_string()
            }
            Self::ImagesFilterKind => {
                pairs.push(("order", "newest".to_string()));
                pairs.push(("kind", filters.kind.clone()));
                "/v1/images".to_string()
            }
            _ => unreachable!("only list variants have a list path"),
        };
        path_with_pairs(ListPath {
            path: &path,
            pairs,
            page: PagePosition { cursor, page_size },
        })
    }

    fn url(self, context: &MeasurementContext<'_>, request: u64) -> String {
        if let Some(path) = context.deep.get(&self) {
            return format!("{}{path}", context.base_url);
        }
        let base = context.base_url;
        match self {
            Self::DesignersFirstPage
            | Self::DesignersSearchFirstPage
            | Self::CollectionsFirstPage
            | Self::ImageCollectionImagesFirstPage
            | Self::ImagesNewestFirstPage
            | Self::ImagesShuffledFirstPage
            | Self::ImagesFilterDesigner
            | Self::ImagesFilterSeason
            | Self::ImagesFilterCategory
            | Self::ImagesFilterGender
            | Self::ImagesFilterCity
            | Self::ImagesFilterKind => {
                let path = self.list_request_path(context, None, None);
                format!("{base}{path}")
            }
            Self::DesignerDetail => format!(
                "{base}/v1/designers/{}",
                pick_designer(context.seed, request, context.designer_ids)
            ),
            Self::CollectionDetail => format!(
                "{base}/v1/collections/{}",
                context.filters.collection_targets
                    [usize::try_from(request).expect("the request index fits usize")]
            ),
            Self::ImageDetail => format!(
                "{base}/v1/images/{}",
                context.filters.image_targets
                    [usize::try_from(request).expect("the request index fits usize")]
            ),
            Self::ImagesBatch => {
                let ids = context
                    .filters
                    .batch_ids
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",");
                url_with_pairs(base, "/v1/images/batch", &[("ids", ids)])
            }
            Self::Seasons => format!("{base}/v1/seasons"),
            Self::Cities => format!("{base}/v1/cities"),
            Self::RenditionThumbnail => {
                format!("{base}/v1/renditions/{}", context.filters.thumbnail_sha)
            }
            Self::RenditionFull | Self::RenditionConditional => {
                format!("{base}/v1/renditions/{}", context.filters.full_sha)
            }
            _ => unreachable!("deep variants are resolved before measuring"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PagePosition<'a> {
    cursor: Option<&'a str>,
    page_size: Option<i64>,
}

#[derive(Debug)]
struct ListPath<'a> {
    path: &'a str,
    pairs: Vec<(&'a str, String)>,
    page: PagePosition<'a>,
}

fn path_with_pairs(request: ListPath<'_>) -> String {
    let ListPath { path, pairs, page } = request;
    let mut pairs = pairs;
    if let Some(cursor) = page.cursor {
        pairs.push(("cursor", cursor.to_string()));
    }
    if let Some(page_size) = page.page_size {
        pairs.push(("page_size", page_size.to_string()));
    }
    let mut url = reqwest::Url::parse(&format!("http://bench.invalid{path}"))
        .expect("the fixed path is a valid URL");
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in &pairs {
            query.append_pair(key, value);
        }
    }
    format!(
        "{}{}",
        url.path(),
        url.query().map_or(String::new(), |q| format!("?{q}"))
    )
}

fn url_with_pairs(base_url: &str, path: &str, pairs: &[(&str, String)]) -> String {
    let mut url = reqwest::Url::parse(&format!("{base_url}{path}"))
        .expect("the API URL with a fixed path is valid");
    {
        let mut query = url.query_pairs_mut();
        for (key, value) in pairs {
            query.append_pair(key, value);
        }
    }
    url.to_string()
}

/// The seeded filter values, detail targets and object digests the variants
/// request.
#[derive(Debug, Clone)]
struct FilterValues {
    q: String,
    designer: i64,
    season_year: i16,
    season_term: String,
    category: String,
    gender: String,
    city: i32,
    kind: String,
    image_collection: i64,
    thumbnail_sha: String,
    full_sha: String,
    batch_ids: Vec<i64>,
    collection_targets: Vec<i64>,
    image_targets: Vec<i64>,
}

fn seeded_index(seed: i64, label: &str, len: usize) -> usize {
    let digest = Sha256::digest(format!("{seed}:{label}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let len = u64::try_from(len).expect("a non-empty choice list fits in u64");
    usize::try_from(u64::from_be_bytes(bytes) % len).expect("the index fits in usize")
}

#[derive(Debug, Clone, Copy)]
struct PickId<'a> {
    seed: i64,
    label: &'a str,
    request: u64,
    count: i64,
}

fn pick_id(pick: PickId<'_>) -> i64 {
    let PickId {
        seed,
        label,
        request,
        count,
    } = pick;
    let digest = Sha256::digest(format!("{seed}:{label}:{request}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let count = u64::try_from(count).expect("the seeded count is positive");
    let picked = (u64::from_be_bytes(bytes) % count) + 1;
    i64::try_from(picked).expect("the picked id fits in i64")
}

fn pick_designer(seed: i64, request: u64, designer_ids: &[i64]) -> i64 {
    let digest = Sha256::digest(format!("{seed}:designer:{request}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let count = u64::try_from(designer_ids.len()).expect("the Designer list fits in u64");
    let index =
        usize::try_from(u64::from_be_bytes(bytes) % count).expect("the index fits in usize");
    designer_ids[index]
}

fn pick_rendition_image(seed: i64, images: i64) -> i64 {
    pick_id(PickId {
        seed,
        label: "rendition-image",
        request: 0,
        count: images,
    })
}

async fn visible_image_id(pool: &PgPool, candidate: i64) -> Result<i64> {
    if let Some(id) = sqlx::query_scalar(
        "SELECT id FROM image WHERE id >= $1 AND image_visible(id) ORDER BY id LIMIT 1",
    )
    .bind(candidate)
    .fetch_optional(pool)
    .await
    .context("finding a visible Image at or after the candidate")?
    {
        return Ok(id);
    }
    sqlx::query_scalar("SELECT id FROM image WHERE image_visible(id) ORDER BY id LIMIT 1")
        .fetch_one(pool)
        .await
        .context("finding the first visible Image")
}

async fn visible_collection_id(pool: &PgPool, candidate: i64) -> Result<i64> {
    if let Some(id) = sqlx::query_scalar(
        "SELECT id FROM collection
          WHERE merged_into_id IS NULL AND id >= $1 AND collection_visible(id)
          ORDER BY id LIMIT 1",
    )
    .bind(candidate)
    .fetch_optional(pool)
    .await
    .context("finding a visible Collection at or after the candidate")?
    {
        return Ok(id);
    }
    sqlx::query_scalar(
        "SELECT id FROM collection
          WHERE merged_into_id IS NULL AND collection_visible(id)
          ORDER BY id LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .context("finding the first visible Collection")
}

async fn visible_image_collection_id(pool: &PgPool, candidate: i64) -> Result<i64> {
    if let Some(id) = sqlx::query_scalar(
        "SELECT id FROM image_collection
          WHERE id >= $1 AND image_collection_visible(id)
          ORDER BY id LIMIT 1",
    )
    .bind(candidate)
    .fetch_optional(pool)
    .await
    .context("finding a visible Image Collection at or after the candidate")?
    {
        return Ok(id);
    }
    sqlx::query_scalar(
        "SELECT id FROM image_collection WHERE image_collection_visible(id) ORDER BY id LIMIT 1",
    )
    .fetch_one(pool)
    .await
    .context("finding the first visible Image Collection")
}

async fn pick_visible_rendition_image(pool: &PgPool, seed: i64, counts: Counts) -> Result<i64> {
    visible_image_id(pool, pick_rendition_image(seed, counts.images)).await
}

fn seeded_batch_ids(seed: i64, images: i64) -> Vec<i64> {
    let available = u64::try_from(images).unwrap_or(1).max(1);
    let target = usize::try_from(available)
        .unwrap_or(BATCH_SIZE)
        .min(BATCH_SIZE);
    let mut ids = Vec::with_capacity(target);
    let mut chosen = HashSet::with_capacity(target);
    let mut attempt = 0u64;
    while ids.len() < target {
        let digest = Sha256::digest(format!("{seed}:batch:{attempt}").as_bytes());
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(&digest[..8]);
        let picked = (u64::from_be_bytes(bytes) % available) + 1;
        let picked = i64::try_from(picked).expect("the picked Image id fits in i64");
        if chosen.insert(picked) {
            ids.push(picked);
        }
        attempt += 1;
    }
    ids
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenditionKind {
    Thumbnail,
    Full,
}

impl RenditionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumbnail",
            Self::Full => "full",
        }
    }

    fn dimensions(self) -> (i32, i32) {
        match self {
            Self::Thumbnail => (300, 450),
            Self::Full => (1200, 1800),
        }
    }

    fn size(self, seed: i64, image_id: i64) -> usize {
        let digest = Sha256::digest(
            format!("{seed}:rendition-size:{}:{image_id}", self.as_str()).as_bytes(),
        );
        let variation = usize::from(digest[0]);
        match self {
            Self::Thumbnail => 24_000 + variation * 64,
            Self::Full => 245_000 + variation * 32,
        }
    }
}

fn rendition_bytes(seed: i64, image_id: i64, kind: RenditionKind) -> Vec<u8> {
    let size = kind.size(seed, image_id);
    let mut block =
        Sha256::digest(format!("{seed}:rendition-bytes:{}:{image_id}", kind.as_str()).as_bytes())
            .to_vec();
    let mut bytes = Vec::with_capacity(size);
    while bytes.len() < size {
        bytes.extend_from_slice(&block);
        block = Sha256::digest(&block).to_vec();
    }
    bytes.truncate(size);
    bytes
}

fn rendition_sha256_hex(seed: i64, image_id: i64, kind: RenditionKind) -> String {
    hex(&Sha256::digest(rendition_bytes(seed, image_id, kind)))
}

async fn detail_targets(pool: &PgPool, seed: i64, counts: Counts) -> Result<(Vec<i64>, Vec<i64>)> {
    let request_count = usize::try_from(WARMUP_REQUESTS + MEASURED_REQUESTS)
        .expect("the fixed request count fits usize");
    let mut collection_targets = Vec::with_capacity(request_count);
    let mut image_targets = Vec::with_capacity(request_count);
    for request in 0..WARMUP_REQUESTS + MEASURED_REQUESTS {
        let candidate = pick_id(PickId {
            seed,
            label: "collection",
            request,
            count: counts.collections,
        });
        collection_targets.push(visible_collection_id(pool, candidate).await?);
        let candidate = pick_id(PickId {
            seed,
            label: "image",
            request,
            count: counts.images,
        });
        image_targets.push(visible_image_id(pool, candidate).await?);
    }
    Ok((collection_targets, image_targets))
}

async fn filter_values(
    pool: &PgPool,
    seed: i64,
    counts: Counts,
    designer_ids: &[i64],
) -> Result<FilterValues> {
    let seasons: Vec<(i16, String)> = sqlx::query_as(
        "SELECT DISTINCT season_year, season_term::text
           FROM collection
          WHERE merged_into_id IS NULL AND collection_visible(id)
          ORDER BY season_year, season_term",
    )
    .fetch_all(pool)
    .await
    .context("reading the seeded Seasons")?;
    if seasons.is_empty() {
        bail!("the seeded catalogue has no Seasons");
    }
    let (season_year, season_term) = seasons[seeded_index(seed, "season", seasons.len())].clone();

    let categories: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT category::text FROM collection
          WHERE merged_into_id IS NULL AND collection_visible(id)
          ORDER BY category::text",
    )
    .fetch_all(pool)
    .await
    .context("reading the seeded Categories")?;
    let genders: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT gender::text FROM collection
          WHERE merged_into_id IS NULL AND collection_visible(id)
          ORDER BY gender::text",
    )
    .fetch_all(pool)
    .await
    .context("reading the seeded Genders")?;
    let cities: Vec<i32> = sqlx::query_scalar(
        "SELECT DISTINCT ct.id
           FROM city ct
           JOIN collection_city cc ON cc.city_id = ct.id
           JOIN collection c ON c.id = cc.collection_id
          WHERE c.merged_into_id IS NULL AND collection_visible(c.id)
          ORDER BY ct.id",
    )
    .fetch_all(pool)
    .await
    .context("reading the seeded Cities in use")?;
    let kinds: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT kind::text FROM image_collection
          WHERE image_collection_visible(id)
          ORDER BY kind::text",
    )
    .fetch_all(pool)
    .await
    .context("reading the seeded Image Collection kinds")?;
    if categories.is_empty() || genders.is_empty() || cities.is_empty() || kinds.is_empty() {
        bail!("the seeded catalogue is missing a filter value");
    }

    let designer = pick_designer(seed, 0, designer_ids);
    let designer_name: String = sqlx::query_scalar("SELECT name::text FROM designer WHERE id = $1")
        .bind(designer)
        .fetch_one(pool)
        .await
        .context("reading a seeded Designer's name")?;
    let q = designer_name
        .split_whitespace()
        .next()
        .context("a Designer name has a searchable word")?
        .to_string();

    let image_collection_candidate = pick_id(PickId {
        seed,
        label: "image-collection",
        request: 0,
        count: counts.image_collections,
    });
    let image_collection = visible_image_collection_id(pool, image_collection_candidate).await?;
    let rendition_image = pick_visible_rendition_image(pool, seed, counts).await?;
    let (collection_targets, image_targets) = detail_targets(pool, seed, counts).await?;
    Ok(FilterValues {
        q,
        designer,
        season_year,
        season_term,
        category: categories[seeded_index(seed, "category", categories.len())].clone(),
        gender: genders[seeded_index(seed, "gender", genders.len())].clone(),
        city: cities[seeded_index(seed, "city", cities.len())],
        kind: kinds[seeded_index(seed, "kind", kinds.len())].clone(),
        image_collection,
        thumbnail_sha: rendition_sha256_hex(seed, rendition_image, RenditionKind::Thumbnail),
        full_sha: rendition_sha256_hex(seed, rendition_image, RenditionKind::Full),
        batch_ids: seeded_batch_ids(seed, counts.images),
        collection_targets,
        image_targets,
    })
}

#[derive(Debug, Clone, Copy)]
struct ServerTiming {
    cpu_ms: f64,
    db_ms: f64,
    statements: u64,
}

fn parse_server_timing(value: &str) -> Result<ServerTiming> {
    let mut cpu_ms = None;
    let mut db_ms = None;
    let mut statements = None;
    for part in value.split(',') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("cpu;dur=") {
            let number = rest.split(';').next().context("cpu timing number")?;
            cpu_ms = Some(parse_ms(number)?);
        } else if let Some(rest) = part.strip_prefix("db;dur=") {
            let (number, desc) = rest.split_once(";desc=\"").context("db timing desc")?;
            db_ms = Some(parse_ms(number)?);
            let desc = desc
                .strip_suffix('"')
                .context("closing the db desc quote")?;
            let count = desc
                .split_whitespace()
                .next()
                .context("db statement count")?;
            statements = Some(count.parse::<u64>().context("a whole statement count")?);
        }
    }
    Ok(ServerTiming {
        cpu_ms: cpu_ms.context("Server-Timing has no cpu metric")?,
        db_ms: db_ms.context("Server-Timing has no db metric")?,
        statements: statements.context("Server-Timing has no db statement count")?,
    })
}

fn parse_ms(number: &str) -> Result<f64> {
    let value: f64 = number
        .parse()
        .with_context(|| format!("not a millisecond number: {number:?}"))?;
    if !value.is_finite() || value < 0.0 {
        bail!("invalid millisecond number: {number:?}");
    }
    Ok(value)
}

/// The client, API address, key and catalogue the variants are measured against.
#[derive(Debug)]
struct MeasurementContext<'a> {
    client: &'a Client,
    base_url: &'a str,
    key: &'a str,
    seed: i64,
    designer_ids: &'a [i64],
    filters: &'a FilterValues,
    deep: HashMap<Variant, String>,
    api_pid: u32,
    postmaster_pid: u32,
    clk_tck: u64,
    log: &'a RequestLog,
}

/// Follow each deep variant's cursor chain the fixed depth, and remember the
/// final page's path and query.
async fn resolve_deep_pages(context: &mut MeasurementContext<'_>) -> Result<()> {
    let deep_variants: Vec<Variant> = Variant::list()
        .into_iter()
        .filter(|variant| variant.deep_base().is_some())
        .collect();
    let mut resolved = Vec::with_capacity(deep_variants.len());
    for variant in deep_variants {
        let base = variant
            .deep_base()
            .context("a deep variant has a base list variant")?;
        let mut path = base.list_request_path(context, None, Some(DEEP_PAGE_SIZE));
        for _ in 0..DEEP_PAGE_DEPTH {
            let url = format!("{}{path}", context.base_url);
            let response = context
                .client
                .get(&url)
                .bearer_auth(context.key)
                .send()
                .await
                .with_context(|| format!("walking cursors for {url}"))?;
            let status = response.status().as_u16();
            if !base.status_matches(status) {
                let body = response.text().await.unwrap_or_default();
                bail!("walking cursors for {url} answered {status}: {body}");
            }
            let body = response
                .bytes()
                .await
                .with_context(|| format!("reading a cursor page from {url}"))?;
            let page: serde_json::Value = serde_json::from_slice(&body)
                .with_context(|| format!("parsing the cursor page from {url}"))?;
            let next = page
                .get("next_cursor")
                .and_then(serde_json::Value::as_str)
                .with_context(|| {
                    format!(
                        "the deep page {} ran out before depth {DEEP_PAGE_DEPTH}",
                        base.name(context)
                    )
                })?;
            path = base.list_request_path(context, Some(next), Some(DEEP_PAGE_SIZE));
        }
        resolved.push((variant, path));
    }
    for (variant, path) in resolved {
        context.deep.insert(variant, path);
    }
    Ok(())
}

async fn measure_variants(context: &MeasurementContext<'_>) -> Result<MeasuredApi> {
    let mut results = Vec::with_capacity(Variant::list().len());
    let mut logged = context.log.totals().requests;
    let mut clock_reads = 0u64;
    for variant in Variant::list() {
        let (result, reads) = measure_variant(context, variant, &mut logged).await?;
        results.push(result);
        clock_reads = clock_reads.saturating_add(reads);
    }
    let measured_requests =
        MEASURED_REQUESTS.saturating_mul(u64::try_from(Variant::list().len()).unwrap_or(0));
    Ok(MeasuredApi {
        results,
        clock_reads_per_request: f64_from(clock_reads) / f64_from(measured_requests),
    })
}

async fn measure_variants_pair(
    working: &MeasurementContext<'_>,
    baseline: &MeasurementContext<'_>,
) -> Result<(MeasuredApi, Vec<VariantResult>)> {
    let mut results = Vec::with_capacity(Variant::list().len());
    let mut baseline_results = Vec::with_capacity(Variant::list().len());
    let mut logged = working.log.totals().requests;
    let mut baseline_logged = baseline.log.totals().requests;
    let mut clock_reads = 0u64;
    for variant in Variant::list() {
        let (baseline_result, _) = measure_variant(baseline, variant, &mut baseline_logged).await?;
        baseline_results.push(baseline_result);
        let (result, reads) = measure_variant(working, variant, &mut logged).await?;
        results.push(result);
        clock_reads = clock_reads.saturating_add(reads);
    }
    let measured_requests =
        MEASURED_REQUESTS.saturating_mul(u64::try_from(Variant::list().len()).unwrap_or(0));
    Ok((
        MeasuredApi {
            results,
            clock_reads_per_request: f64_from(clock_reads) / f64_from(measured_requests),
        },
        baseline_results,
    ))
}

#[expect(
    clippy::cast_precision_loss,
    reason = "request and tick counts are far below f64's exact integer range"
)]
fn f64_from(value: u64) -> f64 {
    value as f64
}

async fn cpu_snapshot(context: &MeasurementContext<'_>) -> Result<(u64, u64)> {
    let api = cpu::process_cpu_ticks(context.api_pid).await?;
    let postgres = cpu::postgres_cpu_ticks(context.postmaster_pid).await?;
    Ok((api, postgres))
}

#[derive(Debug, Clone, Copy)]
struct CpuTicks {
    ticks: u64,
    clk_tck: u64,
    requests: u64,
}

fn cpu_ms_per_request(cpu: CpuTicks) -> f64 {
    f64_from(cpu.ticks) * 1000.0 / (f64_from(cpu.clk_tck) * f64_from(cpu.requests))
}

#[derive(Debug)]
struct TimedRequest {
    cpu_ms: f64,
    db_ms: f64,
    wall_ms: f64,
    statements: u64,
}

fn variant_request(
    context: &MeasurementContext<'_>,
    variant: Variant,
    url: &str,
) -> reqwest::RequestBuilder {
    let mut request = context.client.get(url);
    if !variant.is_rendition() {
        request = request.bearer_auth(context.key);
    }
    if variant == Variant::RenditionConditional {
        request = request.header(
            header::IF_NONE_MATCH,
            format!("\"{}\"", context.filters.full_sha),
        );
    }
    request
}

async fn warm_up(context: &MeasurementContext<'_>, variant: Variant) -> Result<()> {
    let name = variant.name(context);
    let expected = variant.expected_status();
    for request in 0..WARMUP_REQUESTS {
        let url = variant.url(context, request);
        let response = variant_request(context, variant, &url)
            .send()
            .await
            .with_context(|| format!("warming up {name} at {url}"))?;
        let status = response.status().as_u16();
        if !variant.status_matches(status) {
            let body = response.text().await.unwrap_or_default();
            bail!("warming up {name} answered {status}, expected {expected}: {body}");
        }
        response
            .bytes()
            .await
            .with_context(|| format!("reading the warm-up response from {url}"))?;
    }
    Ok(())
}

async fn timed_request(
    context: &MeasurementContext<'_>,
    variant: Variant,
    request: u64,
) -> Result<TimedRequest> {
    let name = variant.name(context);
    let expected = variant.expected_status();
    let url = variant.url(context, request);
    let started = Instant::now();
    let response = variant_request(context, variant, &url)
        .send()
        .await
        .with_context(|| format!("requesting {url}"))?;
    let status = response.status().as_u16();
    let server_timing = response
        .headers()
        .get("server-timing")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let body = response
        .bytes()
        .await
        .with_context(|| format!("reading the response from {url}"))?;
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    if !variant.status_matches(status) {
        bail!(
            "{name} answered {status}, expected {expected}: {}",
            String::from_utf8_lossy(&body)
        );
    }
    let header = server_timing
        .as_deref()
        .with_context(|| format!("{name} has no Server-Timing header"))?;
    let timing =
        parse_server_timing(header).with_context(|| format!("parsing Server-Timing {header:?}"))?;
    Ok(TimedRequest {
        cpu_ms: timing.cpu_ms,
        db_ms: timing.db_ms,
        wall_ms,
        statements: timing.statements,
    })
}

async fn measure_variant(
    context: &MeasurementContext<'_>,
    variant: Variant,
    logged: &mut u64,
) -> Result<(VariantResult, u64)> {
    let name = variant.name(context);
    warm_up(context, variant).await?;
    *logged = logged.saturating_add(WARMUP_REQUESTS);
    context.log.wait_for_requests(*logged).await?;
    let log_before = context.log.totals();
    let (api_before, postgres_before) = cpu_snapshot(context).await?;

    let capacity =
        usize::try_from(MEASURED_REQUESTS).expect("the fixed measured request count fits in usize");
    let mut cpu = Vec::with_capacity(capacity);
    let mut db = Vec::with_capacity(capacity);
    let mut wall = Vec::with_capacity(capacity);
    let mut statements = 0u64;
    for request in 0..MEASURED_REQUESTS {
        let timing = timed_request(context, variant, WARMUP_REQUESTS + request).await?;
        cpu.push(timing.cpu_ms);
        db.push(timing.db_ms);
        wall.push(timing.wall_ms);
        statements += timing.statements;
    }
    *logged = logged.saturating_add(MEASURED_REQUESTS);
    context.log.wait_for_requests(*logged).await?;
    let log_after = context.log.totals();
    let (api_after, postgres_after) = cpu_snapshot(context).await?;
    let clock_reads = log_after.clock_reads.saturating_sub(log_before.clock_reads);
    if clock_reads == 0 {
        bail!("{name} logged no CPU clock reads across {MEASURED_REQUESTS} requests");
    }
    let mean_cpu_ms = cpu.iter().sum::<f64>() / f64_from(MEASURED_REQUESTS);
    let process_cpu_ms = cpu_ms_per_request(CpuTicks {
        ticks: api_after.saturating_sub(api_before),
        clk_tck: context.clk_tck,
        requests: MEASURED_REQUESTS,
    });
    let postgres_cpu_ms = cpu_ms_per_request(CpuTicks {
        ticks: postgres_after.saturating_sub(postgres_before),
        clk_tck: context.clk_tck,
        requests: MEASURED_REQUESTS,
    });
    let statements = u32::try_from(statements).context("the total statement count fits in u32")?;
    let measured_requests =
        u32::try_from(MEASURED_REQUESTS).expect("the fixed measured request count fits in u32");
    let result = VariantResult {
        name,
        cpu: Percentiles::from_values(&mut cpu),
        cpu_mean_ms: mean_cpu_ms,
        process_cpu_per_request_ms: process_cpu_ms,
        unattributed_cpu_per_request_ms: process_cpu_ms - mean_cpu_ms,
        postgres_cpu_per_request_ms: postgres_cpu_ms,
        db: Percentiles::from_values(&mut db),
        wall: Percentiles::from_values(&mut wall),
        statements_per_request: f64::from(statements) / f64::from(measured_requests),
    };
    Ok((result, clock_reads))
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Percentiles {
    p50: f64,
    p95: f64,
    p99: f64,
}

impl Percentiles {
    fn from_values(values: &mut [f64]) -> Self {
        values.sort_by(|a, b| a.partial_cmp(b).unwrap_or(Ordering::Equal));
        Self {
            p50: percentile(values, 0.50),
            p95: percentile(values, 0.95),
            p99: percentile(values, 0.99),
        }
    }
}

#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "percentile input lengths and ranks are far below f64's exact integer range"
)]
fn percentile(sorted: &[f64], fraction: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let rank = (fraction * sorted.len() as f64).ceil() as usize;
    sorted[rank.saturating_sub(1).min(sorted.len() - 1)]
}

#[derive(Debug, Clone, PartialEq)]
struct VariantResult {
    name: String,
    cpu: Percentiles,
    cpu_mean_ms: f64,
    process_cpu_per_request_ms: f64,
    unattributed_cpu_per_request_ms: f64,
    postgres_cpu_per_request_ms: f64,
    db: Percentiles,
    wall: Percentiles,
    statements_per_request: f64,
}

impl VariantResult {
    fn within_budget(&self) -> bool {
        self.cpu.p95 <= CPU_BUDGET_MS && self.db.p95 <= DB_BUDGET_MS
    }
}

#[derive(Debug)]
struct ConditionInput<'a> {
    repo: &'a Path,
    seed: i64,
    scale: f64,
    counts: RowCounts,
    catalogue: &'a str,
    seeded_commit: &'a str,
    database: Option<&'a str>,
    seeding_time: Duration,
    clk_tck: u64,
    baseline_commit: Option<&'a str>,
}

async fn conditions(input: &ConditionInput<'_>) -> Vec<(String, String)> {
    let current_commit = git_commit(input.repo)
        .await
        .unwrap_or_else(|_| "unknown".to_string());
    let (model, count) = cpu_info().await;
    let counts = input.counts;
    let mut rows = vec![
        ("Commit".to_string(), current_commit),
        (
            "Seeded at commit".to_string(),
            input.seeded_commit.to_string(),
        ),
        ("Catalogue".to_string(), input.catalogue.to_string()),
    ];
    if let Some(database) = input.database {
        rows.push(("Database".to_string(), database.to_string()));
    }
    rows.extend([
        ("Scale".to_string(), input.scale.to_string()),
        ("Seed".to_string(), input.seed.to_string()),
        ("Designers".to_string(), counts.designers.to_string()),
        ("Collections".to_string(), counts.collections.to_string()),
        (
            "Image Collections".to_string(),
            counts.image_collections.to_string(),
        ),
        ("Images".to_string(), counts.images.to_string()),
        ("Renditions".to_string(), counts.renditions.to_string()),
        (
            "Stored objects".to_string(),
            counts.stored_objects.to_string(),
        ),
        (
            "Seeding time".to_string(),
            format!("{:.2} s", input.seeding_time.as_secs_f64()),
        ),
        ("CPU model".to_string(), model),
        ("CPU count".to_string(), count.to_string()),
        (
            "CPU tick resolution".to_string(),
            format!(
                "{:.3} ms (CLK_TCK = {})",
                1000.0 / f64_from(input.clk_tck),
                input.clk_tck
            ),
        ),
        (
            "Note".to_string(),
            "A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them."
                .to_string(),
        ),
    ]);
    if let Some(commit) = input.baseline_commit {
        rows.insert(1, ("Baseline commit".to_string(), commit.to_string()));
    }
    rows
}

async fn git_commit(repo: &Path) -> Result<String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(["rev-parse", "HEAD"])
        .output()
        .await
        .context("running git rev-parse HEAD")?;
    if !output.status.success() {
        bail!("git rev-parse HEAD failed");
    }
    Ok(String::from_utf8(output.stdout)
        .context("reading the commit from git")?
        .trim()
        .to_string())
}

async fn cpu_info() -> (String, usize) {
    let text = tokio::fs::read_to_string("/proc/cpuinfo")
        .await
        .unwrap_or_default();
    let model = text
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == "model name").then(|| value.trim().to_string())
        })
        .filter(|model| !model.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    let count = text
        .lines()
        .filter(|line| {
            line.split_once(':')
                .is_some_and(|(key, _)| key.trim() == "processor")
        })
        .count();
    let count = if count > 0 {
        count
    } else {
        std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get)
    };
    (model, count)
}

#[derive(Debug, Clone, Copy)]
enum Verdict {
    Include,
    Omit,
}

fn render_report(measurement: &Measurement, verdict: Verdict) -> Result<String> {
    if measurement.results.is_empty() {
        bail!("the report has no measured variants");
    }
    if measurement.top_statements.is_empty() {
        bail!("the report has no top Postgres statements");
    }
    let mut header = vec![
        "Variant".to_string(),
        "CPU p50 (ms)".to_string(),
        "CPU p95 (ms)".to_string(),
        "CPU p99 (ms)".to_string(),
        "CPU mean (ms)".to_string(),
        "Process CPU/request (ms)".to_string(),
        "Unattributed CPU/request (ms)".to_string(),
        "Postgres CPU/request (ms)".to_string(),
        "DB p50 (ms)".to_string(),
        "DB p95 (ms)".to_string(),
        "DB p99 (ms)".to_string(),
        "Wall p50 (ms)".to_string(),
        "Wall p95 (ms)".to_string(),
        "Wall p99 (ms)".to_string(),
        "Statements/request".to_string(),
    ];
    if matches!(verdict, Verdict::Include) {
        header.push("Verdict".to_string());
    }
    let rows: Vec<Vec<String>> = measurement
        .results
        .iter()
        .map(|result| {
            let mut row = vec![
                result.name.clone(),
                format!("{:.3}", result.cpu.p50),
                format!("{:.3}", result.cpu.p95),
                format!("{:.3}", result.cpu.p99),
                format!("{:.3}", result.cpu_mean_ms),
                format!("{:.3}", result.process_cpu_per_request_ms),
                format!("{:.3}", result.unattributed_cpu_per_request_ms),
                format!("{:.3}", result.postgres_cpu_per_request_ms),
                format!("{:.3}", result.db.p50),
                format!("{:.3}", result.db.p95),
                format!("{:.3}", result.db.p99),
                format!("{:.3}", result.wall.p50),
                format!("{:.3}", result.wall.p95),
                format!("{:.3}", result.wall.p99),
                format!("{:.2}", result.statements_per_request),
            ];
            if matches!(verdict, Verdict::Include) {
                row.push(
                    if result.within_budget() {
                        "within"
                    } else {
                        "over"
                    }
                    .to_string(),
                );
            }
            row
        })
        .collect();
    validate_table(&header, &rows)?;
    for (name, value) in &measurement.conditions {
        if name.trim().is_empty() || value.trim().is_empty() {
            bail!("condition {name:?} has an empty name or value");
        }
    }
    let (statements_header, statements_rows) = statement_table(&measurement.top_statements)?;
    let (clock_header, clock_rows) = clock_table(measurement.clock_cost)?;

    let mut report = String::new();
    report.push_str("# Runway Benchmark: Catalogue API\n\n## Conditions\n\n");
    report.push_str("| Condition | Value |\n| --- | --- |\n");
    for (name, value) in &measurement.conditions {
        writeln!(report, "| {name} | {value} |").expect("writing to a String cannot fail");
    }
    report.push_str("\n## Results\n\n");
    write_table(&mut report, &header, &rows);
    if let Some(baseline) = &measurement.baseline {
        let (comparison_header, comparison_rows) =
            baseline_comparison_table(&measurement.results, &baseline.results)?;
        report.push_str("\n## Baseline comparison\n\n");
        write_table(&mut report, &comparison_header, &comparison_rows);
    }
    report.push_str("\n## Top Postgres statements\n\n");
    write_table(&mut report, &statements_header, &statements_rows);
    report.push_str("\n## Clock read cost\n\n");
    writeln!(
        report,
        "Measured with a loop of {CLOCK_READ_LOOP} `CLOCK_THREAD_CPUTIME_ID` reads.\n"
    )
    .expect("writing to a String cannot fail");
    write_table(&mut report, &clock_header, &clock_rows);
    Ok(report)
}

fn baseline_comparison_table(
    working: &[VariantResult],
    baseline: &[VariantResult],
) -> Result<(Vec<String>, Vec<Vec<String>>)> {
    if working.len() != baseline.len() {
        bail!(
            "the baseline measured {} variants and the working tree measured {}",
            baseline.len(),
            working.len()
        );
    }
    let header = vec![
        "Variant".to_string(),
        "Baseline CPU p95 (ms)".to_string(),
        "Working CPU p95 (ms)".to_string(),
        "CPU p95 change (ms)".to_string(),
        "Baseline CPU mean (ms)".to_string(),
        "Working CPU mean (ms)".to_string(),
        "Baseline process CPU/request (ms)".to_string(),
        "Working process CPU/request (ms)".to_string(),
    ];
    let rows: Vec<Vec<String>> = baseline
        .iter()
        .zip(working)
        .map(|(baseline, working)| {
            if baseline.name != working.name {
                bail!(
                    "baseline variant {:?} does not match working variant {:?}",
                    baseline.name,
                    working.name
                );
            }
            let change = working.cpu.p95 - baseline.cpu.p95;
            Ok(vec![
                working.name.clone(),
                format!("{:.3}", baseline.cpu.p95),
                format!("{:.3}", working.cpu.p95),
                format!("{change:+.3}"),
                format!("{:.3}", baseline.cpu_mean_ms),
                format!("{:.3}", working.cpu_mean_ms),
                format!("{:.3}", baseline.process_cpu_per_request_ms),
                format!("{:.3}", working.process_cpu_per_request_ms),
            ])
        })
        .collect::<Result<Vec<_>>>()?;
    validate_table(&header, &rows)?;
    Ok((header, rows))
}

fn statement_table(statements: &[StatementStat]) -> Result<(Vec<String>, Vec<Vec<String>>)> {
    let header = vec![
        "Query".to_string(),
        "Calls".to_string(),
        "Total (ms)".to_string(),
        "Mean (ms)".to_string(),
        "Shared blocks hit".to_string(),
        "Shared blocks read".to_string(),
    ];
    let rows: Vec<Vec<String>> = statements
        .iter()
        .map(|statement| {
            vec![
                collapse_sql(&statement.query),
                statement.calls.to_string(),
                format!("{:.3}", statement.total_exec_time),
                format!("{:.3}", statement.mean_exec_time),
                statement.shared_blks_hit.to_string(),
                statement.shared_blks_read.to_string(),
            ]
        })
        .collect();
    validate_table(&header, &rows)?;
    Ok((header, rows))
}

fn clock_table(clock_cost: ClockCost) -> Result<(Vec<String>, Vec<Vec<String>>)> {
    let per_read_us = clock_cost.per_read.as_secs_f64() * 1_000_000.0;
    let added_ms = clock_cost.per_read.as_secs_f64() * clock_cost.reads_per_request * 1000.0;
    let header = vec!["Measure".to_string(), "Value".to_string()];
    let rows = vec![
        vec![
            "One `CLOCK_THREAD_CPUTIME_ID` read".to_string(),
            format!("{per_read_us:.3} µs"),
        ],
        vec![
            "Clock reads per request".to_string(),
            format!("{:.2}", clock_cost.reads_per_request),
        ],
        vec![
            "CPU Time added per request".to_string(),
            format!("{added_ms:.4} ms"),
        ],
    ];
    validate_table(&header, &rows)?;
    Ok((header, rows))
}

fn write_table(report: &mut String, header: &[String], rows: &[Vec<String>]) {
    writeln!(report, "| {} |", header.join(" | ")).expect("writing to a String cannot fail");
    writeln!(
        report,
        "| {} |",
        std::iter::repeat_n("---", header.len())
            .collect::<Vec<_>>()
            .join(" | ")
    )
    .expect("writing to a String cannot fail");
    for row in rows {
        writeln!(report, "| {} |", row.join(" | ")).expect("writing to a String cannot fail");
    }
}

fn collapse_sql(query: &str) -> String {
    query
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace('|', "\\|")
}

fn validate_table(header: &[String], rows: &[Vec<String>]) -> Result<()> {
    if header.is_empty() {
        bail!("the report has no columns");
    }
    for (index, column) in header.iter().enumerate() {
        if column.trim().is_empty() {
            bail!("report column {} has an empty heading", index + 1);
        }
    }
    for row in rows {
        if row.len() != header.len() {
            bail!(
                "a report row has {} cells for {} columns",
                row.len(),
                header.len()
            );
        }
        for (column, cell) in header.iter().zip(row) {
            if cell.trim().is_empty() {
                bail!("the report column {column:?} has an empty value");
            }
        }
    }
    Ok(())
}

async fn cleanup_resources(services: &Services, resources: &Resources) -> Result<()> {
    let database = &resources.database;
    let bucket = &resources.bucket;
    let mut admin = PgConnection::connect(&database_url(services, "runway"))
        .await
        .context("connecting to Postgres to clean up the bench database")?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {database} WITH (FORCE)"
    )))
    .execute(&mut admin)
    .await
    .with_context(|| format!("dropping the bench database {database}"))?;
    admin
        .close()
        .await
        .context("closing the cleanup connection")?;

    let s3 = services.s3_client();
    empty_bucket(&s3, bucket).await?;
    if let Err(err) = s3.delete_bucket().bucket(bucket).send().await
        && err
            .raw_response()
            .is_none_or(|response| response.status().as_u16() != 404)
    {
        return Err(err).with_context(|| format!("deleting the bench bucket {bucket}"));
    }
    Ok(())
}

async fn empty_bucket(s3: &aws_sdk_s3::Client, bucket: &str) -> Result<()> {
    let mut token: Option<String> = None;
    loop {
        let mut request = s3.list_objects_v2().bucket(bucket);
        if let Some(token) = &token {
            request = request.continuation_token(token);
        }
        let page = match request.send().await {
            Ok(page) => page,
            Err(err)
                if err
                    .raw_response()
                    .is_some_and(|response| response.status().as_u16() == 404) =>
            {
                return Ok(());
            }
            Err(err) => {
                return Err(err).with_context(|| format!("listing the bench bucket {bucket}"));
            }
        };
        let keys: Vec<String> = page
            .contents()
            .iter()
            .filter_map(|object| object.key().map(str::to_string))
            .collect();
        for key in keys {
            s3.delete_object()
                .bucket(bucket)
                .key(&key)
                .send()
                .await
                .with_context(|| format!("deleting the bench object {key}"))?;
        }
        if page.is_truncated() == Some(true) {
            token = page.next_continuation_token().map(str::to_string);
            if token.is_none() {
                break;
            }
        } else {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_default_to_seed_and_scale_and_accept_keep_and_reuse() {
        let args = Args::try_parse_from(["bench"]).unwrap();
        assert_eq!(args.seed, None);
        assert_eq!(args.scale, None);
        assert!(!args.keep);
        assert_eq!(args.reuse, None);

        let keep = Args::try_parse_from(["bench", "--keep"]).unwrap();
        assert!(keep.keep);

        let reuse = Args::try_parse_from(["bench", "--reuse", "runway_bench_1"]).unwrap();
        assert_eq!(reuse.reuse.as_deref(), Some("runway_bench_1"));
        assert!(Args::try_parse_from(["bench", "--keep", "--reuse", "runway_bench_1"]).is_err());
    }

    #[test]
    fn reuse_checks_the_seeded_seed_and_scale() {
        let meta = CatalogueMetadata {
            seed: 2026,
            scale: 0.001,
            seeded_commit: "abc123".to_string(),
            bucket: "runway-bench-1".to_string(),
        };
        assert!(check_reuse_request("runway_bench_1", &meta, None, None).is_ok());
        assert!(check_reuse_request("runway_bench_1", &meta, Some(2026), Some(0.001)).is_ok());

        let err = check_reuse_request("runway_bench_1", &meta, Some(2025), None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("runway_bench_1"));
        assert!(err.contains("seed"));
        assert!(err.contains("2025"));

        let err = check_reuse_request("runway_bench_1", &meta, None, Some(0.01))
            .unwrap_err()
            .to_string();
        assert!(err.contains("runway_bench_1"));
        assert!(err.contains("scale"));
        assert!(err.contains("0.01"));
    }

    #[test]
    fn counts_at_full_scale_match_firstview() {
        let counts = Counts::for_scale(1.0).unwrap();
        assert_eq!(counts.designers, 8700);
        assert_eq!(counts.image_collections, 56_000);
        assert_eq!(counts.images, 8_000_000);
    }

    #[test]
    fn counts_are_stable_for_the_same_scale() {
        assert_eq!(
            Counts::for_scale(0.01).unwrap(),
            Counts::for_scale(0.01).unwrap()
        );
        assert_eq!(
            Counts::for_scale(0.001).unwrap(),
            Counts {
                designers: 12,
                collections: 35,
                image_collections: 56,
                images: 8000,
            }
        );
    }

    #[test]
    fn shape_at_full_scale_is_firstview_shaped() {
        let counts = Counts::for_scale(1.0).unwrap();
        let shape = Shape::new(2026, 1.0, counts).unwrap();
        assert_eq!(
            shape.designer_image_collections.iter().sum::<i64>(),
            counts.image_collections
        );
        assert_eq!(
            shape.designer_collections.iter().sum::<i64>(),
            counts.collections
        );
        assert_eq!(
            shape.image_collection_images.iter().sum::<i64>(),
            counts.images
        );
        assert_eq!(shape.designer_image_collections[0], 285);
        assert_eq!(shape.designer_image_collections.iter().max(), Some(&285));
        assert!(
            shape
                .image_collection_images
                .iter()
                .all(|&n| (20..=400).contains(&n))
        );
        let mut sorted = shape.designer_image_collections.clone();
        sorted.sort_unstable();
        let median = sorted[sorted.len() / 2];
        assert!((1..=20).contains(&median), "median was {median}");
    }

    #[test]
    fn shape_at_default_scale_sums_to_the_scaled_counts() {
        let counts = Counts::for_scale(0.25).unwrap();
        let shape = Shape::new(2026, 0.25, counts).unwrap();
        assert_eq!(shape.designer_image_collections.len(), 2175);
        assert_eq!(
            shape.designer_image_collections.iter().sum::<i64>(),
            counts.image_collections
        );
        assert_eq!(
            shape.designer_collections.iter().sum::<i64>(),
            counts.collections
        );
        assert_eq!(shape.image_collection_images.len(), 14_000);
        assert_eq!(
            shape.image_collection_images.iter().sum::<i64>(),
            counts.images
        );
        assert!(
            shape
                .image_collection_images
                .iter()
                .all(|&n| (20..=400).contains(&n))
        );
    }

    #[test]
    fn shape_is_deterministic_and_depends_on_the_seed() {
        let counts = Counts::for_scale(0.01).unwrap();
        let first = Shape::new(2026, 0.01, counts).unwrap();
        assert_eq!(first, Shape::new(2026, 0.01, counts).unwrap());
        assert_ne!(first, Shape::new(2027, 0.01, counts).unwrap());
    }

    #[test]
    fn image_counts_fit_a_tiny_scale_too() {
        let counts = Counts::for_scale(0.001).unwrap();
        let shape = Shape::new(2026, 0.001, counts).unwrap();
        assert_eq!(
            shape.image_collection_images.iter().sum::<i64>(),
            counts.images
        );
        assert!(
            shape
                .image_collection_images
                .iter()
                .all(|&n| (20..=400).contains(&n))
        );
    }

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let mut values: Vec<f64> = (1..=100).map(f64::from).collect();
        let p = Percentiles::from_values(&mut values);
        assert_eq!(p.p50, 50.0);
        assert_eq!(p.p95, 95.0);
        assert_eq!(p.p99, 99.0);
    }

    #[test]
    fn parses_server_timing() {
        let timing = parse_server_timing(
            "cpu;dur=0.412, db;dur=2.031;desc=\"3 statements\", total;dur=3.120",
        )
        .unwrap();
        assert!((timing.cpu_ms - 0.412).abs() < 1e-9);
        assert!((timing.db_ms - 2.031).abs() < 1e-9);
        assert_eq!(timing.statements, 3);
    }

    #[test]
    fn rejects_server_timing_without_a_metric() {
        assert!(parse_server_timing("cpu;dur=0.412, total;dur=0.5").is_err());
    }

    fn temp_directory(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "runway-bench-test-{label}-{}-{}",
            std::process::id(),
            unique_token()
        ));
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn migration_check_accepts_identical_trees_and_reports_differences() {
        let root = temp_directory("migrations");
        let working = root.join("working");
        let baseline = root.join("baseline");
        std::fs::create_dir_all(&working).unwrap();
        std::fs::create_dir_all(&baseline).unwrap();
        std::fs::write(working.join("0001_init.sql"), "CREATE TABLE a();\n").unwrap();
        std::fs::write(baseline.join("0001_init.sql"), "CREATE TABLE a();\n").unwrap();
        assert_eq!(
            migrations_differ(&working, &baseline).unwrap(),
            Vec::<String>::new()
        );

        std::fs::write(baseline.join("0001_init.sql"), "CREATE TABLE b();\n").unwrap();
        assert_eq!(
            migrations_differ(&working, &baseline).unwrap(),
            vec!["0001_init.sql".to_string()]
        );

        std::fs::write(baseline.join("0001_init.sql"), "CREATE TABLE a();\n").unwrap();
        std::fs::write(working.join("0002_new.sql"), "SELECT 1;\n").unwrap();
        assert_eq!(
            migrations_differ(&working, &baseline).unwrap(),
            vec!["0002_new.sql".to_string()]
        );

        std::fs::remove_file(working.join("0002_new.sql")).unwrap();
        std::fs::write(baseline.join("0003_only_baseline.sql"), "SELECT 2;\n").unwrap();
        assert_eq!(
            migrations_differ(&working, &baseline).unwrap(),
            vec!["0003_only_baseline.sql".to_string()]
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[tokio::test]
    async fn conditions_name_the_baseline_commit_when_present() {
        let input = ConditionInput {
            repo: Path::new(env!("CARGO_MANIFEST_DIR")),
            seed: 2026,
            scale: 0.01,
            counts: RowCounts {
                designers: 12,
                collections: 35,
                image_collections: 56,
                images: 8000,
                renditions: 16_000,
                stored_objects: 16_000,
            },
            catalogue: "seeded",
            seeded_commit: "abc123",
            database: None,
            seeding_time: Duration::ZERO,
            clk_tck: 100,
            baseline_commit: Some("def456"),
        };
        let rows = conditions(&input).await;
        assert!(rows.contains(&("Baseline commit".to_string(), "def456".to_string())));
    }

    fn sample_result() -> VariantResult {
        VariantResult {
            name: "GET /v1/designers".to_string(),
            cpu: Percentiles {
                p50: 0.2,
                p95: 0.9,
                p99: 0.95,
            },
            cpu_mean_ms: 0.3,
            process_cpu_per_request_ms: 0.5,
            unattributed_cpu_per_request_ms: 0.2,
            postgres_cpu_per_request_ms: 22.0,
            db: Percentiles {
                p50: 1.0,
                p95: 9.0,
                p99: 10.0,
            },
            wall: Percentiles {
                p50: 1.0,
                p95: 2.0,
                p99: 3.0,
            },
            statements_per_request: 4.0,
        }
    }

    fn sample_measurement(result: VariantResult) -> Measurement {
        Measurement {
            conditions: vec![
                ("Commit".to_string(), "abc123".to_string()),
                (
                    "CPU tick resolution".to_string(),
                    "10.000 ms (CLK_TCK = 100)".to_string(),
                ),
            ],
            results: vec![result],
            top_statements: vec![StatementStat {
                query: "SELECT\n  id | name FROM designer".to_string(),
                calls: 400,
                total_exec_time: 123.456,
                mean_exec_time: 0.309,
                shared_blks_hit: 1000,
                shared_blks_read: 12,
            }],
            clock_cost: ClockCost {
                per_read: Duration::from_nanos(800),
                reads_per_request: 12.5,
            },
            baseline: None,
        }
    }

    #[test]
    fn the_report_without_a_baseline_has_no_comparison_section() {
        let report = render_report(&sample_measurement(sample_result()), Verdict::Omit).unwrap();
        assert!(!report.contains("Baseline comparison"));
        assert!(!report.contains("Baseline commit"));
    }

    #[test]
    fn the_baseline_comparison_renders_each_variant() {
        let mut measurement = sample_measurement(sample_result());
        let mut baseline = sample_result();
        baseline.cpu.p95 = 0.8;
        baseline.cpu_mean_ms = 0.25;
        baseline.process_cpu_per_request_ms = 0.4;
        measurement.baseline = Some(BaselineReport {
            results: vec![baseline],
        });
        let report = render_report(&measurement, Verdict::Omit).unwrap();
        assert!(report.contains("## Baseline comparison"));
        assert!(report.contains(
            "| GET /v1/designers | 0.800 | 0.900 | +0.100 | 0.250 | 0.300 | 0.400 | 0.500 |"
        ));
    }

    #[test]
    fn the_report_uses_within_or_over_per_variant() {
        let measurement = sample_measurement(sample_result());
        let normal = render_report(&measurement, Verdict::Include).unwrap();
        assert!(normal.contains("| GET /v1/designers |"));
        assert!(normal.contains("| within |"));
        let smoke = render_report(&measurement, Verdict::Omit).unwrap();
        assert!(!smoke.contains("Verdict"));
        assert!(!smoke.contains("within"));
    }

    #[test]
    fn the_report_has_process_postgres_top_statement_and_clock_sections() {
        let report = render_report(&sample_measurement(sample_result()), Verdict::Omit).unwrap();
        assert!(report.contains("CPU mean (ms)"));
        assert!(report.contains("Process CPU/request (ms)"));
        assert!(report.contains("Unattributed CPU/request (ms)"));
        assert!(report.contains("Postgres CPU/request (ms)"));
        assert!(report.contains("| 0.300 | 0.500 | 0.200 | 22.000 |"));
        assert!(report.contains("CPU tick resolution | 10.000 ms (CLK_TCK = 100)"));
        assert!(report.contains("## Top Postgres statements"));
        assert!(report.contains("SELECT id \\| name FROM designer"));
        assert!(report.contains("| 400 | 123.456 | 0.309 | 1000 | 12 |"));
        assert!(report.contains("## Clock read cost"));
        assert!(report.contains("0.800 µs"));
        assert!(report.contains("| Clock reads per request | 12.50 |"));
        assert!(report.contains("0.0100 ms"));
    }

    #[test]
    fn a_report_with_an_empty_column_value_fails() {
        let header = vec!["Variant".to_string(), "CPU p50 (ms)".to_string()];
        let rows = vec![vec!["GET /v1/designers".to_string(), String::new()]];
        assert!(validate_table(&header, &rows).is_err());
    }

    #[test]
    fn the_budget_uses_both_p95_times() {
        let mut result = VariantResult {
            name: "GET /v1/designers".to_string(),
            cpu: Percentiles {
                p50: 0.1,
                p95: 1.0,
                p99: 1.0,
            },
            cpu_mean_ms: 0.1,
            process_cpu_per_request_ms: 0.2,
            unattributed_cpu_per_request_ms: 0.1,
            postgres_cpu_per_request_ms: 3.0,
            db: Percentiles {
                p50: 1.0,
                p95: 10.0,
                p99: 10.0,
            },
            wall: Percentiles {
                p50: 1.0,
                p95: 2.0,
                p99: 3.0,
            },
            statements_per_request: 3.0,
        };
        assert!(result.within_budget());
        result.cpu.p95 = 1.01;
        assert!(!result.within_budget());
        result.cpu.p95 = 1.0;
        result.db.p95 = 10.01;
        assert!(!result.within_budget());
    }

    #[test]
    fn services_debug_redacts_the_secret_key() {
        let services = Services {
            pg_host: "localhost".to_string(),
            pg_port: 5432,
            pgdata: "/tmp/postgres".to_string(),
            s3_endpoint: "http://localhost:9000".to_string(),
            access_key: "runway".to_string(),
            secret_key: "super-secret".into(),
        };
        let debug = format!("{services:?}");
        assert!(!debug.contains("super-secret"));
        assert!(debug.contains("[REDACTED]"));
    }

    #[test]
    fn designer_ids_are_drawn_deterministically_from_the_seed() {
        let ids: Vec<i64> = (1..=100).collect();
        let first = pick_designer(2026, 7, &ids);
        assert_eq!(first, pick_designer(2026, 7, &ids));
        assert!(ids.contains(&first));
    }

    fn test_filters() -> FilterValues {
        FilterValues {
            q: "House".to_string(),
            designer: 1,
            season_year: 2020,
            season_term: "spring_summer".to_string(),
            category: "ready_to_wear".to_string(),
            gender: "women".to_string(),
            city: 1,
            kind: "runway".to_string(),
            image_collection: 1,
            thumbnail_sha: "11".repeat(32),
            full_sha: "22".repeat(32),
            batch_ids: (1..=100).collect(),
            collection_targets: Vec::new(),
            image_targets: Vec::new(),
        }
    }

    #[test]
    fn every_endpoint_and_variant_has_a_report_row() {
        let client = Client::new();
        let filters = test_filters();
        let log = RequestLog::default();
        let context = MeasurementContext {
            client: &client,
            base_url: "http://127.0.0.1",
            key: "key",
            seed: 2026,
            designer_ids: &[1],
            filters: &filters,
            deep: HashMap::new(),
            api_pid: 0,
            postmaster_pid: 0,
            clk_tck: 100,
            log: &log,
        };
        let names: Vec<String> = Variant::list()
            .into_iter()
            .map(|variant| variant.name(&context))
            .collect();
        assert_eq!(names.len(), 27);
        let unique: HashSet<&String> = names.iter().collect();
        assert_eq!(unique.len(), names.len());
        for expected in [
            "GET /v1/designers (first page)",
            "GET /v1/designers?q=House (first page)",
            "GET /v1/collections (first page)",
            "GET /v1/image-collections/1/images (first page)",
            "GET /v1/images?order=newest (first page)",
            "GET /v1/images?order=shuffle&seed=2026 (first page)",
            "GET /v1/images?designer=1",
            "GET /v1/images?season_year=2020&season_term=spring_summer",
            "GET /v1/images?category=ready_to_wear",
            "GET /v1/images?gender=women",
            "GET /v1/images?city=1",
            "GET /v1/images?kind=runway",
            "GET /v1/images/batch (100 ids)",
            "GET /v1/designers/{id}",
            "GET /v1/collections/{id}",
            "GET /v1/images/{id}",
            "GET /v1/seasons",
            "GET /v1/cities",
            "GET /v1/renditions/{sha256} (thumbnail)",
            "GET /v1/renditions/{sha256} (full)",
            "GET /v1/renditions/{sha256} (If-None-Match, 304)",
        ] {
            assert!(
                names.iter().any(|name| name == expected),
                "missing {expected}"
            );
        }
        for variant in Variant::list() {
            if variant.deep_base().is_some() {
                let name = variant.name(&context);
                assert!(
                    name.contains(&format!("depth {DEEP_PAGE_DEPTH}")),
                    "{name} names its depth"
                );
            }
        }
        const { assert!(DEEP_PAGE_DEPTH >= 10) };
    }

    #[test]
    fn only_the_conditional_rendition_expects_304() {
        for variant in Variant::list() {
            if variant == Variant::RenditionConditional {
                assert!(variant.status_matches(304));
                assert!(!variant.status_matches(200));
            } else {
                assert!(variant.status_matches(200));
                assert!(!variant.status_matches(304));
                assert!(!variant.status_matches(404));
            }
        }
    }

    #[test]
    fn deep_pages_use_cursors_and_a_small_page() {
        let client = Client::new();
        let filters = test_filters();
        let log = RequestLog::default();
        let context = MeasurementContext {
            client: &client,
            base_url: "http://127.0.0.1",
            key: "key",
            seed: 2026,
            designer_ids: &[1],
            filters: &filters,
            deep: HashMap::new(),
            api_pid: 0,
            postmaster_pid: 0,
            clk_tck: 100,
            log: &log,
        };
        let path = Variant::DesignersFirstPage.list_request_path(
            &context,
            Some("abc"),
            Some(DEEP_PAGE_SIZE),
        );
        assert!(path.contains("cursor=abc"));
        assert!(path.contains("page_size=1"));
    }

    #[test]
    fn batch_ids_are_a_full_deterministic_set() {
        let first = seeded_batch_ids(2026, 8000);
        assert_eq!(first.len(), BATCH_SIZE);
        assert_eq!(first, seeded_batch_ids(2026, 8000));
        let unique: HashSet<i64> = first.iter().copied().collect();
        assert_eq!(unique.len(), BATCH_SIZE);
        assert!(first.iter().all(|id| (1..=8000).contains(id)));
    }

    #[test]
    fn requested_rendition_bytes_are_deterministic_and_realistic() {
        let thumbnail = rendition_bytes(2026, 7, RenditionKind::Thumbnail);
        let full = rendition_bytes(2026, 7, RenditionKind::Full);
        assert_eq!(
            thumbnail,
            rendition_bytes(2026, 7, RenditionKind::Thumbnail)
        );
        assert_eq!(full, rendition_bytes(2026, 7, RenditionKind::Full));
        assert!((20_000..64_000).contains(&thumbnail.len()));
        assert!((240_000..260_000).contains(&full.len()));
        assert_ne!(
            thumbnail,
            rendition_bytes(2026, 8, RenditionKind::Thumbnail)
        );
        assert_eq!(
            rendition_sha256_hex(2026, 7, RenditionKind::Full),
            hex(&Sha256::digest(&full))
        );
    }
}

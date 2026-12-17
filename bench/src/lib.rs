//! The Benchmark: seed a synthetic catalogue, measure the Designers endpoints
//! through `runway-api`, and write a report.

use std::cmp::Ordering;
use std::fmt::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use aws_sdk_s3::config::{Credentials, Region};
use chrono::Utc;
use clap::Parser;
use reqwest::Client;
use runway_storage::{Settings, Storage};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool};
use tokio::process::{Child, Command};

/// The canonical catalogue size at `--scale 1`.
const FULL_DESIGNERS: i64 = 8700;
const FULL_COLLECTIONS: i64 = 34_800;
const FULL_IMAGE_COLLECTIONS: i64 = 56_000;
const FULL_IMAGES: i64 = 8_000_000;

/// How many warm-up requests each variant gets before measuring.
const WARMUP_REQUESTS: u64 = 10;
/// How many timed requests each variant gets.
const MEASURED_REQUESTS: u64 = 200;

/// The Request Budget: p95 CPU Time and p95 Database Time per variant.
const CPU_BUDGET_MS: f64 = 1.0;
const DB_BUDGET_MS: f64 = 10.0;

/// What `bench` does, from the command line.
#[derive(Debug, Clone, Parser)]
#[command(
    name = "bench",
    about = "Seed a catalogue, measure the Designers and write a report"
)]
pub struct Args {
    /// The catalogue seed; the same seed and scale produce the same catalogue.
    #[arg(long, default_value_t = 2026)]
    pub seed: i64,
    /// The fraction of firstVIEW's catalogue size to seed (1 is about 8M Images).
    #[arg(long, default_value_t = 0.25)]
    pub scale: f64,
    /// Where to write the Markdown report (default: `docs/benchmark/<date>-designers.md`).
    #[arg(long)]
    pub out: Option<PathBuf>,
    /// Write the report to a temporary path and omit the Request Budget verdict.
    #[arg(long)]
    pub smoke: bool,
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
            designers: scaled(FULL_DESIGNERS, scale),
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
    s3_endpoint: String,
    access_key: String,
    secret_key: SecretString,
}

impl fmt::Debug for Services {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Services")
            .field("pg_host", &self.pg_host)
            .field("pg_port", &self.pg_port)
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
            s3_endpoint: format!("http://{}", env("RUSTFS_ADDRESS")?),
            access_key: env("RUSTFS_ACCESS_KEY")?,
            secret_key: env("RUSTFS_SECRET_KEY")?.into(),
        })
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

/// What a successful benchmark run produced.
#[derive(Debug)]
struct Measurement {
    conditions: Vec<(String, String)>,
    results: Vec<VariantResult>,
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
    counts: Counts,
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

    async fn measure(&self) -> Result<Measurement> {
        let db_url = database_url(&self.services, &self.resources.database);
        let seeded = self.seed_database(&db_url).await?;
        let key = seed_client(&seeded.pool, self.args.seed).await?;
        let designer_ids: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM designer WHERE designer_visible(id) ORDER BY id")
                .fetch_all(&seeded.pool)
                .await
                .context("reading the visible Designers")?;
        if designer_ids.is_empty() {
            bail!("the seeded catalogue has no visible Designer");
        }
        let conditions = conditions(&ConditionInput {
            repo: &self.repo,
            args: &self.args,
            counts: self.counts,
            seeding_time: seeded.seeding_time,
        })
        .await;
        let results = self
            .measure_api(&ApiRun {
                db_url: &db_url,
                key: &key,
                designer_ids: &designer_ids,
            })
            .await;
        seeded.pool.close().await;
        let results = results?;
        Ok(Measurement {
            conditions,
            results,
        })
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
        seed_catalogue(&pool, self.args.seed, self.args.scale, self.counts).await?;
        let seeding_time = seed_started.elapsed();
        Ok(Seeded { pool, seeding_time })
    }

    async fn measure_api(&self, run: &ApiRun<'_>) -> Result<Vec<VariantResult>> {
        let binary = build_api(&self.repo).await?;
        let api = Api::start(&ApiStart {
            binary: &binary,
            services: &self.services,
            db_url: run.db_url,
            bucket: &self.resources.bucket,
        })
        .await?;
        let client = Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .context("building the HTTP client")?;
        let measured = measure_variants(&MeasurementContext {
            client: &client,
            base_url: &api.base_url,
            key: run.key,
            seed: self.args.seed,
            designer_ids: run.designer_ids,
        })
        .await;
        let stopped = api.stop().await;
        let results = measured?;
        stopped?;
        Ok(results)
    }

    async fn write_report(&self, measurement: &Measurement) -> Result<()> {
        let verdict = if self.args.smoke {
            Verdict::Omit
        } else {
            Verdict::Include
        };
        let markdown = render_report(&measurement.conditions, &measurement.results, verdict)?;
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
            self.repo
                .join("docs")
                .join("benchmark")
                .join(format!("{}-designers.md", Utc::now().format("%Y-%m-%d")))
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
    let counts = Counts::for_scale(args.scale)?;
    let bench = Bench {
        args,
        services: Services::from_env()?,
        repo: repo_root()?,
        resources: Resources::new(),
        counts,
    };
    bench.create_database().await?;
    let work = bench.measure().await;
    let cleaned = cleanup_resources(&bench.services, &bench.resources).await;
    let measurement = match (work, cleaned) {
        (Ok(measurement), Ok(())) => measurement,
        (Ok(_), Err(cleanup)) => return Err(cleanup),
        (Err(work), Ok(())) => return Err(work),
        (Err(work), Err(cleanup)) => {
            return Err(work.context(format!(
                "cleaning up the bench resources also failed: {cleanup:#}"
            )));
        }
    };
    bench.write_report(&measurement).await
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
}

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

    async fn advance_sequences(&self) -> Result<()> {
        for (table, max) in [
            ("designer", self.counts.designers),
            ("collection", self.counts.collections),
            ("image_collection", self.counts.image_collections),
            ("image", self.counts.images),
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

    #[expect(
        clippy::too_many_lines,
        reason = "the two sampled Cover queries and their mismatch checks read together"
    )]
    async fn verify_covers(&self) -> Result<()> {
        let collection_mismatches: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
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
        if !collection_mismatches.is_empty() {
            bail!(
                "some stored Collection Covers disagree with the Cover rule: {collection_mismatches:?}"
            );
        }

        let designer_mismatches: Vec<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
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
        if !designer_mismatches.is_empty() {
            bail!("some Designer Covers disagree with the Cover rule: {designer_mismatches:?}");
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "the one distribution query and its expected ranges read together"
    )]
    async fn verify_distribution(&self) -> Result<()> {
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

        let stats: Distribution = sqlx::query_as(
            r"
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
        ",
        )
        .fetch_one(self.pool)
        .await
        .context("reading the catalogue distribution")?;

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

async fn seed_catalogue(pool: &PgPool, seed: i64, scale: f64, counts: Counts) -> Result<Counts> {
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
    catalogue.advance_sequences().await?;
    catalogue.analyze().await?;
    catalogue.verify_counts().await?;
    catalogue.verify_covers().await?;
    catalogue.verify_distribution().await?;
    Ok(counts)
}

async fn seed_client(pool: &PgPool, seed: i64) -> Result<String> {
    let key = hex(&Sha256::digest(format!("{seed}:bench-key").as_bytes()));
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

async fn build_api(repo: &Path) -> Result<PathBuf> {
    let status = Command::new("cargo")
        .current_dir(repo)
        .arg("build")
        .arg("--release")
        .arg("-p")
        .arg("runway-api")
        .env("SQLX_OFFLINE", "true")
        .status()
        .await
        .context("running cargo build --release -p runway-api")?;
    if !status.success() {
        bail!("cargo build --release -p runway-api failed: {status}");
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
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
        );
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

#[derive(Debug)]
struct Api {
    child: Child,
    base_url: String,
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
            .env("RUST_LOG", "warn")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .kill_on_drop(true);
        let mut child = command.spawn().context("starting runway-api")?;
        let client = Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .context("building the readiness client")?;
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            if let Some(status) = child.try_wait().context("reading runway-api status")? {
                bail!("runway-api exited before it was ready: {status}");
            }
            let ready = client
                .get(format!("{base_url}/v1/openapi.json"))
                .send()
                .await
                .is_ok_and(|response| response.status().is_success());
            if ready {
                return Ok(Self { child, base_url });
            }
            if Instant::now() >= deadline {
                let _ = child.kill().await;
                bail!("runway-api did not become ready at {base_url}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    async fn stop(mut self) -> Result<()> {
        self.child.kill().await.context("stopping runway-api")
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

/// The endpoint variants the Benchmark measures. Add a variant here as later
/// tickets bring more endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Variant {
    DesignersFirstPage,
    DesignerDetail,
}

impl Variant {
    fn list() -> [Self; 2] {
        [Self::DesignersFirstPage, Self::DesignerDetail]
    }

    fn name(self) -> &'static str {
        match self {
            Self::DesignersFirstPage => "GET /v1/designers (first page)",
            Self::DesignerDetail => "GET /v1/designers/{id}",
        }
    }

    fn url(self, context: &MeasurementContext<'_>, request: u64) -> String {
        match self {
            Self::DesignersFirstPage => format!("{}/v1/designers", context.base_url),
            Self::DesignerDetail => format!(
                "{}/v1/designers/{}",
                context.base_url,
                pick_designer(context.seed, request, context.designer_ids)
            ),
        }
    }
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
}

async fn measure_variants(context: &MeasurementContext<'_>) -> Result<Vec<VariantResult>> {
    let mut results = Vec::with_capacity(Variant::list().len());
    for variant in Variant::list() {
        results.push(measure_variant(context, variant).await?);
    }
    Ok(results)
}

async fn measure_variant(
    context: &MeasurementContext<'_>,
    variant: Variant,
) -> Result<VariantResult> {
    for request in 0..WARMUP_REQUESTS {
        let url = variant.url(context, request);
        let response = context
            .client
            .get(&url)
            .bearer_auth(context.key)
            .send()
            .await
            .with_context(|| format!("warming up {} at {url}", variant.name()))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!("warming up {} answered {status}: {body}", variant.name());
        }
        response
            .bytes()
            .await
            .with_context(|| format!("reading the warm-up response from {url}"))?;
    }

    let capacity =
        usize::try_from(MEASURED_REQUESTS).expect("the fixed measured request count fits in usize");
    let mut cpu = Vec::with_capacity(capacity);
    let mut db = Vec::with_capacity(capacity);
    let mut wall = Vec::with_capacity(capacity);
    let mut statements = 0u64;
    for request in 0..MEASURED_REQUESTS {
        let url = variant.url(context, WARMUP_REQUESTS + request);
        let started = Instant::now();
        let response = context
            .client
            .get(&url)
            .bearer_auth(context.key)
            .send()
            .await
            .with_context(|| format!("requesting {url}"))?;
        let status = response.status();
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
        if !status.is_success() {
            bail!(
                "{} answered {status}: {}",
                variant.name(),
                String::from_utf8_lossy(&body)
            );
        }
        let header = server_timing
            .as_deref()
            .with_context(|| format!("{} has no Server-Timing header", variant.name()))?;
        let timing = parse_server_timing(header)
            .with_context(|| format!("parsing Server-Timing {header:?}"))?;
        cpu.push(timing.cpu_ms);
        db.push(timing.db_ms);
        wall.push(wall_ms);
        statements += timing.statements;
    }
    let statements = u32::try_from(statements).context("the total statement count fits in u32")?;
    let measured_requests =
        u32::try_from(MEASURED_REQUESTS).expect("the fixed measured request count fits in u32");
    Ok(VariantResult {
        name: variant.name().to_string(),
        cpu: Percentiles::from_values(&mut cpu),
        db: Percentiles::from_values(&mut db),
        wall: Percentiles::from_values(&mut wall),
        statements_per_request: f64::from(statements) / f64::from(measured_requests),
    })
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
    args: &'a Args,
    counts: Counts,
    seeding_time: Duration,
}

async fn conditions(input: &ConditionInput<'_>) -> Vec<(String, String)> {
    let commit = git_commit(input.repo)
        .await
        .unwrap_or_else(|_| "unknown".to_string());
    let (model, count) = cpu_info().await;
    let args = input.args;
    let counts = input.counts;
    vec![
        ("Commit".to_string(), commit),
        ("Scale".to_string(), args.scale.to_string()),
        ("Seed".to_string(), args.seed.to_string()),
        ("Designers".to_string(), counts.designers.to_string()),
        ("Collections".to_string(), counts.collections.to_string()),
        (
            "Image Collections".to_string(),
            counts.image_collections.to_string(),
        ),
        ("Images".to_string(), counts.images.to_string()),
        ("Renditions".to_string(), (counts.images * 2).to_string()),
        (
            "Stored objects".to_string(),
            (counts.images * 2).to_string(),
        ),
        (
            "Seeding time".to_string(),
            format!("{:.2} s", input.seeding_time.as_secs_f64()),
        ),
        ("CPU model".to_string(), model),
        ("CPU count".to_string(), count.to_string()),
        (
            "Note".to_string(),
            "A Ferro VM is shared with other Runs; wall time and CPU time can be affected by them."
                .to_string(),
        ),
    ]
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

fn render_report(
    conditions: &[(String, String)],
    results: &[VariantResult],
    verdict: Verdict,
) -> Result<String> {
    if results.is_empty() {
        bail!("the report has no measured variants");
    }
    let mut header = vec![
        "Variant".to_string(),
        "CPU p50 (ms)".to_string(),
        "CPU p95 (ms)".to_string(),
        "CPU p99 (ms)".to_string(),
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
    let rows: Vec<Vec<String>> = results
        .iter()
        .map(|result| {
            let mut row = vec![
                result.name.clone(),
                format!("{:.3}", result.cpu.p50),
                format!("{:.3}", result.cpu.p95),
                format!("{:.3}", result.cpu.p99),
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
    for (name, value) in conditions {
        if name.trim().is_empty() || value.trim().is_empty() {
            bail!("condition {name:?} has an empty name or value");
        }
    }

    let mut report = String::new();
    report.push_str("# Runway Benchmark: Designers\n\n## Conditions\n\n");
    report.push_str("| Condition | Value |\n| --- | --- |\n");
    for (name, value) in conditions {
        writeln!(report, "| {name} | {value} |").expect("writing to a String cannot fail");
    }
    report.push_str("\n## Results\n\n");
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
    Ok(report)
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

    let credentials = Credentials::new(
        &services.access_key,
        services.secret_key.expose_secret(),
        None,
        None,
        "runway-bench",
    );
    let config = aws_sdk_s3::Config::builder()
        .behavior_version_latest()
        .region(Region::new("us-east-1"))
        .endpoint_url(&services.s3_endpoint)
        .force_path_style(true)
        .credentials_provider(credentials)
        .build();
    let s3 = aws_sdk_s3::Client::from_conf(config);
    if let Err(err) = s3.delete_bucket().bucket(bucket).send().await
        && err
            .raw_response()
            .is_none_or(|response| response.status().as_u16() != 404)
    {
        return Err(err).with_context(|| format!("deleting the bench bucket {bucket}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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
                designers: 9,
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

    #[test]
    fn the_report_uses_within_or_over_per_variant() {
        let result = VariantResult {
            name: "GET /v1/designers".to_string(),
            cpu: Percentiles {
                p50: 0.2,
                p95: 0.9,
                p99: 0.95,
            },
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
        };
        let conditions = vec![("Commit".to_string(), "abc123".to_string())];
        let normal =
            render_report(&conditions, std::slice::from_ref(&result), Verdict::Include).unwrap();
        assert!(normal.contains("| GET /v1/designers |"));
        assert!(normal.contains("| within |"));
        let smoke = render_report(&conditions, &[result], Verdict::Omit).unwrap();
        assert!(!smoke.contains("Verdict"));
        assert!(!smoke.contains("within"));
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
}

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
        admin.close().await.context("closing the admin connection")
    }

    async fn measure(&self) -> Result<Measurement> {
        let db_url = database_url(&self.services, &self.resources.database);
        let seeded = self.seed_database(&db_url).await?;
        let key = seed_client(&seeded.pool, self.args.seed).await?;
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
        seed_catalogue(&pool, self.args.seed, self.counts).await?;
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
            designers: self.counts.designers,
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

#[derive(Debug)]
struct Catalogue<'a> {
    pool: &'a PgPool,
    seed_text: &'a str,
    source_id: i16,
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
               'House ' || lpad(g.n::text, 6, '0') || ' ' || substr(encode(x.h, 'hex'), 1, 8)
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

    async fn seed_collections(&self) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting the Collection seed")?;
        sqlx::query(
            r"
        INSERT INTO collection
            (id, designer_id, season_year, season_term, category, gender)
        OVERRIDING SYSTEM VALUE
        SELECT g.n,
               ((g.n - 1) % $1::bigint) + 1,
               (2000 + (get_byte(x.h, 0)::int % 27))::smallint,
               (ARRAY['year_only', 'cruise', 'spring_summer', 'prefall', 'fall_winter'])
                   [1 + (get_byte(x.h, 1)::int % 5)]::season_term,
               (ARRAY['ready_to_wear', 'haute_couture', 'swim', 'bridal'])
                   [1 + ((((g.n - 1) / $1::bigint) % 4)::int)]::category,
               (ARRAY['women', 'men'])[1 + (get_byte(x.h, 2)::int % 2)]::gender
          FROM generate_series(1::bigint, $2::bigint) AS g(n)
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to($3::text || ':collection:' || g.n::text, 'UTF8')) AS h
          ) x
         ORDER BY g.n
        ",
        )
        .bind(self.counts.designers)
        .bind(self.counts.collections)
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

    async fn seed_image_collections(&self) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO image_collection (id, source_id, ref, url, collection_id, kind)
        OVERRIDING SYSTEM VALUE
        SELECT g.n,
               $1::smallint,
               'ic-' || g.n::text || '-' || substr(encode(x.h, 'hex'), 1, 16),
               'https://bench.example/image-collections/' || g.n::text || '-'
                   || substr(encode(x.h, 'hex'), 1, 16),
               ((g.n - 1) % $2::bigint) + 1,
               CASE
                   WHEN g.n <= $2::bigint THEN 'runway'::image_collection_kind
                   ELSE (ARRAY['details', 'atmosphere', 'backstage', 'lookbook'])
                       [1 + (((g.n - 1 - $2::bigint) % 4)::int)]::image_collection_kind
               END
          FROM generate_series(1::bigint, $3::bigint) AS g(n)
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to($4::text || ':image_collection:' || g.n::text, 'UTF8')) AS h
          ) x
         ORDER BY g.n
        ",
        )
        .bind(self.source_id)
        .bind(self.counts.collections)
        .bind(self.counts.image_collections)
        .bind(self.seed_text)
        .execute(self.pool)
        .await
        .context("seeding Image Collections")?;
        Ok(())
    }

    async fn seed_image_tree(&self) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting the catalogue bulk seed")?;
        self.bulk_load_image_tree(&mut tx).await?;
        self.rebuild_covers(&mut tx).await?;
        tx.commit()
            .await
            .context("committing the catalogue bulk seed")
    }

    async fn bulk_load_image_tree(&self, conn: &mut PgConnection) -> Result<()> {
        // The per-row Cover triggers rescan Collections for every Image and
        // Rendition and took over 15 minutes at scale 0.01; bulk-load with them
        // off, then rebuild each surviving Collection's Cover once with the
        // schema's own refresh function.
        sqlx::query("ALTER TABLE image DISABLE TRIGGER collection_cover_image")
            .execute(&mut *conn)
            .await
            .context("disabling the Image Cover trigger")?;
        sqlx::query("ALTER TABLE rendition DISABLE TRIGGER collection_cover_rendition")
            .execute(&mut *conn)
            .await
            .context("disabling the Rendition Cover trigger")?;

        self.insert_images(conn).await?;
        self.insert_stored_objects(conn).await?;
        sqlx::query("ANALYZE collection, image_collection, image")
            .execute(&mut *conn)
            .await
            .context("analysing before seeding Renditions")?;
        self.insert_renditions(conn).await?;

        sqlx::query("ALTER TABLE image ENABLE TRIGGER collection_cover_image")
            .execute(&mut *conn)
            .await
            .context("enabling the Image Cover trigger")?;
        sqlx::query("ALTER TABLE rendition ENABLE TRIGGER collection_cover_rendition")
            .execute(&mut *conn)
            .await
            .context("enabling the Rendition Cover trigger")?;
        Ok(())
    }

    async fn insert_images(&self, conn: &mut PgConnection) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO image
            (id, source_id, ref, url, image_collection_ref, position, listed, last_seen_at)
        OVERRIDING SYSTEM VALUE
        SELECT g.n,
               $1::smallint,
               'img-' || g.n::text || '-' || substr(encode(x.h, 'hex'), 1, 16),
               'https://bench.example/images/' || g.n::text || '-'
                   || substr(encode(x.h, 'hex'), 1, 16),
               ic.ref,
               ((g.n - 1) / $2::bigint)::int,
               true,
               '2026-01-01T00:00:00Z'::timestamptz
          FROM generate_series(1::bigint, $3::bigint) AS g(n)
          JOIN image_collection ic ON ic.id = (((g.n - 1) % $2::bigint) + 1)
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to($4::text || ':image:' || g.n::text, 'UTF8')) AS h
          ) x
         ORDER BY g.n
        ",
        )
        .bind(self.source_id)
        .bind(self.counts.image_collections)
        .bind(self.counts.images)
        .bind(self.seed_text)
        .execute(&mut *conn)
        .await
        .context("seeding Images")?;
        Ok(())
    }

    async fn insert_stored_objects(&self, conn: &mut PgConnection) -> Result<()> {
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
          CROSS JOIN (VALUES ('full'::text), ('thumbnail'::text)) AS k(kind)
          CROSS JOIN LATERAL (
              SELECT sha256(convert_to($2::text || ':object:' || k.kind || ':' || g.n::text, 'UTF8')) AS h
          ) x
        ",
        )
        .bind(self.counts.images)
        .bind(self.seed_text)
        .execute(&mut *conn)
        .await
        .context("seeding stored objects")?;
        Ok(())
    }

    async fn insert_renditions(&self, conn: &mut PgConnection) -> Result<()> {
        sqlx::query(
            r"
        INSERT INTO rendition (image_id, kind, sha256)
        SELECT g.n,
               k.kind::rendition_kind,
               sha256(convert_to($2::text || ':object:' || k.kind || ':' || g.n::text, 'UTF8'))
          FROM generate_series(1::bigint, $1::bigint) AS g(n)
          CROSS JOIN (VALUES ('full'::text), ('thumbnail'::text)) AS k(kind)
         ORDER BY g.n, k.kind
        ",
        )
        .bind(self.counts.images)
        .bind(self.seed_text)
        .execute(&mut *conn)
        .await
        .context("seeding Renditions")?;
        Ok(())
    }

    async fn rebuild_covers(&self, conn: &mut PgConnection) -> Result<()> {
        sqlx::query(
            "SELECT refresh_collection_cover(id)
           FROM collection
          WHERE merged_into_id IS NULL
          ORDER BY id",
        )
        .execute(&mut *conn)
        .await
        .context("rebuilding the Collections' Covers")?;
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

    async fn vacuum(&self) -> Result<()> {
        sqlx::query("VACUUM (ANALYZE)")
            .execute(self.pool)
            .await
            .context("vacuuming and analysing the seeded catalogue")?;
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
}

async fn seed_catalogue(pool: &PgPool, seed: i64, counts: Counts) -> Result<Counts> {
    let seed_text = seed.to_string();
    let source_id = seed_source(pool).await?;
    let catalogue = Catalogue {
        pool,
        seed_text: &seed_text,
        source_id,
        counts,
    };
    catalogue.seed_designers().await?;
    catalogue.seed_collections().await?;
    catalogue.seed_image_collections().await?;
    catalogue.seed_image_tree().await?;
    catalogue.advance_sequences().await?;
    catalogue.vacuum().await?;
    catalogue.verify_counts().await?;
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
                pick_designer(context.seed, request, context.designers)
            ),
        }
    }
}

fn pick_designer(seed: i64, request: u64, designers: i64) -> i64 {
    let digest = Sha256::digest(format!("{seed}:designer:{request}").as_bytes());
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    let designers = u64::try_from(designers).expect("the seeded Designer count is positive");
    let picked = (u64::from_be_bytes(bytes) % designers) + 1;
    i64::try_from(picked).expect("the picked Designer id fits in i64")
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
    designers: i64,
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
        let first = pick_designer(2026, 7, 100);
        assert_eq!(first, pick_designer(2026, 7, 100));
        assert!((1..=100).contains(&first));
    }
}

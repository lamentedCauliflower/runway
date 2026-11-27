//! The catalogue's only way in and out of Postgres and S3.
//!
//! This slice offers the Worker skeleton's needs: connect, apply the embedded
//! migrations, ensure the bucket, register a Source and list Sources.

use anyhow::{Context, Result};
use aws_sdk_s3::Client as S3;
use aws_sdk_s3::config::{Credentials, Region};
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgPool, PgPoolOptions};

/// The migrations are the catalogue's schema contract (0001 onwards).
static MIGRATIONS: Migrator = sqlx::migrate!("../migrations");

/// The settings this slice needs.
pub struct Settings {
    pub database_url: String,
    pub s3_endpoint: String,
    pub s3_region: String,
    pub s3_bucket: String,
    pub s3_access_key_id: String,
    pub s3_secret_access_key: String,
}

pub struct Storage {
    pool: PgPool,
    s3: S3,
    bucket: String,
}

impl Storage {
    pub async fn connect(settings: &Settings) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .connect(&settings.database_url)
            .await
            .context("connecting to Postgres")?;
        let credentials = Credentials::new(
            &settings.s3_access_key_id,
            &settings.s3_secret_access_key,
            None,
            None,
            "runway",
        );
        let config = aws_sdk_s3::Config::builder()
            .behavior_version_latest()
            .region(Region::new(settings.s3_region.clone()))
            .endpoint_url(&settings.s3_endpoint)
            .force_path_style(true)
            .credentials_provider(credentials)
            .build();
        Ok(Self {
            pool,
            s3: S3::from_conf(config),
            bucket: settings.s3_bucket.clone(),
        })
    }

    pub async fn migrate(&self) -> Result<()> {
        MIGRATIONS
            .run(&self.pool)
            .await
            .context("applying the embedded migrations")
    }

    /// RustFS answers 200 for a bucket it already owns; other S3 providers say
    /// 409 BucketAlreadyOwnedByYou. Both mean the bucket is there.
    pub async fn ensure_bucket(&self) -> Result<()> {
        match self.s3.create_bucket().bucket(&self.bucket).send().await {
            Ok(_) => Ok(()),
            Err(err)
                if err
                    .as_service_error()
                    .is_some_and(|err| err.is_bucket_already_owned_by_you()) =>
            {
                Ok(())
            }
            Err(err) => Err(anyhow::Error::new(err))
                .with_context(|| format!("ensuring the bucket {}", self.bucket)),
        }
    }

    pub async fn register_source(&self, name: &str) -> Result<i16> {
        sqlx::query_scalar!(
            "INSERT INTO source (name) VALUES ($1::text)
             ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name
             RETURNING id",
            name
        )
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("registering the Source {name}"))
    }

    pub async fn list_sources(&self) -> Result<Vec<String>> {
        sqlx::query_scalar!("SELECT name::text AS \"name!\" FROM source ORDER BY name")
            .fetch_all(&self.pool)
            .await
            .context("listing the Sources")
    }
}

//! The settings `runway-api` reads. A setting it cannot parse exits non-zero
//! and names it, as the Worker does.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use axum::http::{HeaderValue, Uri};
use runway_storage::Settings as StorageSettings;

/// Everything `runway-api` needs from its environment.
#[derive(Debug)]
pub struct Settings {
    /// The database and bucket, named and defaulted as the Worker's.
    pub storage: StorageSettings,
    /// `RUNWAY_API_LISTEN`, where the Catalogue API is served.
    pub listen: SocketAddr,
    /// `RUNWAY_API_PUBLIC_URL`, the base of Rendition URLs.
    pub public_url: String,
    /// `RUNWAY_API_CORS_ORIGINS`, the origins answered with CORS headers.
    pub cors_origins: Vec<HeaderValue>,
    /// `RUNWAY_ADMIN_LISTEN`, where the Admin Console is served.
    pub admin_listen: SocketAddr,
    /// `RUNWAY_ADMIN_SESSION_LIFETIME`, how long a session stays live.
    pub session_lifetime: Duration,
    /// `RUNWAY_API_DECLARED_FILE`, the JSON file declaring the host's Admins
    /// and Clients; absent means nothing is reconciled.
    pub declared_file: Option<PathBuf>,
    /// `RUNWAY_WORKER_DOWN_AFTER`, how old the last Heartbeat may be
    /// before the dashboard marks that Worker down.
    pub worker_down_after: Duration,
}

impl Settings {
    pub fn from_env() -> Result<Self> {
        Ok(Self {
            storage: StorageSettings {
                database_url: required("DATABASE_URL")?,
                s3_endpoint: required("RUNWAY_S3_ENDPOINT")?,
                s3_region: or_default("RUNWAY_S3_REGION", "us-east-1"),
                s3_bucket: or_default("RUNWAY_S3_BUCKET", "runway"),
                s3_access_key_id: required("RUNWAY_S3_ACCESS_KEY_ID")?,
                s3_secret_access_key: required("RUNWAY_S3_SECRET_ACCESS_KEY")?.into(),
            },
            listen: address("RUNWAY_API_LISTEN", "0.0.0.0:8080")?,
            public_url: url("RUNWAY_API_PUBLIC_URL", "http://127.0.0.1:8080")?,
            cors_origins: origins("RUNWAY_API_CORS_ORIGINS")?,
            admin_listen: address("RUNWAY_ADMIN_LISTEN", "127.0.0.1:8081")?,
            session_lifetime: lifetime("RUNWAY_ADMIN_SESSION_LIFETIME", "12h")?,
            worker_down_after: lifetime("RUNWAY_WORKER_DOWN_AFTER", "30s")?,
            declared_file: path("RUNWAY_API_DECLARED_FILE"),
        })
    }
}

/// A setting that is unset or empty when absent.
fn path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn required(name: &str) -> Result<String> {
    std::env::var(name).with_context(|| format!("missing required setting {name}"))
}

fn or_default(name: &str, default: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| default.to_string())
}

fn address(name: &str, default: &str) -> Result<SocketAddr> {
    let value = or_default(name, default);
    value
        .parse()
        .with_context(|| format!("{name} is not an address: {value}"))
}

fn lifetime(name: &str, default: &str) -> Result<Duration> {
    let value = or_default(name, default);
    let lifetime = humantime::parse_duration(&value)
        .with_context(|| format!("{name} is not a duration: {value}"))?;
    if lifetime.is_zero() {
        bail!("{name} must be longer than zero: {value}");
    }
    Ok(lifetime)
}

fn url(name: &str, default: &str) -> Result<String> {
    let value = or_default(name, default);
    let uri: Uri = value
        .parse()
        .with_context(|| format!("{name} is not a URL: {value}"))?;
    if uri.scheme().is_none() || uri.authority().is_none() {
        bail!("{name} is not an absolute URL: {value}");
    }
    Ok(value)
}

/// The comma-separated allowlist, defaulting to none, meaning no CORS.
fn origins(name: &str) -> Result<Vec<HeaderValue>> {
    let value = std::env::var(name).unwrap_or_default();
    value
        .split(',')
        .map(str::trim)
        .filter(|origin| !origin.is_empty())
        .map(|origin| origin_value(name, origin))
        .collect()
}

fn origin_value(name: &str, origin: &str) -> Result<HeaderValue> {
    let uri: Uri = origin
        .parse()
        .with_context(|| format!("{name} is not an origin: {origin}"))?;
    if !matches!(uri.scheme_str(), Some("http" | "https")) || uri.authority().is_none() {
        bail!("{name} is not an HTTP origin: {origin}");
    }
    HeaderValue::from_str(origin).with_context(|| format!("{name} is not an origin: {origin}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_debug_does_not_print_secrets() {
        let settings = Settings {
            storage: StorageSettings {
                database_url: "postgres://runway:the-db-password@localhost/runway".to_string(),
                s3_endpoint: "http://127.0.0.1:9000".to_string(),
                s3_region: "us-east-1".to_string(),
                s3_bucket: "runway".to_string(),
                s3_access_key_id: "access-key".to_string(),
                s3_secret_access_key: "the-s3-secret".into(),
            },
            listen: "0.0.0.0:8080".parse().expect("an address"),
            public_url: "http://127.0.0.1:8080".to_string(),
            cors_origins: Vec::new(),
            admin_listen: "127.0.0.1:8081".parse().expect("an address"),
            session_lifetime: Duration::from_secs(12 * 60 * 60),
            declared_file: None,
            worker_down_after: Duration::from_secs(30),
        };
        let debug = format!("{settings:?}");
        assert!(!debug.contains("the-s3-secret"), "{debug}");
        assert!(!debug.contains("the-db-password"), "{debug}");
        assert!(debug.contains("REDACTED"), "{debug}");
    }
}

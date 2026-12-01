//! The Admin Console's storage: the CLI creates an Admin, sign-in reads one and
//! opens a session, and every request authenticates through
//! `admin_session_admin()` (0008).

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

use crate::Storage;

/// An Admin as sign-in needs them: the row's id, login and argon2id PHC string,
/// and whether they are disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminCredentials {
    pub id: i64,
    pub login: String,
    pub password_hash: String,
    pub enabled: bool,
}

/// Why the CLI could not create an Admin, phrased for the Operator.
#[derive(Debug)]
pub enum CreateAdminError {
    /// The login does not match the `login_name` domain.
    InvalidLogin(String),
    /// Another Admin already holds the login.
    TakenLogin(String),
    Other(anyhow::Error),
}

impl std::fmt::Display for CreateAdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidLogin(login) => write!(
                f,
                "the login {login:?} is invalid: use one lower-case letter, then up to 62 of a-z, 0-9, '.', '_' or '-'"
            ),
            Self::TakenLogin(login) => write!(f, "the login {login:?} is already taken"),
            Self::Other(_) => write!(f, "creating the Admin failed"),
        }
    }
}

impl std::error::Error for CreateAdminError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

impl Storage {
    /// Create an Admin with an already hashed password. `admin_login_key` and
    /// `login_name_format` (0008) name the two refusals the CLI reports.
    pub async fn create_admin(
        &self,
        login: &str,
        password_hash: &str,
    ) -> Result<i64, CreateAdminError> {
        sqlx::query_scalar!(
            "INSERT INTO admin (login, password_hash) VALUES ($1::text, $2::text)
             RETURNING id",
            login,
            password_hash
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|error| match &error {
            sqlx::Error::Database(database) => match database.constraint() {
                Some("admin_login_key") => CreateAdminError::TakenLogin(login.to_string()),
                Some("login_name_format") => CreateAdminError::InvalidLogin(login.to_string()),
                _ => CreateAdminError::Other(anyhow::Error::new(error)),
            },
            _ => CreateAdminError::Other(anyhow::Error::new(error)),
        })
    }

    /// The Admin with this login, disabled or not, or `None` when no Admin has
    /// it. Sign-in verifies the password before it reads `enabled`.
    pub async fn admin_credentials(&self, login: &str) -> Result<Option<AdminCredentials>> {
        sqlx::query!(
            r#"
            SELECT a.id AS "id!",
                   a.login::text AS "login!",
                   a.password_hash::text AS "password_hash!",
                   NOT EXISTS (
                     SELECT 1 FROM admin_disabled d WHERE d.admin_id = a.id
                   ) AS "enabled!"
              FROM admin a
             WHERE a.login = $1::text
            "#,
            login
        )
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("reading the Admin {login:?}"))
        .map(|row| {
            row.map(|row| AdminCredentials {
                id: row.id,
                login: row.login,
                password_hash: row.password_hash,
                enabled: row.enabled,
            })
        })
    }

    /// The login of an Admin by id, for a session's request.
    pub async fn admin_login(&self, admin_id: i64) -> Result<Option<String>> {
        sqlx::query_scalar!(
            "SELECT login::text AS \"login!\" FROM admin WHERE id = $1",
            admin_id
        )
        .fetch_optional(&self.pool)
        .await
        .context("reading an Admin's login")
    }

    /// Open a session, after deleting the expired ones. `false` means the
    /// Admin is disabled: `admin_session_admin_enabled` refused the insert.
    pub async fn create_admin_session(
        &self,
        admin_id: i64,
        token_hash: &[u8],
        expires_at: DateTime<Utc>,
    ) -> Result<bool> {
        sqlx::query!("DELETE FROM admin_session WHERE expires_at <= now()")
            .execute(&self.pool)
            .await
            .context("deleting the expired sessions")?;
        match sqlx::query!(
            "INSERT INTO admin_session (token_hash, admin_id, expires_at)
             VALUES ($1::sha256_digest, $2, $3)",
            token_hash,
            admin_id,
            expires_at
        )
        .execute(&self.pool)
        .await
        {
            Ok(_) => Ok(true),
            Err(sqlx::Error::Database(database))
                if database.constraint() == Some("admin_session_admin_enabled") =>
            {
                Ok(false)
            }
            Err(error) => Err(error).context("opening a session"),
        }
    }

    /// The Admin a live session belongs to. This is the only authentication:
    /// `admin_session_admin()` (0008) ignores an expired session and a disabled
    /// Admin.
    pub async fn admin_session_admin(&self, token_hash: &[u8]) -> Result<Option<i64>> {
        sqlx::query_scalar!(
            r#"SELECT admin_session_admin($1::sha256_digest) AS "admin_id""#,
            token_hash
        )
        .fetch_one(&self.pool)
        .await
        .context("reading the Admin of a session")
    }

    /// Sign out: delete the session, if it is still there.
    pub async fn delete_admin_session(&self, token_hash: &[u8]) -> Result<()> {
        sqlx::query!(
            "DELETE FROM admin_session WHERE token_hash = $1::sha256_digest",
            token_hash
        )
        .execute(&self.pool)
        .await
        .context("ending a session")?;
        Ok(())
    }
}

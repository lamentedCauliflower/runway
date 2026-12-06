//! Clients and their API keys as the Admin Console administers them. Every
//! change writes its audit entry (0022) in the same transaction.

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use secrecy::SecretString;
use sha2::{Digest, Sha256};

use crate::Storage;

/// One API key as the Console lists it: never its secret, only its prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKey {
    pub id: i64,
    pub client_id: i64,
    pub prefix: String,
    pub created_at: DateTime<Utc>,
    /// When the key was revoked; `None` while it works.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Whether the host's configuration declares the key (ADR 0013).
    pub declared: bool,
}

impl ApiKey {
    pub fn revoked(&self) -> bool {
        self.revoked_at.is_some()
    }
}

/// A Client and its keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    pub id: i64,
    pub name: String,
    pub created_at: DateTime<Utc>,
    /// Whether the host's configuration declares the Client (ADR 0013).
    pub declared: bool,
    pub keys: Vec<ApiKey>,
}

/// A key as issuing it answers: the row the Console lists, and the full key,
/// which is shown once and never stored.
#[derive(Debug, Clone)]
pub struct IssuedApiKey {
    pub key: ApiKey,
    pub secret: SecretString,
}

/// Why a Client could not be registered.
#[derive(Debug)]
pub enum RegisterClientError {
    /// The name does not match the `client_name` domain.
    InvalidName(String),
    /// Another Client already has the name.
    TakenName(String),
    Other(anyhow::Error),
}

impl std::fmt::Display for RegisterClientError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidName(name) => write!(
                f,
                "the Client name {name:?} is invalid: use one lower-case letter, then up to 62 of a-z, 0-9, '_' or '-'"
            ),
            Self::TakenName(name) => write!(f, "the Client name {name:?} is already taken"),
            Self::Other(_) => write!(f, "registering the Client failed"),
        }
    }
}

impl std::error::Error for RegisterClientError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

/// Why an API key could not be issued.
#[derive(Debug)]
pub enum IssueApiKeyError {
    /// No Client has this id.
    NotFound,
    /// The configuration declares the Client, so its keys are set there.
    Declared,
    Other(anyhow::Error),
}

impl std::fmt::Display for IssueApiKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "no Client has that id"),
            Self::Declared => write!(
                f,
                "the Client is Declared: its keys are set in the configuration, not here"
            ),
            Self::Other(_) => write!(f, "issuing the API key failed"),
        }
    }
}

impl std::error::Error for IssueApiKeyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

/// Why an API key could not be revoked.
#[derive(Debug)]
pub enum RevokeApiKeyError {
    /// No API key has this id.
    NotFound,
    /// The key is revoked already, and a revocation is final.
    AlreadyRevoked,
    /// The configuration declares the key, so only leaving it revokes it.
    Declared,
    Other(anyhow::Error),
}

impl std::fmt::Display for RevokeApiKeyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotFound => write!(f, "no API key has that id"),
            Self::AlreadyRevoked => write!(f, "that API key is revoked already"),
            Self::Declared => write!(
                f,
                "the API key is Declared: only leaving the configuration revokes it"
            ),
            Self::Other(_) => write!(f, "revoking the API key failed"),
        }
    }
}

impl std::error::Error for RevokeApiKeyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

fn other(error: sqlx::Error) -> anyhow::Error {
    anyhow::Error::new(error)
}

/// A fresh API key: 32 random bytes as 43 characters of URL-safe base64
/// without padding. The Console's issuance and `runway-api generate-key` share
/// it, so both stay one format.
pub fn generate_api_key() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| anyhow::anyhow!("reading random bytes: {error}"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Storage {
    /// Register a Client on behalf of the signed-in Admin, with the
    /// `client_registered` audit entry in the same transaction.
    pub async fn register_client(
        &self,
        actor_id: i64,
        name: &str,
    ) -> Result<Client, RegisterClientError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| RegisterClientError::Other(other(error)))?;
        let created = sqlx::query!(
            "INSERT INTO client (name) VALUES ($1::text) RETURNING id, created_at",
            name
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| match &error {
            sqlx::Error::Database(database) => match database.constraint() {
                Some("client_name_key") => RegisterClientError::TakenName(name.to_string()),
                Some("client_name_format") => RegisterClientError::InvalidName(name.to_string()),
                _ => RegisterClientError::Other(other(error)),
            },
            _ => RegisterClientError::Other(other(error)),
        })?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'client_registered')
             RETURNING id",
            actor_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| RegisterClientError::Other(other(error)))?;
        sqlx::query!(
            "INSERT INTO admin_action_client (action_id, client_id) VALUES ($1, $2)",
            action,
            created.id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| RegisterClientError::Other(other(error)))?;
        tx.commit()
            .await
            .map_err(|error| RegisterClientError::Other(other(error)))?;
        Ok(Client {
            id: created.id,
            name: name.to_string(),
            created_at: created.created_at,
            declared: false,
            keys: Vec::new(),
        })
    }

    /// Issue a Client an API key on behalf of the signed-in Admin, with the
    /// `api_key_issued` audit entry in the same transaction. Only the key's
    /// sha256 and first 8 characters are stored.
    pub async fn issue_api_key(
        &self,
        actor_id: i64,
        client_id: i64,
    ) -> Result<IssuedApiKey, IssueApiKeyError> {
        let secret = generate_api_key().map_err(IssueApiKeyError::Other)?;
        let prefix = secret[..8].to_string();
        let hash = Sha256::digest(secret.as_bytes()).to_vec();

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| IssueApiKeyError::Other(other(error)))?;
        let state = sqlx::query!(
            r#"
            SELECT EXISTS (SELECT 1 FROM client WHERE id = $1) AS "exists!",
                   EXISTS (SELECT 1 FROM client_declared d WHERE d.client_id = $1)
                       AS "declared!"
            "#,
            client_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| IssueApiKeyError::Other(other(error)))?;
        if !state.exists {
            return Err(IssueApiKeyError::NotFound);
        }
        if state.declared {
            return Err(IssueApiKeyError::Declared);
        }
        let created = sqlx::query!(
            "INSERT INTO api_key (client_id, key_hash, prefix)
             VALUES ($1, $2::sha256_digest, $3::text) RETURNING id, created_at",
            client_id,
            hash,
            prefix
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| IssueApiKeyError::Other(other(error)))?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'api_key_issued')
             RETURNING id",
            actor_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| IssueApiKeyError::Other(other(error)))?;
        sqlx::query!(
            "INSERT INTO admin_action_api_key (action_id, api_key_id) VALUES ($1, $2)",
            action,
            created.id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| IssueApiKeyError::Other(other(error)))?;
        tx.commit()
            .await
            .map_err(|error| IssueApiKeyError::Other(other(error)))?;
        Ok(IssuedApiKey {
            key: ApiKey {
                id: created.id,
                client_id,
                prefix,
                created_at: created.created_at,
                revoked_at: None,
                declared: false,
            },
            secret: secret.into(),
        })
    }

    /// Revoke an API key on behalf of the signed-in Admin, with the
    /// `api_key_revoked` audit entry in the same transaction. A revocation is
    /// final.
    pub async fn revoke_api_key(
        &self,
        actor_id: i64,
        key_id: i64,
    ) -> Result<(), RevokeApiKeyError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| RevokeApiKeyError::Other(other(error)))?;
        let state = sqlx::query!(
            r#"
            SELECT EXISTS (SELECT 1 FROM api_key k WHERE k.id = $1) AS "exists!",
                   EXISTS (SELECT 1 FROM api_key_revoked r WHERE r.api_key_id = $1)
                       AS "revoked!",
                   EXISTS (SELECT 1 FROM api_key_declared d WHERE d.api_key_id = $1)
                       AS "declared!"
            "#,
            key_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| RevokeApiKeyError::Other(other(error)))?;
        if !state.exists {
            return Err(RevokeApiKeyError::NotFound);
        }
        if state.declared {
            return Err(RevokeApiKeyError::Declared);
        }
        if state.revoked {
            return Err(RevokeApiKeyError::AlreadyRevoked);
        }
        sqlx::query!(
            "INSERT INTO api_key_revoked (api_key_id) VALUES ($1)",
            key_id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            if let sqlx::Error::Database(database) = &error {
                if database.constraint() == Some("api_key_revoked_pkey") {
                    return RevokeApiKeyError::AlreadyRevoked;
                }
                if database.constraint() == Some("api_key_revoked_not_declared") {
                    return RevokeApiKeyError::Declared;
                }
            }
            RevokeApiKeyError::Other(other(error))
        })?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'api_key_revoked')
             RETURNING id",
            actor_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| RevokeApiKeyError::Other(other(error)))?;
        sqlx::query!(
            "INSERT INTO admin_action_api_key (action_id, api_key_id) VALUES ($1, $2)",
            action,
            key_id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| RevokeApiKeyError::Other(other(error)))?;
        tx.commit()
            .await
            .map_err(|error| RevokeApiKeyError::Other(other(error)))?;
        Ok(())
    }

    /// Every Client and its keys, by name, with revoked keys marked.
    pub async fn clients(&self) -> Result<Vec<Client>> {
        let clients = sqlx::query!(
            r#"
            SELECT c.id AS "id!",
                   c.name::text AS "name!",
                   c.created_at AS "created_at!",
                   EXISTS (SELECT 1 FROM client_declared d WHERE d.client_id = c.id)
                       AS "declared!"
              FROM client c
             ORDER BY c.name, c.id
            "#
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the Clients")?;
        let keys = sqlx::query!(
            r#"
            SELECT k.id AS "id!",
                   k.client_id AS "client_id!",
                   k.prefix::text AS "prefix!",
                   k.created_at AS "created_at!",
                   r.revoked_at,
                   EXISTS (SELECT 1 FROM api_key_declared d WHERE d.api_key_id = k.id)
                       AS "declared!"
              FROM api_key k
              LEFT JOIN api_key_revoked r ON r.api_key_id = k.id
             ORDER BY k.id
            "#
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the API keys")?;

        let mut clients: Vec<Client> = clients
            .into_iter()
            .map(|row| Client {
                id: row.id,
                name: row.name,
                created_at: row.created_at,
                declared: row.declared,
                keys: Vec::new(),
            })
            .collect();
        for row in keys {
            if let Some(client) = clients.iter_mut().find(|client| client.id == row.client_id) {
                client.keys.push(ApiKey {
                    id: row.id,
                    client_id: row.client_id,
                    prefix: row.prefix,
                    created_at: row.created_at,
                    revoked_at: row.revoked_at,
                    declared: row.declared,
                });
            }
        }
        Ok(clients)
    }
}

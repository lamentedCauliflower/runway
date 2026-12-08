//! Clients and their API keys as the Admin Console administers them. Every
//! change writes its audit entry (0022) in the same transaction.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use secrecy::SecretString;
use sha2::{Digest, Sha256};

use crate::{AdminId, ApiKeyId, ClientId, Storage};

/// One API key as the Console lists it: never its secret, only its prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiKey {
    /// The key's id.
    pub id: ApiKeyId,
    /// The Client the key belongs to.
    pub client_id: ClientId,
    /// The key's first 8 characters, which identify it.
    pub prefix: String,
    /// When the key was issued.
    pub created_at: DateTime<Utc>,
    /// When the key was revoked; `None` while it works.
    pub revoked_at: Option<DateTime<Utc>>,
    /// Whether the host's configuration declares the key (ADR 0013).
    pub declared: bool,
}

impl ApiKey {
    /// Whether the key is revoked, and so no longer works.
    pub fn is_revoked(&self) -> bool {
        self.revoked_at.is_some()
    }
}

/// A Client and its keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Client {
    /// The Client's id.
    pub id: ClientId,
    /// The Client's name, unique among Clients.
    pub name: String,
    /// When the Client was registered.
    pub created_at: DateTime<Utc>,
    /// Whether the host's configuration declares the Client (ADR 0013).
    pub declared: bool,
    /// The Client's keys, revoked ones included.
    pub keys: Vec<ApiKey>,
}

/// A key as issuing it answers: the row the Console lists, and the full key,
/// which is shown once and never stored.
#[derive(Debug, Clone)]
pub struct IssuedApiKey {
    /// The key as the Console lists it.
    pub key: ApiKey,
    /// The full key, shown once and never stored.
    pub secret: SecretString,
}

/// Why reading the Clients, their keys, or a fresh key failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The Client rows could not be read.
    #[error("reading the Clients")]
    Clients(#[source] sqlx::Error),
    /// The API key rows could not be read.
    #[error("reading the API keys")]
    ApiKeys(#[source] sqlx::Error),
    /// Random bytes for a fresh key could not be read.
    #[error("reading random bytes")]
    Random(#[source] getrandom::Error),
}

/// Why a Client could not be registered.
#[derive(Debug, thiserror::Error)]
pub enum RegisterClientError {
    /// The name does not match the `client_name` domain.
    #[error(
        "the Client name {0:?} is invalid: use one lower-case letter, then up to 62 of a-z, 0-9, '_' or '-'"
    )]
    InvalidName(String),
    /// Another Client already has the name.
    #[error("the Client name {0:?} is already taken")]
    TakenName(String),
    /// The database could not be written.
    #[error("registering the Client failed")]
    Database(#[source] sqlx::Error),
}

/// Why an API key could not be issued.
#[derive(Debug, thiserror::Error)]
pub enum IssueApiKeyError {
    /// No Client has this id.
    #[error("no Client has that id")]
    NotFound,
    /// The configuration declares the Client, so its keys are set there.
    #[error("the Client is Declared: its keys are set in the configuration, not here")]
    Declared,
    /// The database could not be read or written.
    #[error("issuing the API key failed")]
    Database(#[source] sqlx::Error),
    /// A fresh key could not be read.
    #[error("issuing the API key failed")]
    Random(#[source] Error),
}

/// Why an API key could not be revoked.
#[derive(Debug, thiserror::Error)]
pub enum RevokeApiKeyError {
    /// No API key has this id.
    #[error("no API key has that id")]
    NotFound,
    /// The key is revoked already, and a revocation is final.
    #[error("that API key is revoked already")]
    AlreadyRevoked,
    /// The configuration declares the key, so only leaving it revokes it.
    #[error("the API key is Declared: only leaving the configuration revokes it")]
    Declared,
    /// The database could not be written.
    #[error("revoking the API key failed")]
    Database(#[source] sqlx::Error),
}

/// A fresh API key: 32 random bytes as 43 characters of URL-safe base64
/// without padding. The Console's issuance and `runway-api generate-key` share
/// it, so both stay one format.
///
/// # Errors
///
/// Returns [`Error::Random`] when random bytes cannot be read.
pub fn generate_api_key() -> Result<String, Error> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(Error::Random)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

impl Storage {
    /// Register a Client on behalf of the signed-in Admin, with the
    /// `client_registered` audit entry in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterClientError::InvalidName`] or
    /// [`RegisterClientError::TakenName`] when the name breaks the domain or
    /// is in use, and [`RegisterClientError::Database`] when a write fails.
    pub async fn register_client(
        &self,
        actor_id: AdminId,
        name: &str,
    ) -> Result<Client, RegisterClientError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(RegisterClientError::Database)?;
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
                _ => RegisterClientError::Database(error),
            },
            _ => RegisterClientError::Database(error),
        })?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'client_registered')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(RegisterClientError::Database)?;
        sqlx::query!(
            "INSERT INTO admin_action_client (action_id, client_id) VALUES ($1, $2)",
            action,
            created.id
        )
        .execute(&mut *tx)
        .await
        .map_err(RegisterClientError::Database)?;
        tx.commit().await.map_err(RegisterClientError::Database)?;
        Ok(Client {
            id: ClientId::new(created.id),
            name: name.to_string(),
            created_at: created.created_at,
            declared: false,
            keys: Vec::new(),
        })
    }

    /// Issue a Client an API key on behalf of the signed-in Admin, with the
    /// `api_key_issued` audit entry in the same transaction. Only the key's
    /// sha256 and first 8 characters are stored.
    ///
    /// # Errors
    ///
    /// Returns [`IssueApiKeyError::NotFound`] for an unknown Client,
    /// [`IssueApiKeyError::Declared`] for a Declared Client,
    /// [`IssueApiKeyError::Random`] when a fresh key cannot be read, and
    /// [`IssueApiKeyError::Database`] when a read or write fails.
    pub async fn issue_api_key(
        &self,
        actor_id: AdminId,
        client_id: ClientId,
    ) -> Result<IssuedApiKey, IssueApiKeyError> {
        let secret = generate_api_key().map_err(IssueApiKeyError::Random)?;
        let prefix = secret[..8].to_string();
        let hash = Sha256::digest(secret.as_bytes()).to_vec();

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(IssueApiKeyError::Database)?;
        let state = sqlx::query!(
            r#"
            SELECT EXISTS (SELECT 1 FROM client WHERE id = $1) AS "exists!",
                   EXISTS (SELECT 1 FROM client_declared d WHERE d.client_id = $1)
                       AS "declared!"
            "#,
            client_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(IssueApiKeyError::Database)?;
        if !state.exists {
            return Err(IssueApiKeyError::NotFound);
        }
        if state.declared {
            return Err(IssueApiKeyError::Declared);
        }
        let created = sqlx::query!(
            "INSERT INTO api_key (client_id, key_hash, prefix)
             VALUES ($1, $2::sha256_digest, $3::text) RETURNING id, created_at",
            client_id.get(),
            hash,
            prefix
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(IssueApiKeyError::Database)?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'api_key_issued')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(IssueApiKeyError::Database)?;
        sqlx::query!(
            "INSERT INTO admin_action_api_key (action_id, api_key_id) VALUES ($1, $2)",
            action,
            created.id
        )
        .execute(&mut *tx)
        .await
        .map_err(IssueApiKeyError::Database)?;
        tx.commit().await.map_err(IssueApiKeyError::Database)?;
        Ok(IssuedApiKey {
            key: ApiKey {
                id: ApiKeyId::new(created.id),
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
    ///
    /// # Errors
    ///
    /// Returns [`RevokeApiKeyError::NotFound`] for an unknown key,
    /// [`RevokeApiKeyError::Declared`] for a Declared key,
    /// [`RevokeApiKeyError::AlreadyRevoked`] when it is revoked already, and
    /// [`RevokeApiKeyError::Database`] when a write fails.
    pub async fn revoke_api_key(
        &self,
        actor_id: AdminId,
        key_id: ApiKeyId,
    ) -> Result<(), RevokeApiKeyError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(RevokeApiKeyError::Database)?;
        let state = sqlx::query!(
            r#"
            SELECT EXISTS (SELECT 1 FROM api_key k WHERE k.id = $1) AS "exists!",
                   EXISTS (SELECT 1 FROM api_key_revoked r WHERE r.api_key_id = $1)
                       AS "revoked!",
                   EXISTS (SELECT 1 FROM api_key_declared d WHERE d.api_key_id = $1)
                       AS "declared!"
            "#,
            key_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(RevokeApiKeyError::Database)?;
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
            key_id.get()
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
            RevokeApiKeyError::Database(error)
        })?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'api_key_revoked')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(RevokeApiKeyError::Database)?;
        sqlx::query!(
            "INSERT INTO admin_action_api_key (action_id, api_key_id) VALUES ($1, $2)",
            action,
            key_id.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(RevokeApiKeyError::Database)?;
        tx.commit().await.map_err(RevokeApiKeyError::Database)?;
        Ok(())
    }

    /// Every Client and its keys, by name, with revoked keys marked.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Clients`] when the Client rows cannot be read and
    /// [`Error::ApiKeys`] when the key rows cannot be read.
    pub async fn clients(&self) -> Result<Vec<Client>, Error> {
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
        .map_err(Error::Clients)?;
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
        .map_err(Error::ApiKeys)?;

        let mut clients: Vec<Client> = clients
            .into_iter()
            .map(|row| Client {
                id: ClientId::new(row.id),
                name: row.name,
                created_at: row.created_at,
                declared: row.declared,
                keys: Vec::new(),
            })
            .collect();
        for row in keys {
            if let Some(client) = clients
                .iter_mut()
                .find(|client| client.id.get() == row.client_id)
            {
                client.keys.push(ApiKey {
                    id: ApiKeyId::new(row.id),
                    client_id: ClientId::new(row.client_id),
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

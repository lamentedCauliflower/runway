//! Declared records: the Admins, Clients and API keys the host's configuration
//! declares, reconciled with the catalogue in one transaction at every
//! `runway-api` start (ADR 0013). The triggers of 0024 to 0027 enable, disable,
//! end sessions, revoke a key that leaves, and keep the audit log empty, so this
//! module only writes marks and the rows behind them.

use std::collections::HashMap;

use secrecy::{ExposeSecret, SecretString};
use sqlx::{Postgres, Transaction};

use crate::Storage;
use crate::admin::{self, hash_password, verify_password};
use crate::{AdminId, ApiKeyId, ClientId};

/// An Admin the host's configuration declares, with the password its
/// credential holds.
#[derive(Debug)]
pub struct DeclaredAdmin {
    /// The Admin's login name.
    pub login: String,
    /// The password its credential file holds.
    pub password: SecretString,
}

/// A Client the host's configuration declares, with the API keys it declares.
#[derive(Debug)]
pub struct DeclaredClient {
    /// The Client's name.
    pub name: String,
    /// The keys the configuration declares for it.
    pub keys: Vec<DeclaredApiKey>,
}

/// An API key the host's configuration declares: its prefix, which a refusal
/// names, and the sha256 that identifies it. It holds no secret.
#[derive(Debug)]
pub struct DeclaredApiKey {
    /// The key's first 8 characters, which a refusal names.
    pub prefix: String,
    /// The key's sha256, which identifies it.
    pub hash: Vec<u8>,
}

/// What one reconciliation changed, for the log's summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    /// Admins created from the declaration.
    pub admins_created: usize,
    /// Existing Admins newly marked Declared.
    pub admins_declared: usize,
    /// Declared Admins whose password hash was replaced.
    pub passwords_replaced: usize,
    /// Admins that left the declaration.
    pub admins_undeclared: usize,
    /// Clients created from the declaration.
    pub clients_created: usize,
    /// Existing Clients newly marked Declared.
    pub clients_declared: usize,
    /// Clients that left the declaration.
    pub clients_undeclared: usize,
    /// API keys created from the declaration.
    pub keys_created: usize,
    /// Existing API keys newly marked Declared.
    pub keys_declared: usize,
    /// API keys that left the declaration and were revoked.
    pub keys_undeclared: usize,
}

/// Why reconciling the Declared records failed.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The database could not be read or written.
    #[error("{operation}")]
    Database {
        /// The step that failed, for the log line.
        operation: String,
        /// What Postgres said.
        #[source]
        source: sqlx::Error,
    },
    /// A Declared Admin's password could not be hashed.
    #[error("hashing a Declared Admin's password")]
    Hashing(#[from] admin::PasswordError),
    /// The task hashing a Declared Admin's password failed.
    #[error("hashing a Declared Admin's password")]
    HashingTask(#[source] tokio::task::JoinError),
    /// The task verifying a Declared Admin's password failed.
    #[error("verifying a Declared Admin's password")]
    Verifying(#[source] tokio::task::JoinError),
    /// The declared key belongs to another Client.
    #[error("the declared API key {prefix} belongs to another Client")]
    KeyOfAnotherClient {
        /// The key's prefix.
        prefix: String,
    },
    /// The declared key is revoked, and is never declared again.
    #[error("the declared API key {prefix} is revoked and is never declared again")]
    RevokedKey {
        /// The key's prefix.
        prefix: String,
    },
}

impl Error {
    fn database(operation: impl Into<String>) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database {
            operation: operation.into(),
            source,
        }
    }
}

/// An Admin row as reconciliation reads it.
#[derive(Debug)]
struct Existing {
    id: AdminId,
    password_hash: String,
    declared: bool,
}

impl Storage {
    /// Reconcile the Admins, Clients and API keys with the declaration, in one
    /// transaction: create a missing declared record, mark every existing one
    /// Declared, replace an Admin hash that no longer verifies the declared
    /// password, and undeclare every Declared record that left the file. A
    /// Declared key that leaves is revoked by 0027; a Client that leaves stays
    /// registered. Records that are not Declared and not in the file are left
    /// alone. Nothing is committed unless every change succeeds.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails,
    /// [`Error::Hashing`] or [`Error::HashingTask`] when a password cannot be
    /// hashed, [`Error::Verifying`] when a stored hash cannot be verified,
    /// [`Error::KeyOfAnotherClient`] when a declared key belongs elsewhere, and
    /// [`Error::RevokedKey`] when a declared key is revoked already.
    pub async fn reconcile_declared(
        &self,
        admins: &[DeclaredAdmin],
        clients: &[DeclaredClient],
    ) -> Result<Changes, Error> {
        let mut tx = self.pool.begin().await.map_err(Error::database(
            "starting the Declared records' reconciliation",
        ))?;
        let mut changes = Changes::default();
        reconcile_admins(&mut tx, admins, &mut changes).await?;
        reconcile_clients(&mut tx, clients, &mut changes).await?;
        tx.commit().await.map_err(Error::database(
            "committing the Declared records' reconciliation",
        ))?;
        Ok(changes)
    }
}

async fn reconcile_admins(
    tx: &mut Transaction<'_, Postgres>,
    admins: &[DeclaredAdmin],
    changes: &mut Changes,
) -> Result<(), Error> {
    let rows = sqlx::query!(
        r#"
        SELECT a.id AS "id!",
               a.login::text AS "login!",
               a.password_hash::text AS "password_hash!",
               EXISTS (SELECT 1 FROM admin_declared d WHERE d.admin_id = a.id)
                   AS "declared!"
          FROM admin a
        "#
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(Error::database("reading the Admins"))?;
    let mut existing: HashMap<String, Existing> = rows
        .into_iter()
        .map(|row| {
            let current = Existing {
                id: AdminId::new(row.id),
                password_hash: row.password_hash,
                declared: row.declared,
            };
            (row.login, current)
        })
        .collect();

    for declared in admins {
        match existing.remove(&declared.login) {
            Some(current) => {
                declare_admin(tx, current.id).await?;
                if !current.declared {
                    changes.admins_declared += 1;
                }
                if !verifies(&current.password_hash, &declared.password).await? {
                    replace_password(tx, current.id, &declared.password).await?;
                    changes.passwords_replaced += 1;
                }
            }
            None => {
                let id = insert_admin(tx, declared).await?;
                declare_admin(tx, id).await?;
                changes.admins_created += 1;
            }
        }
    }

    // The map now holds every Admin the file did not declare.
    for (login, current) in existing {
        if current.declared {
            sqlx::query!(
                "DELETE FROM admin_declared WHERE admin_id = $1",
                current.id.get()
            )
            .execute(&mut **tx)
            .await
            .map_err(Error::database(format!("undeclaring the Admin {login:?}")))?;
            changes.admins_undeclared += 1;
        }
    }
    Ok(())
}

async fn reconcile_clients(
    tx: &mut Transaction<'_, Postgres>,
    clients: &[DeclaredClient],
    changes: &mut Changes,
) -> Result<(), Error> {
    let rows = sqlx::query!(
        r#"
        SELECT c.id AS "id!",
               c.name::text AS "name!",
               EXISTS (SELECT 1 FROM client_declared d WHERE d.client_id = c.id)
                   AS "declared!"
          FROM client c
        "#
    )
    .fetch_all(&mut **tx)
    .await
    .map_err(Error::database("reading the Clients"))?;
    let mut existing: HashMap<String, (ClientId, bool)> = rows
        .into_iter()
        .map(|row| (row.name, (ClientId::new(row.id), row.declared)))
        .collect();

    let mut declared_clients = Vec::with_capacity(clients.len());
    let mut declared_keys = Vec::new();
    for client in clients {
        let id = match existing.remove(&client.name) {
            Some((id, declared)) => {
                declare_client(tx, id, declared, changes).await?;
                id
            }
            None => {
                let id = sqlx::query_scalar!(
                    "INSERT INTO client (name) VALUES ($1::text) RETURNING id",
                    client.name
                )
                .fetch_one(&mut **tx)
                .await
                .map_err(Error::database(format!(
                    "creating the Declared Client {:?}",
                    client.name
                )))?;
                let id = ClientId::new(id);
                changes.clients_created += 1;
                declare_client(tx, id, false, changes).await?;
                id
            }
        };
        declared_clients.push(id);
        for key in &client.keys {
            let id = declare_key(tx, id, key, changes).await?;
            declared_keys.push(id);
        }
    }

    // Keys first: 0027's foreign key refuses to undeclare a Client that still
    // has a Declared key.
    let undeclared = sqlx::query!(
        "DELETE FROM api_key_declared WHERE api_key_id <> ALL($1::bigint[])",
        &declared_keys.iter().map(|id| id.get()).collect::<Vec<_>>()
    )
    .execute(&mut **tx)
    .await
    .map_err(Error::database(
        "undeclaring the API keys that left the file",
    ))?;
    changes.keys_undeclared += undeclared.rows_affected() as usize;

    let undeclared = sqlx::query!(
        "DELETE FROM client_declared WHERE client_id <> ALL($1::bigint[])",
        &declared_clients
            .iter()
            .map(|id| id.get())
            .collect::<Vec<_>>()
    )
    .execute(&mut **tx)
    .await
    .map_err(Error::database(
        "undeclaring the Clients that left the file",
    ))?;
    changes.clients_undeclared += undeclared.rows_affected() as usize;
    Ok(())
}

/// Declaring is the insert of the mark; 0026 leaves an already Declared Client
/// as it is.
async fn declare_client(
    tx: &mut Transaction<'_, Postgres>,
    id: ClientId,
    declared: bool,
    changes: &mut Changes,
) -> Result<(), Error> {
    let inserted = sqlx::query!(
        "INSERT INTO client_declared (client_id) VALUES ($1) ON CONFLICT DO NOTHING",
        id.get()
    )
    .execute(&mut **tx)
    .await
    .map_err(Error::database(format!("declaring Client {id}")))?;
    if !declared && inserted.rows_affected() == 1 {
        changes.clients_declared += 1;
    }
    Ok(())
}

/// Mark one declared key, creating the key's row when the configuration names
/// one the database has never seen. A key of another Client, or a revoked key,
/// refuses the reconciliation: neither is something the file may declare.
async fn declare_key(
    tx: &mut Transaction<'_, Postgres>,
    client_id: ClientId,
    key: &DeclaredApiKey,
    changes: &mut Changes,
) -> Result<ApiKeyId, Error> {
    let existing = sqlx::query!(
        r#"
        SELECT id AS "id!", client_id AS "client_id!"
          FROM api_key
         WHERE key_hash = $1::sha256_digest
        "#,
        key.hash.clone()
    )
    .fetch_optional(&mut **tx)
    .await
    .map_err(Error::database(format!(
        "reading the declared API key {}",
        key.prefix
    )))?;
    let id = match existing {
        Some(row) => {
            if row.client_id != client_id.get() {
                return Err(Error::KeyOfAnotherClient {
                    prefix: key.prefix.clone(),
                });
            }
            let revoked = sqlx::query_scalar!(
                r#"
                SELECT EXISTS (
                    SELECT 1 FROM api_key_revoked WHERE api_key_id = $1
                ) AS "revoked!"
                "#,
                row.id
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(Error::database(format!(
                "reading the declared API key {}'s revocation",
                key.prefix
            )))?;
            if revoked {
                return Err(Error::RevokedKey {
                    prefix: key.prefix.clone(),
                });
            }
            ApiKeyId::new(row.id)
        }
        None => {
            let id = sqlx::query_scalar!(
                "INSERT INTO api_key (client_id, key_hash, prefix)
                 VALUES ($1, $2::sha256_digest, $3::text) RETURNING id",
                client_id.get(),
                key.hash.clone(),
                key.prefix
            )
            .fetch_one(&mut **tx)
            .await
            .map_err(Error::database(format!(
                "creating the declared API key {}",
                key.prefix
            )))?;
            changes.keys_created += 1;
            ApiKeyId::new(id)
        }
    };
    let inserted = sqlx::query!(
        "INSERT INTO api_key_declared (api_key_id, client_id) VALUES ($1, $2)
         ON CONFLICT DO NOTHING",
        id.get(),
        client_id.get()
    )
    .execute(&mut **tx)
    .await
    .map_err(Error::database(format!(
        "declaring the API key {}",
        key.prefix
    )))?;
    if inserted.rows_affected() == 1 {
        changes.keys_declared += 1;
    }
    Ok(id)
}

async fn insert_admin(
    tx: &mut Transaction<'_, Postgres>,
    declared: &DeclaredAdmin,
) -> Result<AdminId, Error> {
    let password = declared.password.clone();
    let hash = tokio::task::spawn_blocking(move || hash_password(password.expose_secret()))
        .await
        .map_err(Error::HashingTask)??;
    let id = sqlx::query_scalar!(
        "INSERT INTO admin (login, password_hash) VALUES ($1::text, $2::text) RETURNING id",
        declared.login,
        hash
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(Error::database(format!(
        "creating the Declared Admin {:?}",
        declared.login
    )))?;
    Ok(AdminId::new(id))
}

/// Declaring is the insert of the mark; 0024 makes it enable a disabled Admin
/// and leave an already Declared one as it is.
async fn declare_admin(tx: &mut Transaction<'_, Postgres>, id: AdminId) -> Result<(), Error> {
    sqlx::query!(
        "INSERT INTO admin_declared (admin_id) VALUES ($1) ON CONFLICT DO NOTHING",
        id.get()
    )
    .execute(&mut **tx)
    .await
    .map_err(Error::database(format!("declaring Admin {id}")))?;
    Ok(())
}

async fn replace_password(
    tx: &mut Transaction<'_, Postgres>,
    id: AdminId,
    password: &SecretString,
) -> Result<(), Error> {
    let password = password.clone();
    let hash = tokio::task::spawn_blocking(move || hash_password(password.expose_secret()))
        .await
        .map_err(Error::HashingTask)??;
    // 0025 ends this Admin's sessions in the same transaction.
    sqlx::query!(
        "UPDATE admin SET password_hash = $2::text WHERE id = $1",
        id.get(),
        hash
    )
    .execute(&mut **tx)
    .await
    .map_err(Error::database(format!("replacing Admin {id}'s password")))?;
    Ok(())
}

async fn verifies(password_hash: &str, password: &SecretString) -> Result<bool, Error> {
    let password_hash = password_hash.to_string();
    let password = password.clone();
    tokio::task::spawn_blocking(move || {
        verify_password(Some(&password_hash), password.expose_secret())
    })
    .await
    .map_err(Error::Verifying)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_admin_debug_does_not_print_the_password() {
        let admin = DeclaredAdmin {
            login: "alice".to_string(),
            password: "the-admin-password".into(),
        };
        let debug = format!("{admin:?}");
        assert!(!debug.contains("the-admin-password"), "{debug}");
        assert!(debug.contains("REDACTED"), "{debug}");
    }
}

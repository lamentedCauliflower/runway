//! Declared Admins: the Admins the host's configuration declares, reconciled
//! with the catalogue in one transaction at every `runway-api` start (ADR
//! 0013). The triggers of 0024 and 0025 enable, disable, end sessions and keep
//! the audit log empty, so this module only inserts and deletes marks and
//! replaces a hash.

use std::collections::HashMap;

use anyhow::{Context, Result};
use sqlx::{Postgres, Transaction};

use crate::Storage;
use crate::admin::{hash_password, verify_password};

/// An Admin the host's configuration declares, with the password its
/// credential holds. It deliberately has no `Debug`: the password is a secret.
pub struct DeclaredAdmin {
    pub login: String,
    pub password: String,
}

/// What one reconciliation changed, for the log's summary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Changes {
    pub created: usize,
    pub declared: usize,
    pub passwords_replaced: usize,
    pub undeclared: usize,
}

/// An Admin row as reconciliation reads it.
struct Existing {
    id: i64,
    password_hash: String,
    declared: bool,
}

impl Storage {
    /// Reconcile the Admins with the declaration, in one transaction: create a
    /// missing declared Admin, declare every declared login that exists, replace
    /// a hash that no longer verifies the declared password, and undeclare every
    /// Declared Admin whose login left the file. Admins that are not Declared and
    /// not in the file are left alone. Nothing is committed unless every change
    /// succeeds.
    pub async fn reconcile_declared_admins(&self, admins: &[DeclaredAdmin]) -> Result<Changes> {
        let mut tx = self
            .pool
            .begin()
            .await
            .context("starting the Declared Admins' reconciliation")?;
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
        .fetch_all(&mut *tx)
        .await
        .context("reading the Admins")?;
        let mut existing: HashMap<String, Existing> = rows
            .into_iter()
            .map(|row| {
                let current = Existing {
                    id: row.id,
                    password_hash: row.password_hash,
                    declared: row.declared,
                };
                (row.login, current)
            })
            .collect();
        let mut changes = Changes::default();

        for declared in admins {
            match existing.remove(&declared.login) {
                Some(current) => {
                    declare(&mut tx, current.id).await?;
                    if !current.declared {
                        changes.declared += 1;
                    }
                    if !verifies(&current.password_hash, &declared.password).await? {
                        replace_password(&mut tx, current.id, &declared.password).await?;
                        changes.passwords_replaced += 1;
                    }
                }
                None => {
                    let id = insert_admin(&mut tx, declared).await?;
                    declare(&mut tx, id).await?;
                    changes.created += 1;
                }
            }
        }

        // The map now holds every Admin the file did not declare.
        for (login, current) in existing {
            if current.declared {
                sqlx::query("DELETE FROM admin_declared WHERE admin_id = $1")
                    .bind(current.id)
                    .execute(&mut *tx)
                    .await
                    .with_context(|| format!("undeclaring the Admin {login:?}"))?;
                changes.undeclared += 1;
            }
        }

        tx.commit()
            .await
            .context("committing the Declared Admins' reconciliation")?;
        Ok(changes)
    }
}

async fn insert_admin(tx: &mut Transaction<'_, Postgres>, declared: &DeclaredAdmin) -> Result<i64> {
    let password = declared.password.clone();
    let hash = tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .context("hashing a Declared Admin's password")??;
    sqlx::query_scalar!(
        "INSERT INTO admin (login, password_hash) VALUES ($1::text, $2::text) RETURNING id",
        declared.login,
        hash
    )
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("creating the Declared Admin {:?}", declared.login))
}

/// Declaring is the insert of the mark; 0024 makes it enable a disabled Admin
/// and leave an already Declared one as it is.
async fn declare(tx: &mut Transaction<'_, Postgres>, id: i64) -> Result<()> {
    sqlx::query!(
        "INSERT INTO admin_declared (admin_id) VALUES ($1) ON CONFLICT DO NOTHING",
        id
    )
    .execute(&mut **tx)
    .await
    .with_context(|| format!("declaring Admin {id}"))?;
    Ok(())
}

async fn replace_password(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
    password: &str,
) -> Result<()> {
    let password = password.to_string();
    let hash = tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .context("hashing a Declared Admin's password")??;
    // 0025 ends this Admin's sessions in the same transaction.
    sqlx::query!(
        "UPDATE admin SET password_hash = $2::text WHERE id = $1",
        id,
        hash
    )
    .execute(&mut **tx)
    .await
    .with_context(|| format!("replacing Admin {id}'s password"))?;
    Ok(())
}

async fn verifies(password_hash: &str, password: &str) -> Result<bool> {
    let password_hash = password_hash.to_string();
    let password = password.to_string();
    tokio::task::spawn_blocking(move || verify_password(Some(&password_hash), &password))
        .await
        .context("verifying a Declared Admin's password")
}

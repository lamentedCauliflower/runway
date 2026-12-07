//! The storage crate's migration step: safe on a live database, on a database
//! a newer binary has already migrated, and beside a concurrent migrator
//! (ADR 0005).
//!
//! sqlx's own migrator takes a blocking `SELECT pg_advisory_lock(...)`. A
//! binary waiting inside that statement holds a snapshot that a concurrent
//! `CREATE INDEX CONCURRENTLY` waits for, Postgres reports a deadlock, and
//! when the index build is the victim it leaves an INVALID index behind that
//! makes the migration fail on every later start. So the lock is taken here by
//! polling `pg_try_advisory_lock` on one dedicated connection, which waits
//! with no snapshot, and the migrator runs on that same connection with its
//! own locking off.

use std::time::Duration;

use crate::Error;
use sqlx::AssertSqlSafe;
use sqlx::migrate::{Migration, Migrator};
use sqlx::postgres::{PgConnection, PgPool};

/// The migrations are the catalogue's schema contract (0001 onwards).
static MIGRATIONS: Migrator = sqlx::migrate!("../migrations");

/// How long to wait between polls for the lock.
const POLL: Duration = Duration::from_millis(100);

/// sqlx's own lock factor, so a binary still on sqlx's blocking lock excludes
/// this one and is excluded by it.
const LOCK_FACTOR: i64 = 0x3d32_ad9e;

/// Apply the embedded migrations, ignoring applied migrations this binary does
/// not embed, so an older binary keeps starting on a newer database.
pub(crate) async fn run(pool: &PgPool) -> Result<(), Error> {
    let mut conn = pool
        .acquire()
        .await
        .map_err(Error::database("taking a connection for the migrations"))?;
    let lock_id = lock_id(&mut conn).await?;
    loop {
        let taken = sqlx::query_scalar!("SELECT pg_try_advisory_lock($1)", lock_id)
            .fetch_one(&mut *conn)
            .await
            .map_err(Error::database("taking the migration lock"))?;
        if taken.unwrap_or(false) {
            break;
        }
        tokio::time::sleep(POLL).await;
    }

    let migrated = under_lock(&mut conn).await;
    // A session lock would stay on this connection in the pool, blocking every
    // later migration in this process and every other, so release it on both
    // paths.
    let _ = sqlx::query_scalar!("SELECT pg_advisory_unlock($1)", lock_id)
        .fetch_one(&mut *conn)
        .await
        .map_err(Error::database("releasing the migration lock"))?;
    migrated
}

async fn under_lock(conn: &mut PgConnection) -> Result<(), Error> {
    drop_invalid_indexes(conn).await?;
    let mut migrator = Migrator::with_migrations(MIGRATIONS.iter().cloned().collect());
    migrator.set_ignore_missing(true);
    migrator.set_locking(false);
    migrator
        .run_direct(None, conn, false)
        .await
        .map_err(Error::Migrate)
}

/// An interrupted concurrent build leaves an INVALID index that makes the
/// pending migration fail with 42P07 on every later start, so drop the ones
/// the pending migrations create, so that they can run again. An index of an
/// applied migration is never dropped: its migration will not build it again.
async fn drop_invalid_indexes(conn: &mut PgConnection) -> Result<(), Error> {
    let table_exists = sqlx::query_scalar!("SELECT to_regclass('_sqlx_migrations') IS NOT NULL")
        .fetch_one(&mut *conn)
        .await
        .map_err(Error::database("looking for the migrations table"))?;
    let applied: Vec<i64> = if table_exists.unwrap_or(false) {
        sqlx::query_scalar!("SELECT version FROM _sqlx_migrations WHERE success")
            .fetch_all(&mut *conn)
            .await
            .map_err(Error::database("reading the applied migrations"))?
    } else {
        Vec::new()
    };

    let names: Vec<String> = MIGRATIONS
        .iter()
        .filter(|migration| !applied.contains(&migration.version))
        .flat_map(concurrent_index_names)
        .collect();
    if names.is_empty() {
        return Ok(());
    }

    let drops = sqlx::query_scalar!(
        "SELECT format('DROP INDEX CONCURRENTLY %I', c.relname)
           FROM pg_index i
           JOIN pg_class c ON c.oid = i.indexrelid
           JOIN pg_namespace n ON n.oid = c.relnamespace
          WHERE NOT i.indisvalid
            AND n.nspname = current_schema()
            AND c.relname = ANY($1)",
        &names
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(Error::database(
        "looking for the INVALID indexes the pending migrations build",
    ))?;
    for drop in drops.into_iter().flatten() {
        sqlx::query(AssertSqlSafe(drop))
            .execute(&mut *conn)
            .await
            .map_err(Error::database("dropping an INVALID index"))?;
    }
    Ok(())
}

/// The index names a `-- no-transaction` migration builds concurrently. Their
/// SQL holds one statement each, after comment lines that name other indexes.
fn concurrent_index_names(migration: &Migration) -> Vec<String> {
    if !migration.no_tx {
        return Vec::new();
    }
    migration
        .sql
        .as_str()
        .lines()
        .filter(|line| !line.trim_start().starts_with("--"))
        .filter_map(|line| {
            let at = line.find("INDEX CONCURRENTLY")?;
            line[at + "INDEX CONCURRENTLY".len()..]
                .split_whitespace()
                .find(|token| !["IF", "NOT", "EXISTS"].contains(token))
                .map(|name| name.trim_end_matches([';', ',']).to_string())
        })
        .collect()
}

/// sqlx's lock id for this database, so that its blocking lock and this
/// polling lock are the same lock.
async fn lock_id(conn: &mut PgConnection) -> Result<i64, Error> {
    let database = sqlx::query_scalar!("SELECT current_database()")
        .fetch_one(&mut *conn)
        .await
        .map_err(Error::database(
            "reading the database name for the migration lock",
        ))?;
    let database = database.expect("current_database() is never NULL");
    Ok(LOCK_FACTOR * i64::from(crc32_iso_hdlc(database.as_bytes())))
}

/// CRC-32/ISO-HDLC, the checksum sqlx multiplies into its lock id.
fn crc32_iso_hdlc(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use super::crc32_iso_hdlc;

    #[test]
    fn crc32_is_the_iso_hdlc_check_value() {
        assert_eq!(crc32_iso_hdlc(b"123456789"), 0xcbf4_3926);
    }
}

//! The Admin Console's storage: the CLI creates an Admin, sign-in reads one and
//! opens a session, and every request authenticates through
//! `admin_session_admin()` (0008).

use argon2::Argon2;
use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use chrono::{DateTime, Utc};
use sqlx::{AssertSqlSafe, PgConnection};
use std::collections::HashMap;
use std::fmt;

use crate::{
    AdminActionId, AdminId, Bytes, CollectionId, DesignerId, ImageCollectionFetchId,
    ImageCollectionId, ImageDownloadId, ImageId, ListingPageId, SourceId, Storage, WorkQueue,
    WorkUnitId,
};

/// A PHC string a login that does not exist is verified against, so an unknown
/// login takes as long as a wrong password.
const DUMMY_HASH: &str =
    "$argon2id$v=19$m=19456,t=2,p=1$c29tZXNhbHRzb21lc2FsdA$c29tZWhhc2hzb21laGFzaA";

/// Why a password could not be hashed.
#[derive(Debug, thiserror::Error)]
pub enum PasswordError {
    /// Random bytes for the salt could not be read.
    #[error("reading random bytes for a salt")]
    Random(#[source] getrandom::Error),
    /// The salt could not be encoded.
    #[error("encoding a salt")]
    Salt(#[source] argon2::password_hash::Error),
    /// The password could not be hashed.
    #[error("hashing the password")]
    Hash(#[source] argon2::password_hash::Error),
}

/// Hash a password with argon2id and the crate's defaults, which fit 0008's
/// `argon2id_phc` domain.
///
/// # Errors
///
/// Returns [`PasswordError::Random`] when a salt cannot be read,
/// [`PasswordError::Salt`] when it cannot be encoded, and
/// [`PasswordError::Hash`] when hashing fails.
pub fn hash_password(password: &str) -> Result<String, PasswordError> {
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(PasswordError::Random)?;
    let salt = SaltString::encode_b64(&salt).map_err(PasswordError::Salt)?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|hash| hash.to_string())
        .map_err(PasswordError::Hash)
}

/// Without an existing Admin row, a login is verified against `DUMMY_HASH`
/// so the work matches a wrong password's.
pub fn verify_password(password_hash: Option<&str>, password: &str) -> bool {
    let hash = password_hash.unwrap_or(DUMMY_HASH);
    let Ok(parsed) = PasswordHash::new(hash) else {
        return false;
    };
    Argon2::default()
        .verify_password(password.as_bytes(), &parsed)
        .is_ok()
}

/// An Admin as sign-in needs them: the row's id, login and argon2id PHC string,
/// and whether they are disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminCredentials {
    /// The Admin's id.
    pub id: AdminId,
    /// The Admin's login name.
    pub login: String,
    /// The argon2id PHC string the password is verified against.
    pub password_hash: String,
    /// Whether the Admin may sign in.
    pub enabled: bool,
}

/// Why the CLI could not create an Admin, phrased for the Operator.
#[derive(Debug, thiserror::Error)]
pub enum CreateAdminError {
    /// The login does not match the `login_name` domain.
    #[error(
        "the login {0:?} is invalid: use one lower-case letter, then up to 62 of a-z, 0-9, '.', '_' or '-'"
    )]
    InvalidLogin(String),
    /// Another Admin already holds the login.
    #[error("the login {0:?} is already taken")]
    TakenLogin(String),
    /// The database could not be written.
    #[error("creating the Admin failed")]
    Database(#[source] sqlx::Error),
}

/// Why an Admin Console storage operation failed.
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
    /// The crate root could not read the Storage Budget.
    #[error(transparent)]
    Storage(#[from] crate::Error),
}

impl Error {
    fn database(operation: impl Into<String>) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database {
            operation: operation.into(),
            source,
        }
    }
}

/// One Worker Heartbeat row as the dashboard shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerHeartbeat {
    /// The Worker instance's id.
    pub instance_id: String,
    /// The Source it works on.
    pub source: String,
    /// The phase it is in.
    pub state: String,
    /// When the instance started.
    pub started_at: DateTime<Utc>,
    /// When it last reported.
    pub last_seen_at: DateTime<Utc>,
    /// How many units it runs at once.
    pub concurrency: i64,
    /// Images with a full Rendition.
    pub images_stored: i64,
    /// The bytes it has stored.
    pub stored_bytes: Bytes,
    /// The Storage Budget it applies, when one is set.
    pub storage_budget: Option<Bytes>,
    /// Its listing page queue counts.
    pub listing_pages: HeartbeatQueueCounts,
    /// Its Image Collection Fetch queue counts.
    pub image_collection_fetches: HeartbeatQueueCounts,
    /// Its Image download queue counts.
    pub image_downloads: HeartbeatQueueCounts,
}

/// The queued and failed units a Heartbeat reports for one queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartbeatQueueCounts {
    /// Units still queued.
    pub queued: i64,
    /// Units that finally failed.
    pub failed: i64,
}

/// A queue's current units, counted from the work rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkQueueCounts {
    /// Units still queued.
    pub queued: i64,
    /// Units running now.
    pub running: i64,
    /// Units that finally failed.
    pub failed: i64,
}

/// One Source's read-only state and the current work in its queues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceWork {
    /// The Source's name.
    pub source: String,
    /// Whether an Admin has paused its crawl.
    pub paused: bool,
    /// Its listing page queue counts.
    pub listing_pages: WorkQueueCounts,
    /// Its Image Collection Fetch queue counts.
    pub image_collection_fetches: WorkQueueCounts,
    /// Its Image download queue counts.
    pub image_downloads: WorkQueueCounts,
}

/// Everything the Workers dashboard shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkersDashboard {
    /// The Storage Budget an Admin set, when one is set.
    pub storage_budget_override: Option<Bytes>,
    /// The live Worker Heartbeats.
    pub workers: Vec<WorkerHeartbeat>,
    /// Every Source's current work.
    pub sources: Vec<SourceWork>,
}

impl Storage {
    /// Create an Admin with an already hashed password. `admin_login_key` and
    /// `login_name_format` (0008) name the two refusals the CLI reports.
    ///
    /// # Errors
    ///
    /// Returns [`CreateAdminError::InvalidLogin`] or
    /// [`CreateAdminError::TakenLogin`] when the login breaks the domain or is
    /// in use, and [`CreateAdminError::Database`] when a write fails.
    pub async fn create_admin(
        &self,
        login: &str,
        password_hash: &str,
    ) -> Result<AdminId, CreateAdminError> {
        let id = sqlx::query_scalar!(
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
                _ => CreateAdminError::Database(error),
            },
            _ => CreateAdminError::Database(error),
        })?;
        Ok(AdminId::new(id))
    }

    /// The Admin with this login, disabled or not, or `None` when no Admin has
    /// it. Sign-in verifies the password before it reads `enabled`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_credentials(&self, login: &str) -> Result<Option<AdminCredentials>, Error> {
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
        .map_err(Error::database(format!("reading the Admin {login:?}")))
        .map(|row| {
            row.map(|row| AdminCredentials {
                id: AdminId::new(row.id),
                login: row.login,
                password_hash: row.password_hash,
                enabled: row.enabled,
            })
        })
    }

    /// The login of an Admin by id, for a session's request.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_login(&self, admin_id: AdminId) -> Result<Option<String>, Error> {
        sqlx::query_scalar!(
            "SELECT login::text AS \"login!\" FROM admin WHERE id = $1",
            admin_id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database("reading an Admin's login"))
    }

    /// Open a session, after deleting the expired ones. `false` means the
    /// Admin is disabled: `admin_session_admin_enabled` refused the insert.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn create_admin_session(
        &self,
        admin_id: AdminId,
        token_hash: &[u8],
        expires_at: DateTime<Utc>,
    ) -> Result<bool, Error> {
        sqlx::query!("DELETE FROM admin_session WHERE expires_at <= now()")
            .execute(&self.pool)
            .await
            .map_err(Error::database("deleting the expired sessions"))?;
        match sqlx::query!(
            "INSERT INTO admin_session (token_hash, admin_id, expires_at)
             VALUES ($1::sha256_digest, $2, $3)",
            token_hash,
            admin_id.get(),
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
            Err(error) => Err(error).map_err(Error::database("opening a session")),
        }
    }

    /// The Admin a live session belongs to. This is the only authentication:
    /// `admin_session_admin()` (0008) ignores an expired session and a disabled
    /// Admin.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_session_admin(&self, token_hash: &[u8]) -> Result<Option<AdminId>, Error> {
        sqlx::query_scalar!(
            r#"SELECT admin_session_admin($1::sha256_digest) AS "admin_id""#,
            token_hash
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("reading the Admin of a session"))
        .map(|id| id.map(AdminId::new))
    }

    /// Sign out: delete the session, if it is still there.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be deleted.
    pub async fn delete_admin_session(&self, token_hash: &[u8]) -> Result<(), Error> {
        sqlx::query!(
            "DELETE FROM admin_session WHERE token_hash = $1::sha256_digest",
            token_hash
        )
        .execute(&self.pool)
        .await
        .map_err(Error::database("ending a session"))?;
        Ok(())
    }

    /// Every Worker Heartbeat, every Source's current queues and the Storage
    /// Budget override. Heartbeats not reported for 24 hours are pruned first;
    /// their budgets go with them (`ON DELETE CASCADE`).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read and
    /// [`Error::Storage`] when the Storage Budget cannot be read.
    pub async fn workers_dashboard(&self) -> Result<WorkersDashboard, Error> {
        sqlx::query!(
            "DELETE FROM worker_heartbeat
              WHERE reported_at < now() - interval '24 hours'"
        )
        .execute(&self.pool)
        .await
        .map_err(Error::database("pruning the stale Heartbeats"))?;

        let workers = sqlx::query!(
            r#"
            SELECT w.instance_id::text AS "instance_id!",
                   s.name::text AS "source!",
                   w.state::text AS "state!",
                   w.started_at AS "started_at!",
                   w.reported_at AS "last_seen_at!",
                   w.concurrency AS "concurrency!",
                   w.images_stored AS "images_stored!",
                   w.stored_bytes AS "stored_bytes!",
                   b.budget::bigint AS "storage_budget?",
                   w.listing_pages_queued AS "listing_pages_queued!",
                   w.listing_pages_failed AS "listing_pages_failed!",
                   w.image_collection_fetches_queued AS "image_collection_fetches_queued!",
                   w.image_collection_fetches_failed AS "image_collection_fetches_failed!",
                   w.image_downloads_queued AS "image_downloads_queued!",
                   w.image_downloads_failed AS "image_downloads_failed!"
              FROM worker_heartbeat w
              JOIN source s ON s.id = w.source_id
              LEFT JOIN worker_heartbeat_budget b ON b.instance_id = w.instance_id
             ORDER BY s.name, w.started_at, w.instance_id
            "#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the Heartbeats"))?
        .into_iter()
        .map(|row| WorkerHeartbeat {
            instance_id: row.instance_id,
            source: row.source,
            state: row.state,
            started_at: row.started_at,
            last_seen_at: row.last_seen_at,
            concurrency: row.concurrency,
            images_stored: row.images_stored,
            stored_bytes: Bytes::new(row.stored_bytes)
                .expect("a Heartbeat's stored bytes are non-negative"),
            storage_budget: row
                .storage_budget
                .map(|budget| Bytes::new(budget).expect("a Storage Budget is non-negative")),
            listing_pages: HeartbeatQueueCounts {
                queued: row.listing_pages_queued,
                failed: row.listing_pages_failed,
            },
            image_collection_fetches: HeartbeatQueueCounts {
                queued: row.image_collection_fetches_queued,
                failed: row.image_collection_fetches_failed,
            },
            image_downloads: HeartbeatQueueCounts {
                queued: row.image_downloads_queued,
                failed: row.image_downloads_failed,
            },
        })
        .collect();

        // Each count is an index-only read of 0018's or 0019/0020's partial
        // index: equality on source_id and state matches their predicate, so no
        // done row is visited.
        let sources = sqlx::query!(
            r#"
            SELECT s.name::text AS "source!",
                   EXISTS (SELECT 1 FROM source_pause p WHERE p.source_id = s.id)
                       AS "paused!",
                   (SELECT count(*) FROM listing_page_work w
                     WHERE w.source_id = s.id AND w.state = 'queued')
                       AS "listing_pages_queued!",
                   (SELECT count(*) FROM listing_page_work w
                     WHERE w.source_id = s.id AND w.state = 'running')
                       AS "listing_pages_running!",
                   (SELECT count(*) FROM listing_page_work w
                     WHERE w.source_id = s.id AND w.state = 'failed')
                       AS "listing_pages_failed!",
                   (SELECT count(*) FROM image_collection_fetch_work w
                     WHERE w.source_id = s.id AND w.state = 'queued')
                       AS "image_collection_fetches_queued!",
                   (SELECT count(*) FROM image_collection_fetch_work w
                     WHERE w.source_id = s.id AND w.state = 'running')
                       AS "image_collection_fetches_running!",
                   (SELECT count(*) FROM image_collection_fetch_work w
                     WHERE w.source_id = s.id AND w.state = 'failed')
                       AS "image_collection_fetches_failed!",
                   (SELECT count(*) FROM image_download_work w
                     WHERE w.source_id = s.id AND w.state = 'queued')
                       AS "image_downloads_queued!",
                   (SELECT count(*) FROM image_download_work w
                     WHERE w.source_id = s.id AND w.state = 'running')
                       AS "image_downloads_running!",
                   (SELECT count(*) FROM image_download_work w
                     WHERE w.source_id = s.id AND w.state = 'failed')
                       AS "image_downloads_failed!"
              FROM source s
             ORDER BY s.name
            "#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the Sources and their queues"))?
        .into_iter()
        .map(|row| SourceWork {
            source: row.source,
            paused: row.paused,
            listing_pages: WorkQueueCounts {
                queued: row.listing_pages_queued,
                running: row.listing_pages_running,
                failed: row.listing_pages_failed,
            },
            image_collection_fetches: WorkQueueCounts {
                queued: row.image_collection_fetches_queued,
                running: row.image_collection_fetches_running,
                failed: row.image_collection_fetches_failed,
            },
            image_downloads: WorkQueueCounts {
                queued: row.image_downloads_queued,
                running: row.image_downloads_running,
                failed: row.image_downloads_failed,
            },
        })
        .collect();

        let storage_budget_override = self.storage_budget_override().await?;

        Ok(WorkersDashboard {
            storage_budget_override,
            workers,
            sources,
        })
    }
}

/// One Admin in the Admins page: their row, whether they are disabled, and
/// whether the host's configuration declares them (ADR 0013).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminRow {
    /// The Admin's id.
    pub id: AdminId,
    /// The Admin's login name.
    pub login: String,
    /// When the Admin was created.
    pub created_at: DateTime<Utc>,
    /// Whether the Admin is disabled.
    pub disabled: bool,
    /// Whether the host's configuration declares the Admin (ADR 0013).
    pub declared: bool,
}

/// One record an Admin action names: its kind, its id and a label a reader
/// knows it by, when the record has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminActionTarget {
    /// The kind of record the action names.
    pub kind: String,
    /// The record's id.
    pub id: i64,
    /// The record's label, when it has one.
    pub label: Option<String>,
}

/// One entry of the audit log, with the targets and parameters 0022 and 0023
/// record for its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminAction {
    /// The action's id.
    pub id: AdminActionId,
    /// The Admin who performed it.
    pub admin_id: AdminId,
    /// That Admin's login name.
    pub admin_login: String,
    /// When it happened.
    pub acted_at: DateTime<Utc>,
    /// What kind of action it was.
    pub kind: String,
    /// The records it named.
    pub targets: Vec<AdminActionTarget>,
    /// The action's parameters, as text.
    pub parameters: Vec<String>,
}

/// One page of the audit log, newest first, and where the next page starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminActionPage {
    /// The page's actions.
    pub actions: Vec<AdminAction>,
    /// Where the next page starts, when there is one.
    pub next: Option<AdminActionId>,
}

/// One Designer of a Merge Candidate, with what the Console shows for it.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeCandidateSide {
    /// The Designer's id.
    pub id: DesignerId,
    /// The Designer's name.
    pub name: String,
    /// The names the Designer's Sources give it.
    pub source_names: Vec<String>,
    /// Its unmerged Collections.
    pub collection_count: i64,
    /// Sample thumbnail sha256 digests, as lowercase hex.
    pub thumbnails: Vec<String>,
}

/// Two Designers whose names may be one house.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeCandidate {
    /// How similar the two names are.
    pub similarity: f32,
    /// One Designer of the pair.
    pub designer: MergeCandidateSide,
    /// The other Designer of the pair.
    pub other: MergeCandidateSide,
}

/// One page of Merge Candidates, highest similarity first.
#[derive(Debug, Clone, PartialEq)]
pub struct MergeCandidatePage {
    /// The page's candidates.
    pub candidates: Vec<MergeCandidate>,
    /// Where the next page starts, when there is one.
    pub next: Option<MergeCandidatePosition>,
}

/// Where the next page of Merge Candidates starts.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MergeCandidatePosition {
    /// The similarity that ranked it.
    pub similarity: f32,
    /// The first Designer's id.
    pub designer_id: DesignerId,
    /// The second Designer's id.
    pub other_designer_id: DesignerId,
}

/// Why an Admin could not reject a Merge Candidate.
#[derive(Debug, thiserror::Error)]
pub enum RejectMergeCandidateError {
    /// No Designer has one of the ids.
    #[error("no Designer has the id {0}")]
    NotFound(DesignerId),
    /// A Designer cannot be paired with itself.
    #[error("a Designer cannot be paired with itself")]
    SameDesigner,
    /// The database could not be read or written.
    #[error("rejecting the Merge Candidate failed")]
    Database(#[source] sqlx::Error),
}

/// One failed unit of a work queue: its Source's name for it, its last error
/// and the tries it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedWorkUnit {
    /// The work unit's id, with the queue it belongs to.
    pub id: WorkUnitId,
    /// The listing's URL, the Image Collection's ref or the Image's ref.
    pub reference: String,
    /// The tries it used.
    pub attempts: i32,
    /// The error of its last try.
    pub last_error: String,
}

/// One page of a queue's failed units, newest first, and where the next page
/// starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedWorkPage {
    /// The page's units.
    pub units: Vec<FailedWorkUnit>,
    /// Where the next page starts, when there is one.
    pub next: Option<WorkUnitId>,
}

/// Why an Admin could not retry a failed unit.
#[derive(Debug, thiserror::Error)]
pub enum RetryFailedWorkError {
    /// No failed unit of that queue has this id for the Source.
    #[error("no failed unit has that id")]
    NotFound,
    /// The database could not be read or written.
    #[error("{operation}")]
    Database {
        /// The step that failed, for the log line.
        operation: String,
        /// What Postgres said.
        #[source]
        source: sqlx::Error,
    },
}

impl RetryFailedWorkError {
    fn database(operation: impl Into<String>) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database {
            operation: operation.into(),
            source,
        }
    }
}

/// Why an Admin could not disable another.
#[derive(Debug, thiserror::Error)]
pub enum DisableAdminError {
    /// An Admin may not disable themself, so the last one is never locked out.
    #[error("an Admin cannot disable themself")]
    SelfDisable,
    /// No Admin has this id.
    #[error("no Admin has that id")]
    NotFound,
    /// The Admin is disabled already, and a disable is final.
    #[error("that Admin is disabled already")]
    AlreadyDisabled,
    /// The host's configuration declares the Admin, and a Declared Admin is
    /// read-only in the Console (ADR 0013).
    #[error("that Admin is Declared and cannot be disabled")]
    Declared,
    /// The database could not be written.
    #[error("disabling the Admin failed")]
    Database(#[source] sqlx::Error),
}

/// Why a Source control action failed.
#[derive(Debug, thiserror::Error)]
pub enum SourceControlError {
    /// No Source has this name.
    #[error("there is no Source named {0:?}")]
    NotFound(String),
    /// The database could not be read or written.
    #[error("{operation}")]
    Database {
        /// The step that failed, for the log line.
        operation: String,
        /// What Postgres said.
        #[source]
        source: sqlx::Error,
    },
}

impl SourceControlError {
    fn database(operation: impl Into<String>) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database {
            operation: operation.into(),
            source,
        }
    }
}

/// Why a manual Designer Merge was refused. Each has a message an Admin can
/// act on, and a refusal changes neither the catalogue nor the audit log.
#[derive(Debug, thiserror::Error)]
pub enum DesignerMergeError {
    /// No Designer has one of the ids.
    #[error("no Designer has the id {0}")]
    NotFound(DesignerId),
    /// A Designer cannot be folded into itself.
    #[error("a Designer cannot be merged into itself")]
    SelfMerge,
    /// The Designer to merge is already merged into another.
    #[error("Designer {0} is already merged")]
    AlreadyMerged(DesignerId),
    /// Merging the two would make one Merge chain reach itself.
    #[error(
        "merging Designer {merged} into Designer {survivor} would make its Merge chain reach itself"
    )]
    Cycle {
        /// The Designer the chain would end at.
        survivor: DesignerId,
        /// The Designer that would be folded in.
        merged: DesignerId,
    },
    /// Either Designer is Hidden, or under a Hidden record.
    #[error("merging a Hidden Designer, or one under a Hidden record, is refused")]
    Hidden,
    /// The database could not be read or written.
    #[error("merging the Designers failed")]
    Database(#[source] sqlx::Error),
}

/// Why a manual Collection Merge was refused. Each has a message an Admin can
/// act on, and a refusal changes neither the catalogue nor the audit log.
#[derive(Debug, thiserror::Error)]
pub enum CollectionMergeError {
    /// No Collection has one of the ids.
    #[error("no Collection has the id {0}")]
    NotFound(CollectionId),
    /// A Collection cannot be folded into itself.
    #[error("a Collection cannot be merged into itself")]
    SelfMerge,
    /// The Collection to merge is already merged into another.
    #[error("Collection {0} is already merged")]
    AlreadyMerged(CollectionId),
    /// Merging the two would make one Merge chain reach itself.
    #[error(
        "merging Collection {merged} into Collection {survivor} would make its Merge chain reach itself"
    )]
    Cycle {
        /// The Collection the chain would end at.
        survivor: CollectionId,
        /// The Collection that would be folded in.
        merged: CollectionId,
    },
    /// Either Collection is Hidden, or under a Hidden record.
    #[error("merging a Hidden Collection, or one under a Hidden record, is refused")]
    Hidden,
    /// The two Collections differ in this part of their identity.
    #[error("the two Collections differ in {0}")]
    Mismatch(&'static str),
    /// The database could not be read or written.
    #[error("merging the Collections failed")]
    Database(#[source] sqlx::Error),
}

fn collection_merge_error(
    error: sqlx::Error,
    survivor: CollectionId,
    merged: CollectionId,
) -> CollectionMergeError {
    if let sqlx::Error::Database(database) = &error {
        match database.constraint() {
            Some("collection_not_merged_into_itself") => {
                return CollectionMergeError::SelfMerge;
            }
            Some("merge_not_hidden") => return CollectionMergeError::Hidden,
            _ => {}
        }
        if database.message().contains("reach itself") {
            return CollectionMergeError::Cycle { survivor, merged };
        }
    }
    CollectionMergeError::Database(error)
}

fn designer_merge_error(
    error: sqlx::Error,
    survivor: DesignerId,
    merged: DesignerId,
) -> DesignerMergeError {
    if let sqlx::Error::Database(database) = &error {
        match database.constraint() {
            Some("designer_not_merged_into_itself") => return DesignerMergeError::SelfMerge,
            Some("merge_not_hidden") => return DesignerMergeError::Hidden,
            _ => {}
        }
        if database.message().contains("reach itself") {
            return DesignerMergeError::Cycle { survivor, merged };
        }
    }
    DesignerMergeError::Database(error)
}

fn create_admin_error(login: &str, error: sqlx::Error) -> CreateAdminError {
    match &error {
        sqlx::Error::Database(database) => match database.constraint() {
            Some("admin_login_key") => CreateAdminError::TakenLogin(login.to_string()),
            Some("login_name_format") => CreateAdminError::InvalidLogin(login.to_string()),
            _ => CreateAdminError::Database(error),
        },
        _ => CreateAdminError::Database(error),
    }
}

impl Storage {
    /// Create an Admin on behalf of the signed-in Admin, with the
    /// `admin_created` audit entry naming both in the same transaction.
    ///
    /// # Errors
    ///
    /// Returns [`CreateAdminError::InvalidLogin`] or
    /// [`CreateAdminError::TakenLogin`] when the login breaks the domain or is
    /// in use, and [`CreateAdminError::Database`] when a read or write fails.
    pub async fn create_admin_by(
        &self,
        actor_id: AdminId,
        login: &str,
        password_hash: &str,
    ) -> Result<AdminRow, CreateAdminError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(CreateAdminError::Database)?;
        let created = sqlx::query!(
            "INSERT INTO admin (login, password_hash) VALUES ($1::text, $2::text)
             RETURNING id, created_at",
            login,
            password_hash
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| create_admin_error(login, error))?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'admin_created')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(CreateAdminError::Database)?;
        sqlx::query!(
            "INSERT INTO admin_action_admin (action_id, admin_id) VALUES ($1, $2)",
            action,
            created.id
        )
        .execute(&mut *tx)
        .await
        .map_err(CreateAdminError::Database)?;
        tx.commit().await.map_err(CreateAdminError::Database)?;
        Ok(AdminRow {
            id: AdminId::new(created.id),
            login: login.to_string(),
            created_at: created.created_at,
            disabled: false,
            declared: false,
        })
    }

    /// Disable an Admin on behalf of the signed-in Admin, with the
    /// `admin_disabled` audit entry naming both in the same transaction. 0008's
    /// trigger ends the disabled Admin's sessions in that transaction too.
    ///
    /// # Errors
    ///
    /// Returns [`DisableAdminError::SelfDisable`],
    /// [`DisableAdminError::NotFound`], [`DisableAdminError::AlreadyDisabled`]
    /// or [`DisableAdminError::Declared`] when the Admin cannot be disabled,
    /// and [`DisableAdminError::Database`] when a write fails.
    pub async fn disable_admin(
        &self,
        actor_id: AdminId,
        target_id: AdminId,
    ) -> Result<(), DisableAdminError> {
        if actor_id == target_id {
            return Err(DisableAdminError::SelfDisable);
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(DisableAdminError::Database)?;
        let target = sqlx::query!(
            r#"
            SELECT EXISTS (
                     SELECT 1 FROM admin_disabled d WHERE d.admin_id = a.id
                   ) AS "disabled!",
                   EXISTS (
                     SELECT 1 FROM admin_declared d WHERE d.admin_id = a.id
                   ) AS "declared!"
              FROM admin a
             WHERE a.id = $1
            "#,
            target_id.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(DisableAdminError::Database)?;
        let Some(target) = target else {
            return Err(DisableAdminError::NotFound);
        };
        if target.declared {
            return Err(DisableAdminError::Declared);
        }
        if target.disabled {
            return Err(DisableAdminError::AlreadyDisabled);
        }
        sqlx::query!(
            "INSERT INTO admin_disabled (admin_id) VALUES ($1)",
            target_id.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| {
            // The pre-check takes no lock, so a declare that commits after it
            // only 0024's trigger sees, and it names the rule in CONSTRAINT.
            if let sqlx::Error::Database(database) = &error
                && database.constraint() == Some("admin_disabled_not_declared")
            {
                return DisableAdminError::Declared;
            }
            DisableAdminError::Database(error)
        })?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'admin_disabled')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(DisableAdminError::Database)?;
        sqlx::query!(
            "INSERT INTO admin_action_admin (action_id, admin_id) VALUES ($1, $2)",
            action,
            target_id.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(DisableAdminError::Database)?;
        tx.commit().await.map_err(DisableAdminError::Database)?;
        Ok(())
    }

    /// Pause a Source's crawl on behalf of the signed-in Admin, with the
    /// `source_paused` audit entry naming the Source in the same transaction.
    /// An already paused Source stays paused and nothing is logged, because
    /// the action changed nothing.
    ///
    /// # Errors
    ///
    /// Returns [`SourceControlError::NotFound`] for an unknown Source and
    /// [`SourceControlError::Database`] when a write fails.
    pub async fn pause_source(
        &self,
        actor_id: AdminId,
        name: &str,
    ) -> Result<(), SourceControlError> {
        self.set_source_pause(actor_id, name, true).await
    }

    /// Resume a Source's crawl on behalf of the signed-in Admin, with the
    /// `source_resumed` audit entry naming the Source in the same transaction.
    /// A Source that was not paused stays as it is and nothing is logged,
    /// because there was nothing to resume.
    ///
    /// # Errors
    ///
    /// Returns [`SourceControlError::NotFound`] for an unknown Source and
    /// [`SourceControlError::Database`] when a write fails.
    pub async fn resume_source(
        &self,
        actor_id: AdminId,
        name: &str,
    ) -> Result<(), SourceControlError> {
        self.set_source_pause(actor_id, name, false).await
    }

    /// Pause or resume a Source in one transaction with its audit entry, and
    /// write neither when the Source was already in that state.
    async fn set_source_pause(
        &self,
        actor_id: AdminId,
        name: &str,
        pause: bool,
    ) -> Result<(), SourceControlError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(SourceControlError::database("the Source action failed"))?;
        let source: i16 = sqlx::query_scalar!("SELECT id FROM source WHERE name = $1::text", name)
            .fetch_optional(&mut *tx)
            .await
            .map_err(SourceControlError::database("the Source action failed"))?
            .ok_or_else(|| SourceControlError::NotFound(name.to_string()))?;
        let changed = if pause {
            sqlx::query!(
                "INSERT INTO source_pause (source_id, paused_by) VALUES ($1, $2)
             ON CONFLICT (source_id) DO NOTHING",
                source,
                actor_id.get()
            )
            .execute(&mut *tx)
            .await
            .map_err(SourceControlError::database("the Source action failed"))?
            .rows_affected()
        } else {
            sqlx::query!("DELETE FROM source_pause WHERE source_id = $1", source)
                .execute(&mut *tx)
                .await
                .map_err(SourceControlError::database("the Source action failed"))?
                .rows_affected()
        };
        if changed == 0 {
            return Ok(());
        }
        let action: i64 = if pause {
            sqlx::query_scalar!(
                "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'source_paused')
             RETURNING id",
                actor_id.get()
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(SourceControlError::database("the Source action failed"))?
        } else {
            sqlx::query_scalar!(
                "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'source_resumed')
             RETURNING id",
                actor_id.get()
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(SourceControlError::database("the Source action failed"))?
        };
        sqlx::query!(
            "INSERT INTO admin_action_source (action_id, source_id) VALUES ($1, $2)",
            action,
            source
        )
        .execute(&mut *tx)
        .await
        .map_err(SourceControlError::database("the Source action failed"))?;
        tx.commit()
            .await
            .map_err(SourceControlError::database("the Source action failed"))
    }

    /// Set the Storage Budget on behalf of the signed-in Admin, with the
    /// `storage_budget_set` audit entry recording the budget in bytes in the
    /// same transaction. The override replaces any earlier one.
    ///
    /// # Errors
    ///
    /// Returns [`SourceControlError::Database`] when a read or write fails.
    pub async fn set_storage_budget(
        &self,
        actor_id: AdminId,
        budget: Bytes,
    ) -> Result<(), SourceControlError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(SourceControlError::database(
                "starting the Storage Budget transaction",
            ))?;
        sqlx::query!(
            "INSERT INTO storage_budget_override (budget, set_by)
             VALUES ($1::bigint::byte_budget, $2)
             ON CONFLICT ((true)) DO UPDATE
                SET budget = EXCLUDED.budget,
                    set_by = EXCLUDED.set_by,
                    set_at = EXCLUDED.set_at",
            budget.get(),
            actor_id.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(SourceControlError::database(
            "writing the Storage Budget override",
        ))?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'storage_budget_set')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(SourceControlError::database(
            "recording the storage_budget_set action",
        ))?;
        sqlx::query!(
            "INSERT INTO admin_action_storage_budget (action_id, budget)
             VALUES ($1, $2::bigint::byte_budget)",
            action,
            budget.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(SourceControlError::database(
            "recording the Storage Budget parameter",
        ))?;
        tx.commit().await.map_err(SourceControlError::database(
            "committing the Storage Budget",
        ))
    }

    /// Clear the Storage Budget override on behalf of the signed-in Admin,
    /// with the `storage_budget_cleared` audit entry in the same transaction.
    /// `RUNWAY_STORAGE_BUDGET` applies again.
    ///
    /// # Errors
    ///
    /// Returns [`SourceControlError::Database`] when a read or write fails.
    pub async fn clear_storage_budget(&self, actor_id: AdminId) -> Result<(), SourceControlError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(SourceControlError::database(
                "starting the Storage Budget transaction",
            ))?;
        sqlx::query!("DELETE FROM storage_budget_override")
            .execute(&mut *tx)
            .await
            .map_err(SourceControlError::database(
                "clearing the Storage Budget override",
            ))?;
        sqlx::query!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'storage_budget_cleared')",
            actor_id.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(SourceControlError::database(
            "recording the storage_budget_cleared action",
        ))?;
        tx.commit().await.map_err(SourceControlError::database(
            "committing the Storage Budget",
        ))
    }

    /// Merge one Designer into another and cascade the loser's Collections
    /// whose Season, Category and Gender match one of the survivor side's.
    /// `survivor` and `merged` are both Designer ids; the loser's other
    /// Collections stay where they are. The Merge, every Collection Merge and
    /// their audit entries commit in one transaction, or not at all.
    ///
    /// # Errors
    ///
    /// Returns [`DesignerMergeError::NotFound`],
    /// [`DesignerMergeError::SelfMerge`],
    /// [`DesignerMergeError::AlreadyMerged`],
    /// [`DesignerMergeError::Cycle`] or [`DesignerMergeError::Hidden`] when
    /// the merge is refused, and [`DesignerMergeError::Database`] when a read
    /// or write fails.
    pub async fn merge_designers(
        &self,
        actor_id: AdminId,
        survivor: DesignerId,
        merged: DesignerId,
    ) -> Result<(), DesignerMergeError> {
        self.merge_designers_as(actor_id, survivor, merged, "designers_merged")
            .await
    }

    /// Approve a Merge Candidate: the same Merge as a manual one, with the
    /// `merge_candidate_approved` audit entry in place of `designers_merged`.
    ///
    /// # Errors
    ///
    /// Returns [`DesignerMergeError::NotFound`],
    /// [`DesignerMergeError::SelfMerge`],
    /// [`DesignerMergeError::AlreadyMerged`],
    /// [`DesignerMergeError::Cycle`] or [`DesignerMergeError::Hidden`] when
    /// the merge is refused, and [`DesignerMergeError::Database`] when a read
    /// or write fails.
    pub async fn approve_merge_candidate(
        &self,
        actor_id: AdminId,
        survivor: DesignerId,
        merged: DesignerId,
    ) -> Result<(), DesignerMergeError> {
        self.merge_designers_as(actor_id, survivor, merged, "merge_candidate_approved")
            .await
    }

    async fn merge_designers_as(
        &self,
        actor_id: AdminId,
        survivor: DesignerId,
        merged: DesignerId,
        kind: &str,
    ) -> Result<(), DesignerMergeError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| designer_merge_error(error, survivor, merged))?;

        let merged_parent = sqlx::query_scalar!(
            "SELECT merged_into_id FROM designer WHERE id = $1",
            merged.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;
        let Some(merged_parent) = merged_parent else {
            return Err(DesignerMergeError::NotFound(merged));
        };
        let survivor_parent = sqlx::query_scalar!(
            "SELECT merged_into_id FROM designer WHERE id = $1",
            survivor.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;
        if survivor_parent.is_none() {
            return Err(DesignerMergeError::NotFound(survivor));
        }

        if survivor == merged {
            return Err(DesignerMergeError::SelfMerge);
        }
        if merged_parent.is_some() {
            return Err(DesignerMergeError::AlreadyMerged(merged));
        }

        let visible = sqlx::query_scalar!(
            "SELECT designer_visible($1) AND designer_visible($2)",
            survivor.get(),
            merged.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;
        if visible != Some(true) {
            return Err(DesignerMergeError::Hidden);
        }

        let cycle = sqlx::query_scalar!(
            r#"
            WITH RECURSIVE chain (id, merged_into_id) AS (
                SELECT d.id, d.merged_into_id
                  FROM designer d
                 WHERE d.id = $1
                UNION
                SELECT d.id, d.merged_into_id
                  FROM designer d
                  JOIN chain ON d.id = chain.merged_into_id
            )
            SELECT EXISTS (SELECT 1 FROM chain WHERE id = $2)
            "#,
            survivor.get(),
            merged.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;
        if cycle == Some(true) {
            return Err(DesignerMergeError::Cycle { survivor, merged });
        }

        // The loser side is the loser and every Designer merged into it; the
        // survivor side is likewise the survivor and every Designer merged
        // into it. A Collection Merge targets the survivor's own Collection
        // when both sides have one. Read the sides before the loser points at
        // the survivor, or the loser's side would grow to include the
        // survivor.
        let cascades = sqlx::query!(
            r#"
            WITH RECURSIVE
                loser_designers (id) AS (
                    SELECT id FROM designer WHERE id = $2
                    UNION
                    SELECT d.id
                      FROM designer d
                      JOIN loser_designers l ON d.merged_into_id = l.id
                ),
                survivor_designers (id) AS (
                    SELECT id FROM designer WHERE id = $1
                    UNION
                    SELECT d.id
                      FROM designer d
                      JOIN survivor_designers s ON d.merged_into_id = s.id
                ),
                survivor_collections AS (
                    SELECT c.id, c.season_year, c.season_term, c.category, c.gender,
                           row_number() OVER (
                               PARTITION BY c.season_year, c.season_term,
                                            c.category, c.gender
                               ORDER BY (c.designer_id = $1) DESC, c.id
                           ) AS rank
                      FROM collection c
                     WHERE c.designer_id IN (SELECT id FROM survivor_designers)
                       AND c.merged_into_id IS NULL
                ),
                loser_collections AS (
                    SELECT c.id, c.season_year, c.season_term, c.category, c.gender
                      FROM collection c
                     WHERE c.designer_id IN (SELECT id FROM loser_designers)
                       AND c.merged_into_id IS NULL
                )
            SELECT l.id AS merged_id, s.id AS survivor_id
              FROM loser_collections l
              JOIN survivor_collections s
                ON s.season_year = l.season_year
               AND s.season_term = l.season_term
               AND s.category = l.category
               AND s.gender = l.gender
             WHERE s.rank = 1
             ORDER BY l.id
            "#,
            survivor.get(),
            merged.get()
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;

        sqlx::query!(
            "UPDATE designer SET merged_into_id = $1 WHERE id = $2",
            survivor.get(),
            merged.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;

        // The action kind is a Postgres enum that the two callers pass as a
        // string, and the macro has no mapping for the enum type; `as _` binds
        // it as text, which is what the runtime query did.
        let designers_action = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind)
             VALUES ($1, $2::admin_action_kind)
             RETURNING id",
            actor_id.get(),
            kind as _
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;
        sqlx::query!(
            "INSERT INTO admin_action_designer (action_id, designer_id, role)
             VALUES ($1, $2, 'survivor'), ($1, $3, 'merged')",
            designers_action,
            survivor.get(),
            merged.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| designer_merge_error(error, survivor, merged))?;

        for cascade in cascades {
            let merged_collection = cascade.merged_id;
            let survivor_collection = cascade.survivor_id;
            let updated = sqlx::query_scalar!(
                "UPDATE collection SET merged_into_id = $1
                  WHERE id = $2 AND merged_into_id IS NULL
                 RETURNING id",
                survivor_collection,
                merged_collection
            )
            .fetch_optional(&mut *tx)
            .await
            .map_err(|error| designer_merge_error(error, survivor, merged))?;
            if updated.is_none() {
                continue;
            }
            let action = sqlx::query_scalar!(
                "INSERT INTO admin_action (admin_id, kind)
                 VALUES ($1, 'collections_merged')
                 RETURNING id",
                actor_id.get()
            )
            .fetch_one(&mut *tx)
            .await
            .map_err(|error| designer_merge_error(error, survivor, merged))?;
            sqlx::query!(
                "INSERT INTO admin_action_collection (action_id, collection_id, role)
                 VALUES ($1, $2, 'survivor'), ($1, $3, 'merged')",
                action,
                survivor_collection,
                merged_collection
            )
            .execute(&mut *tx)
            .await
            .map_err(|error| designer_merge_error(error, survivor, merged))?;
        }

        tx.commit()
            .await
            .map_err(|error| designer_merge_error(error, survivor, merged))
    }

    /// One page of Merge Candidates: pairs of surviving, visible Designers
    /// whose normalised names are at least `threshold` similar, highest
    /// similarity first. Rejected pairs are left out.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn merge_candidates(
        &self,
        threshold: f32,
        after: Option<&MergeCandidatePosition>,
        limit: i64,
    ) -> Result<MergeCandidatePage, Error> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("beginning the Merge Candidates read"))?;
        let _ = sqlx::query_scalar!(
            "SELECT set_config('pg_trgm.similarity_threshold', $1::text, true)",
            threshold.to_string()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::database("setting the Merge Candidate threshold"))?;
        let mut rows = sqlx::query!(
            r#"
            WITH candidates AS (
              SELECT a.id AS designer_id,
                     b.id AS other_designer_id,
                     similarity(normalise_name(a.name), normalise_name(b.name))::real
                       AS similarity
                FROM designer a
                JOIN designer b
                  ON normalise_name(a.name) % normalise_name(b.name)
                 AND a.id < b.id
               WHERE a.merged_into_id IS NULL
                 AND b.merged_into_id IS NULL
                 AND designer_visible(a.id)
                 AND designer_visible(b.id)
                 AND NOT EXISTS (
                   SELECT 1
                     FROM merge_candidate_rejection r
                    WHERE r.designer_id = a.id
                      AND r.other_designer_id = b.id
                 )
            )
            SELECT c.designer_id AS "designer_id!",
                   c.other_designer_id AS "other_designer_id!",
                   c.similarity AS "similarity!",
                   a.name::text AS "designer_name!",
                   b.name::text AS "other_name!"
              FROM candidates c
              JOIN designer a ON a.id = c.designer_id
              JOIN designer b ON b.id = c.other_designer_id
             WHERE ($1::real IS NULL
                    OR c.similarity < $1
                    OR (c.similarity = $1
                        AND (c.designer_id > $2
                             OR (c.designer_id = $2
                                 AND c.other_designer_id > $3))))
             ORDER BY c.similarity DESC, c.designer_id, c.other_designer_id
             LIMIT $4
            "#,
            after.map(|position| position.similarity),
            after.map(|position| position.designer_id.get()),
            after.map(|position| position.other_designer_id.get()),
            limit + 1
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(Error::database("reading Merge Candidates"))?;
        tx.commit()
            .await
            .map_err(Error::database("committing the Merge Candidates read"))?;

        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| MergeCandidatePosition {
                similarity: row.similarity,
                designer_id: DesignerId::new(row.designer_id),
                other_designer_id: DesignerId::new(row.other_designer_id),
            })
        } else {
            None
        };

        let ids: Vec<i64> = rows
            .iter()
            .flat_map(|row| [row.designer_id, row.other_designer_id])
            .collect();
        let mut source_names: HashMap<DesignerId, Vec<String>> = HashMap::new();
        let mut collection_counts: HashMap<DesignerId, i64> = HashMap::new();
        let mut thumbnails: HashMap<DesignerId, Vec<String>> = HashMap::new();
        if !ids.is_empty() {
            for link in sqlx::query!(
                r#"
                SELECT designer_id AS "designer_id!", name::text AS "name!"
                  FROM designer_source_link
                 WHERE designer_id = ANY($1)
                 ORDER BY designer_id, source_id
                "#,
                &ids
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("reading Merge Candidates' Source Links"))?
            {
                source_names
                    .entry(DesignerId::new(link.designer_id))
                    .or_default()
                    .push(link.name);
            }
            for count in sqlx::query!(
                r#"
                SELECT designer_id AS "designer_id!", count(*) AS "count!"
                  FROM collection
                 WHERE designer_id = ANY($1)
                   AND merged_into_id IS NULL
                 GROUP BY designer_id
                "#,
                &ids
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("counting Merge Candidates' Collections"))?
            {
                collection_counts.insert(DesignerId::new(count.designer_id), count.count);
            }
            for thumbnail in sqlx::query!(
                r#"
                SELECT designer_id AS "designer_id!",
                       encode(sha256, 'hex') AS "sha256!"
                  FROM (
                    SELECT c.designer_id, r.sha256,
                           row_number() OVER (
                               PARTITION BY c.designer_id ORDER BY i.id
                           ) AS rank
                      FROM image i
                      JOIN image_collection ic
                        ON ic.source_id = i.source_id
                       AND ic.ref = i.image_collection_ref
                      JOIN collection c ON c.id = ic.collection_id
                      JOIN rendition r
                        ON r.image_id = i.id
                       AND r.kind = 'thumbnail'::rendition_kind
                     WHERE c.designer_id = ANY($1)
                       AND c.merged_into_id IS NULL
                  ) ranked
                 WHERE rank <= 4
                 ORDER BY designer_id, rank
                "#,
                &ids
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("reading Merge Candidates' thumbnails"))?
            {
                thumbnails
                    .entry(DesignerId::new(thumbnail.designer_id))
                    .or_default()
                    .push(thumbnail.sha256);
            }
        }

        let mut side = |id: DesignerId, name: String| MergeCandidateSide {
            id,
            name,
            source_names: source_names.remove(&id).unwrap_or_default(),
            collection_count: collection_counts.get(&id).copied().unwrap_or(0),
            thumbnails: thumbnails.remove(&id).unwrap_or_default(),
        };
        let candidates = rows
            .into_iter()
            .map(|row| MergeCandidate {
                similarity: row.similarity,
                designer: side(DesignerId::new(row.designer_id), row.designer_name),
                other: side(DesignerId::new(row.other_designer_id), row.other_name),
            })
            .collect();
        Ok(MergeCandidatePage { candidates, next })
    }

    /// Reject a Merge Candidate on behalf of the signed-in Admin, with the
    /// `merge_candidate_rejected` audit entry naming both Designers in the same
    /// transaction. The pair is stored once, lower id first, so rejecting it
    /// again in either order changes nothing.
    ///
    /// # Errors
    ///
    /// Returns [`RejectMergeCandidateError::NotFound`] for an unknown Designer,
    /// [`RejectMergeCandidateError::SameDesigner`] when both ids match, and
    /// [`RejectMergeCandidateError::Database`] when a write fails.
    pub async fn reject_merge_candidate(
        &self,
        actor_id: AdminId,
        designer: DesignerId,
        other: DesignerId,
    ) -> Result<(), RejectMergeCandidateError> {
        if designer == other {
            return Err(RejectMergeCandidateError::SameDesigner);
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(RejectMergeCandidateError::Database)?;
        let found = sqlx::query_scalar!(
            "SELECT id FROM designer WHERE id = ANY($1)",
            &[designer.get(), other.get()]
        )
        .fetch_all(&mut *tx)
        .await
        .map_err(RejectMergeCandidateError::Database)?;
        for id in [designer, other] {
            if !found.contains(&id.get()) {
                return Err(RejectMergeCandidateError::NotFound(id));
            }
        }
        let (lower, higher) = (designer.min(other), designer.max(other));
        let inserted = sqlx::query_scalar!(
            "INSERT INTO merge_candidate_rejection
                    (designer_id, other_designer_id, rejected_by)
             VALUES ($1, $2, $3)
             ON CONFLICT (designer_id, other_designer_id) DO NOTHING
             RETURNING designer_id",
            lower.get(),
            higher.get(),
            actor_id.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(RejectMergeCandidateError::Database)?;
        if inserted.is_none() {
            tx.commit()
                .await
                .map_err(RejectMergeCandidateError::Database)?;
            return Ok(());
        }
        let action = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind)
             VALUES ($1, 'merge_candidate_rejected')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(RejectMergeCandidateError::Database)?;
        sqlx::query!(
            "INSERT INTO admin_action_designer (action_id, designer_id, role)
             VALUES ($1, $2, 'subject'), ($1, $3, 'subject')",
            action,
            lower.get(),
            higher.get(),
        )
        .execute(&mut *tx)
        .await
        .map_err(RejectMergeCandidateError::Database)?;
        tx.commit()
            .await
            .map_err(RejectMergeCandidateError::Database)
    }

    /// Merge one Collection into another by hand, setting the loser's Merge
    /// pointer and writing the `collections_merged` audit entry in the same
    /// transaction. Both must be visible, share Season, Category and Gender,
    /// and have the same Designer once both Designer Merge chains are resolved.
    ///
    /// # Errors
    ///
    /// Returns [`CollectionMergeError::NotFound`],
    /// [`CollectionMergeError::SelfMerge`],
    /// [`CollectionMergeError::AlreadyMerged`],
    /// [`CollectionMergeError::Cycle`], [`CollectionMergeError::Hidden`] or
    /// [`CollectionMergeError::Mismatch`] when the merge is refused, and
    /// [`CollectionMergeError::Database`] when a read or write fails.
    pub async fn merge_collections(
        &self,
        actor_id: AdminId,
        survivor: CollectionId,
        merged: CollectionId,
    ) -> Result<(), CollectionMergeError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| collection_merge_error(error, survivor, merged))?;

        let merged_parent = sqlx::query_scalar!(
            "SELECT merged_into_id FROM collection WHERE id = $1",
            merged.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        let Some(merged_parent) = merged_parent else {
            return Err(CollectionMergeError::NotFound(merged));
        };
        let survivor_parent = sqlx::query_scalar!(
            "SELECT merged_into_id FROM collection WHERE id = $1",
            survivor.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        if survivor_parent.is_none() {
            return Err(CollectionMergeError::NotFound(survivor));
        }

        if survivor == merged {
            return Err(CollectionMergeError::SelfMerge);
        }
        if merged_parent.is_some() {
            return Err(CollectionMergeError::AlreadyMerged(merged));
        }

        let visible = sqlx::query_scalar!(
            "SELECT collection_visible($1) AND collection_visible($2)",
            survivor.get(),
            merged.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        if visible != Some(true) {
            return Err(CollectionMergeError::Hidden);
        }

        let cycle = sqlx::query_scalar!(
            r#"
            WITH RECURSIVE chain (id, merged_into_id) AS (
                SELECT c.id, c.merged_into_id
                  FROM collection c
                 WHERE c.id = $1
                UNION
                SELECT c.id, c.merged_into_id
                  FROM collection c
                  JOIN chain ON c.id = chain.merged_into_id
            )
            SELECT EXISTS (SELECT 1 FROM chain WHERE id = $2)
            "#,
            survivor.get(),
            merged.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        if cycle == Some(true) {
            return Err(CollectionMergeError::Cycle { survivor, merged });
        }

        let row = sqlx::query!(
            r#"
            WITH RECURSIVE
                survivor_chain (id, merged_into_id) AS (
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                     WHERE d.id = (SELECT designer_id FROM collection WHERE id = $1)
                    UNION
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                      JOIN survivor_chain c ON d.id = c.merged_into_id
                ),
                merged_chain (id, merged_into_id) AS (
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                     WHERE d.id = (SELECT designer_id FROM collection WHERE id = $2)
                    UNION
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                      JOIN merged_chain c ON d.id = c.merged_into_id
                )
            SELECT s.season_year = m.season_year
                   AND s.season_term = m.season_term AS same_season,
                   s.category = m.category AS same_category,
                   s.gender = m.gender AS same_gender,
                   (SELECT id FROM survivor_chain WHERE merged_into_id IS NULL)
                     = (SELECT id FROM merged_chain WHERE merged_into_id IS NULL)
                     AS same_designer
              FROM collection s, collection m
             WHERE s.id = $1 AND m.id = $2
            "#,
            survivor.get(),
            merged.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        for (field, same) in [
            ("Season", row.same_season.unwrap_or(false)),
            ("Category", row.same_category.unwrap_or(false)),
            ("Gender", row.same_gender.unwrap_or(false)),
            ("the Designer", row.same_designer.unwrap_or(false)),
        ] {
            if !same {
                return Err(CollectionMergeError::Mismatch(field));
            }
        }

        let updated = sqlx::query_scalar!(
            "UPDATE collection SET merged_into_id = $1
              WHERE id = $2 AND merged_into_id IS NULL
             RETURNING id",
            survivor.get(),
            merged.get()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        if updated.is_none() {
            return Err(CollectionMergeError::AlreadyMerged(merged));
        }

        let action = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'collections_merged')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;
        sqlx::query!(
            "INSERT INTO admin_action_collection (action_id, collection_id, role)
             VALUES ($1, $2, 'survivor'), ($1, $3, 'merged')",
            action,
            survivor.get(),
            merged.get()
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| collection_merge_error(error, survivor, merged))?;

        tx.commit()
            .await
            .map_err(|error| collection_merge_error(error, survivor, merged))
    }

    /// Every Admin, enabled or disabled, oldest first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admins(&self) -> Result<Vec<AdminRow>, Error> {
        sqlx::query!(
            r#"
            SELECT a.id AS "id!",
                   a.login::text AS "login!",
                   a.created_at AS "created_at!",
                   EXISTS (
                     SELECT 1 FROM admin_disabled d WHERE d.admin_id = a.id
                   ) AS "disabled!",
                   EXISTS (
                     SELECT 1 FROM admin_declared d WHERE d.admin_id = a.id
                   ) AS "declared!"
              FROM admin a
             ORDER BY a.id
            "#
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the Admins"))
        .map(|rows| {
            rows.into_iter()
                .map(|row| AdminRow {
                    id: AdminId::new(row.id),
                    login: row.login,
                    created_at: row.created_at,
                    disabled: row.disabled,
                    declared: row.declared,
                })
                .collect()
        })
    }

    /// One page of the audit log, newest first: the actions before `before`,
    /// each with the targets and parameters its kind recorded.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_actions(
        &self,
        before: Option<AdminActionId>,
        limit: i64,
    ) -> Result<AdminActionPage, Error> {
        let rows = sqlx::query!(
            r#"
            SELECT a.id AS "id!",
                   a.admin_id AS "admin_id!",
                   adm.login::text AS "admin_login!",
                   a.acted_at AS "acted_at!",
                   a.kind::text AS "kind!"
              FROM admin_action a
              JOIN admin adm ON adm.id = a.admin_id
             WHERE ($1::bigint IS NULL OR a.id < $1)
             ORDER BY a.id DESC
             LIMIT $2
            "#,
            before.map(|id| id.get()),
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the audit log"))?;

        let mut actions: Vec<AdminAction> = rows
            .into_iter()
            .map(|row| AdminAction {
                id: AdminActionId::new(row.id),
                admin_id: AdminId::new(row.admin_id),
                admin_login: row.admin_login,
                acted_at: row.acted_at,
                kind: row.kind,
                targets: Vec::new(),
                parameters: Vec::new(),
            })
            .collect();
        let next = if actions.len() as i64 > limit {
            actions.truncate(limit as usize);
            actions.last().map(|action| action.id)
        } else {
            None
        };
        let ids: Vec<i64> = actions.iter().map(|action| action.id.get()).collect();
        if ids.is_empty() {
            return Ok(AdminActionPage {
                actions,
                next: None,
            });
        }

        let targets = sqlx::query!(
            r#"
            SELECT t.action_id AS "action_id!",
                   t.kind AS "kind!",
                   t.record_id AS "id!",
                   t.label
              FROM (
                SELECT t.action_id, 'admin'::text AS kind, t.admin_id AS record_id,
                       a.login::text AS label
                  FROM admin_action_admin t JOIN admin a ON a.id = t.admin_id
                UNION ALL
                SELECT t.action_id, 'client', t.client_id, c.name::text
                  FROM admin_action_client t JOIN client c ON c.id = t.client_id
                UNION ALL
                SELECT t.action_id, 'api_key', t.api_key_id, k.prefix::text
                  FROM admin_action_api_key t JOIN api_key k ON k.id = t.api_key_id
                UNION ALL
                SELECT t.action_id, 'source', t.source_id::bigint, s.name::text
                  FROM admin_action_source t JOIN source s ON s.id = t.source_id
                UNION ALL
                SELECT t.action_id, 'designer', t.designer_id,
                       d.name::text || ' (' || t.role::text || ')'
                  FROM admin_action_designer t
                  JOIN designer d ON d.id = t.designer_id
                UNION ALL
                SELECT t.action_id, 'collection', t.collection_id,
                       d.name::text || ' ' || c.season_year::text
                         || ' (' || t.role::text || ')'
                  FROM admin_action_collection t
                  JOIN collection c ON c.id = t.collection_id
                  JOIN designer d ON d.id = c.designer_id
                UNION ALL
                SELECT t.action_id, 'image_collection', t.image_collection_id,
                       ic.ref::text
                  FROM admin_action_image_collection t
                  JOIN image_collection ic ON ic.id = t.image_collection_id
                UNION ALL
                SELECT t.action_id, 'image', t.image_id, i.ref::text
                  FROM admin_action_image t JOIN image i ON i.id = t.image_id
                UNION ALL
                SELECT t.action_id, 'listing_page_work', t.work_id, NULL::text
                  FROM admin_action_listing_page_work t
                UNION ALL
                SELECT t.action_id, 'image_collection_fetch_work', t.work_id,
                       NULL::text
                  FROM admin_action_image_collection_fetch_work t
                UNION ALL
                SELECT t.action_id, 'image_download_work', t.work_id, NULL::text
                  FROM admin_action_image_download_work t
              ) t
             WHERE t.action_id = ANY($1)
             ORDER BY t.action_id DESC, t.kind, t.record_id
            "#,
            &ids
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the audit log's targets"))?;

        let parameters = sqlx::query!(
            r#"
            SELECT t.action_id AS "action_id!", t.parameter AS "parameter!"
              FROM (
                SELECT action_id, 'storage budget ' || budget::text AS parameter
                  FROM admin_action_storage_budget
                UNION ALL
                SELECT action_id,
                       'retried ' || queue::text || ', enqueued '
                         || enqueued::text
                  FROM admin_action_work_retry
                UNION ALL
                SELECT action_id, 'reason ' || reason::text
                  FROM admin_action_hide_reason
              ) t
             WHERE t.action_id = ANY($1)
             ORDER BY t.action_id DESC, t.parameter
            "#,
            &ids
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the audit log's parameters"))?;

        for target in targets {
            if let Some(action) = actions.iter_mut().find(|a| a.id.get() == target.action_id) {
                action.targets.push(AdminActionTarget {
                    kind: target.kind,
                    id: target.id,
                    label: target.label,
                });
            }
        }
        for parameter in parameters {
            if let Some(action) = actions
                .iter_mut()
                .find(|a| a.id.get() == parameter.action_id)
            {
                action.parameters.push(parameter.parameter);
            }
        }
        Ok(AdminActionPage { actions, next })
    }
}

// ---- Failed work: list it and retry it ----

impl Storage {
    /// The id of the Source a name names, or `None` when there is none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn source_id(&self, name: &str) -> Result<Option<SourceId>, Error> {
        Ok(
            sqlx::query_scalar!("SELECT id FROM source WHERE name = $1::text", name)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::database(format!("reading the Source {name}")))?
                .map(SourceId::new),
        )
    }

    /// One page of a queue's failed units for a Source, newest first, ending
    /// before `before` when that is given.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn failed_work(
        &self,
        source_id: SourceId,
        queue: WorkQueue,
        before: Option<WorkUnitId>,
        limit: i64,
    ) -> Result<FailedWorkPage, Error> {
        let before = before.map(WorkUnitId::get).unwrap_or(i64::MAX);
        let mut units: Vec<FailedWorkUnit> = match queue {
            WorkQueue::ListingPage => sqlx::query!(
                r#"
                SELECT id AS "id!", url::text AS "reference!",
                       attempts::integer AS "attempts!",
                       last_error::text AS "last_error!"
                  FROM listing_page_work
                 WHERE source_id = $1::smallint AND state = 'failed'
                   AND id < $2
                 ORDER BY id DESC
                 LIMIT $3
                "#,
                source_id.get(),
                before,
                limit + 1
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("reading the failed listing pages"))?
            .into_iter()
            .map(|row| FailedWorkUnit {
                id: WorkUnitId::ListingPage(ListingPageId::new(row.id)),
                reference: row.reference,
                attempts: row.attempts,
                last_error: row.last_error,
            })
            .collect(),
            WorkQueue::ImageCollectionFetch => sqlx::query!(
                r#"
                SELECT id AS "id!", image_collection_ref::text AS "reference!",
                       attempts::integer AS "attempts!",
                       last_error::text AS "last_error!"
                  FROM image_collection_fetch_work
                 WHERE source_id = $1::smallint AND state = 'failed'
                   AND id < $2
                 ORDER BY id DESC
                 LIMIT $3
                "#,
                source_id.get(),
                before,
                limit + 1
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("reading the failed Fetches"))?
            .into_iter()
            .map(|row| FailedWorkUnit {
                id: WorkUnitId::ImageCollectionFetch(ImageCollectionFetchId::new(row.id)),
                reference: row.reference,
                attempts: row.attempts,
                last_error: row.last_error,
            })
            .collect(),
            WorkQueue::ImageDownload => sqlx::query!(
                r#"
                SELECT id AS "id!", image_ref::text AS "reference!",
                       attempts::integer AS "attempts!",
                       last_error::text AS "last_error!"
                  FROM image_download_work
                 WHERE source_id = $1::smallint AND state = 'failed'
                   AND id < $2
                 ORDER BY id DESC
                 LIMIT $3
                "#,
                source_id.get(),
                before,
                limit + 1
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("reading the failed Image downloads"))?
            .into_iter()
            .map(|row| FailedWorkUnit {
                id: WorkUnitId::ImageDownload(ImageDownloadId::new(row.id)),
                reference: row.reference,
                attempts: row.attempts,
                last_error: row.last_error,
            })
            .collect(),
        };
        let next = if units.len() as i64 > limit {
            units.truncate(limit as usize);
            units.last().map(|unit| unit.id)
        } else {
            None
        };
        Ok(FailedWorkPage { units, next })
    }

    /// Retry every failed unit of one queue for a Source, recording the
    /// `failed_work_retried` action and its count in the same transaction.
    /// Returns how many units became pending.
    ///
    /// # Errors
    ///
    /// Returns [`RetryFailedWorkError::Database`] when a read or write fails.
    pub async fn retry_failed_work(
        &self,
        actor_id: AdminId,
        source_id: SourceId,
        queue: WorkQueue,
    ) -> Result<usize, RetryFailedWorkError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(RetryFailedWorkError::database("starting a retry"))?;
        let enqueued = match queue {
            WorkQueue::ListingPage => crate::enqueue_failed_listing_pages(&mut tx, source_id)
                .await
                .map_err(RetryFailedWorkError::database(
                    "enqueuing the failed listing pages again",
                ))?,
            WorkQueue::ImageCollectionFetch => crate::enqueue_failed_fetches(&mut tx, source_id)
                .await
                .map_err(RetryFailedWorkError::database(
                    "enqueuing the failed Fetches again",
                ))?,
            WorkQueue::ImageDownload => crate::enqueue_failed_downloads(&mut tx, source_id)
                .await
                .map_err(RetryFailedWorkError::database(
                "enqueuing the failed Image downloads again",
            ))?,
        };
        record_failed_work_retried(&mut tx, actor_id, source_id, queue, enqueued, None).await?;
        tx.commit()
            .await
            .map_err(RetryFailedWorkError::database("committing a retry"))?;
        Ok(enqueued)
    }

    /// Retry one failed unit, recording the `failed_work_retried` action that
    /// names it and its count in the same transaction. A unit already pending
    /// is not enqueued twice, so its count is 0.
    ///
    /// # Errors
    ///
    /// Returns [`RetryFailedWorkError::NotFound`] for an unknown unit and
    /// [`RetryFailedWorkError::Database`] when a read or write fails.
    pub async fn retry_failed_work_unit(
        &self,
        actor_id: AdminId,
        source_id: SourceId,
        unit: WorkUnitId,
    ) -> Result<usize, RetryFailedWorkError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(RetryFailedWorkError::database("starting a retry"))?;
        let enqueued = match unit {
            WorkUnitId::ListingPage(id) => {
                let failed = sqlx::query!(
                    r#"
                    SELECT url, order_key FROM listing_page_work
                     WHERE id = $1 AND source_id = $2::smallint
                       AND state = 'failed'
                    "#,
                    id.get(),
                    source_id.get()
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(RetryFailedWorkError::database(
                    "reading the failed listing page",
                ))?;
                let Some(failed) = failed else {
                    return Err(RetryFailedWorkError::NotFound);
                };
                let enqueued = sqlx::query_scalar!(
                    "INSERT INTO listing_page_work (source_id, url, order_key)
                     VALUES ($1::smallint, $2, $3)
                     ON CONFLICT (source_id, url)
                         WHERE state IN ('queued', 'running')
                     DO NOTHING
                     RETURNING id",
                    source_id.get(),
                    failed.url,
                    failed.order_key
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(RetryFailedWorkError::database(
                    "enqueuing the listing page again",
                ))?;
                enqueued.is_some() as usize
            }
            WorkUnitId::ImageCollectionFetch(id) => {
                let failed = sqlx::query!(
                    r#"
                    SELECT image_collection_ref, order_key
                      FROM image_collection_fetch_work
                     WHERE id = $1 AND source_id = $2::smallint
                       AND state = 'failed'
                    "#,
                    id.get(),
                    source_id.get()
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(RetryFailedWorkError::database("reading the failed Fetch"))?;
                let Some(failed) = failed else {
                    return Err(RetryFailedWorkError::NotFound);
                };
                let enqueued = sqlx::query_scalar!(
                    "INSERT INTO image_collection_fetch_work
                         (source_id, image_collection_ref, order_key)
                     VALUES ($1::smallint, $2, $3)
                     ON CONFLICT (source_id, image_collection_ref)
                         WHERE state IN ('queued', 'running')
                     DO NOTHING
                     RETURNING id",
                    source_id.get(),
                    failed.image_collection_ref,
                    failed.order_key
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(RetryFailedWorkError::database("enqueuing the Fetch again"))?;
                enqueued.is_some() as usize
            }
            WorkUnitId::ImageDownload(id) => {
                let failed = sqlx::query!(
                    r#"
                    SELECT image_ref, order_key FROM image_download_work
                     WHERE id = $1 AND source_id = $2::smallint
                       AND state = 'failed'
                    "#,
                    id.get(),
                    source_id.get()
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(RetryFailedWorkError::database(
                    "reading the failed download",
                ))?;
                let Some(failed) = failed else {
                    return Err(RetryFailedWorkError::NotFound);
                };
                let enqueued = sqlx::query_scalar!(
                    "INSERT INTO image_download_work (source_id, image_ref, order_key)
                     VALUES ($1::smallint, $2, $3)
                     ON CONFLICT (source_id, image_ref)
                         WHERE state IN ('queued', 'running')
                     DO NOTHING
                     RETURNING id",
                    source_id.get(),
                    failed.image_ref,
                    failed.order_key
                )
                .fetch_optional(&mut *tx)
                .await
                .map_err(RetryFailedWorkError::database(
                    "enqueuing the Image download again",
                ))?;
                enqueued.is_some() as usize
            }
        };
        record_failed_work_retried(
            &mut tx,
            actor_id,
            source_id,
            unit.queue(),
            enqueued,
            Some(unit),
        )
        .await?;
        tx.commit()
            .await
            .map_err(RetryFailedWorkError::database("committing a retry"))?;
        Ok(enqueued)
    }
}

/// Write a `failed_work_retried` action and its Source, count and, for a
/// one-unit retry, the unit it named, in the caller's transaction.
async fn record_failed_work_retried(
    conn: &mut PgConnection,
    actor_id: AdminId,
    source_id: SourceId,
    queue: WorkQueue,
    enqueued: usize,
    unit: Option<WorkUnitId>,
) -> Result<(), RetryFailedWorkError> {
    let action: i64 = sqlx::query_scalar!(
        "INSERT INTO admin_action (admin_id, kind)
         VALUES ($1, 'failed_work_retried')
         RETURNING id",
        actor_id.get()
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(RetryFailedWorkError::database("recording the retry action"))?;
    sqlx::query!(
        "INSERT INTO admin_action_source (action_id, source_id) VALUES ($1, $2)",
        action,
        source_id.get()
    )
    .execute(&mut *conn)
    .await
    .map_err(RetryFailedWorkError::database(
        "recording the retry's Source",
    ))?;
    sqlx::query!(
        "INSERT INTO admin_action_work_retry (action_id, queue, enqueued)
         VALUES ($1, $2::text::work_queue, $3::bigint::tally)",
        action,
        queue.as_str(),
        enqueued as i64
    )
    .execute(&mut *conn)
    .await
    .map_err(RetryFailedWorkError::database(
        "recording the retry's count",
    ))?;
    if let Some(unit) = unit {
        match unit {
            WorkUnitId::ListingPage(id) => sqlx::query!(
                "INSERT INTO admin_action_listing_page_work (action_id, work_id)
                 VALUES ($1, $2)",
                action,
                id.get()
            ),
            WorkUnitId::ImageCollectionFetch(id) => sqlx::query!(
                "INSERT INTO admin_action_image_collection_fetch_work
                     (action_id, work_id)
                 VALUES ($1, $2)",
                action,
                id.get()
            ),
            WorkUnitId::ImageDownload(id) => sqlx::query!(
                "INSERT INTO admin_action_image_download_work (action_id, work_id)
                 VALUES ($1, $2)",
                action,
                id.get()
            ),
        }
        .execute(&mut *conn)
        .await
        .map_err(RetryFailedWorkError::database("recording the retried unit"))?;
    }
    Ok(())
}

// ---- Browsing the catalogue from the Admin Console ----
//
// These reads differ from `catalogue.rs` in one way: they show every record,
// Hidden and merged ones included, and each carries the Hide that applies to
// it, itself or the record above it. The Console's own Rendition route reads
// any stored object, without 0017's visibility check.

use crate::catalogue::{
    CatalogueCity, CollectionFilter, CollectionPosition, DesignerPosition, DesignerSearchPosition,
    ImagePosition,
};
use crate::{Category, CityId, Designer, Gender, ImageCollectionKind, Season, SeasonTerm};

/// One Hide row as the helpers below read it.
#[derive(Debug, sqlx::FromRow)]
struct HideRow {
    hidden_by: String,
    reason: Option<String>,
    direct: bool,
}

/// Why a record is Hidden: the Admin who hid it, the reason when one was
/// given, and the record it was hidden through. `hidden` is false when no
/// Hidden row applies, in which case both strings are empty.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AdminHide {
    /// Whether a Hidden row applies.
    pub hidden: bool,
    /// The Admin who hid it, empty when not hidden.
    pub hidden_by: String,
    /// The reason given, empty when not hidden or none was given.
    pub reason: String,
    /// The record itself has the Hidden row, not one above it.
    pub direct: bool,
}

/// A Designer as the Console lists it, with its Merge pointer and Hide state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminDesigner {
    /// The Designer's id.
    pub id: DesignerId,
    /// The Designer's name.
    pub name: String,
    /// The Designer it was merged into, when merged.
    pub merged_into: Option<DesignerId>,
    /// Its Hide state.
    pub hide: AdminHide,
}

/// One page of Designers in normalised name order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminDesignerPage {
    /// The page's Designers.
    pub designers: Vec<AdminDesigner>,
    /// Where the next page starts, when there is one.
    pub next: Option<DesignerPosition>,
}

/// One page of a typo-tolerant Designer search, closest first.
#[derive(Debug, Clone, PartialEq)]
pub struct AdminDesignerSearchPage {
    /// The page's Designers, closest first.
    pub designers: Vec<AdminDesigner>,
    /// Where the next page starts, when there is one.
    pub next: Option<DesignerSearchPosition>,
}

/// One Source Link's name for a Designer, and the Source that gave it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminSourceLink {
    /// The Source that gave the name.
    pub source: String,
    /// The Source's name for the Designer.
    pub name: String,
}

/// A Collection with its direct Designer, its Merge pointer and its Hide state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminCollection {
    /// The Collection's id.
    pub id: CollectionId,
    /// Its direct Designer.
    pub designer: Designer,
    /// Its Season.
    pub season: Season,
    /// Its category.
    pub category: Category,
    /// Its gender.
    pub gender: Gender,
    /// The City it was shown in, when one is recorded.
    pub city: Option<CatalogueCity>,
    /// The Collection it was merged into, when merged.
    pub merged_into: Option<CollectionId>,
    /// Its Hide state.
    pub hide: AdminHide,
}

/// One page of a Designer's Collections, newest Season first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminCollectionPage {
    /// The page's Collections.
    pub collections: Vec<AdminCollection>,
    /// Where the next page starts, when there is one.
    pub next: Option<CollectionPosition>,
}

/// An Image Collection with its Source's reference and its Hide state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminImageCollection {
    /// The Image Collection's id.
    pub id: ImageCollectionId,
    /// What kind of Image Collection it is.
    pub kind: ImageCollectionKind,
    /// The Source's own reference for it.
    pub source_ref: String,
    /// The Collection it belongs to.
    pub collection_id: CollectionId,
    /// Its Hide state.
    pub hide: AdminHide,
}

/// One page of a Collection's Image Collections, by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminImageCollectionPage {
    /// The page's Image Collections.
    pub image_collections: Vec<AdminImageCollection>,
    /// Where the next page starts, when there is one.
    pub next: Option<ImageCollectionId>,
}

/// One stored size of an Image, named by the hex of its sha256.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminRendition {
    /// The sha256 of its bytes, as lowercase hex.
    pub sha256: String,
    /// Its width in pixels.
    pub width: i32,
    /// Its height in pixels.
    pub height: i32,
    /// The size of its bytes.
    pub byte_size: Bytes,
    /// Its MIME type.
    pub content_type: String,
}

/// An Image as the Console shows it, with whatever Renditions are stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminImage {
    /// The Image's id.
    pub id: ImageId,
    /// Its position on the page.
    pub position: i32,
    /// Whether the Source still lists it.
    pub listed: bool,
    /// When the Source last listed it.
    pub last_seen_at: chrono::DateTime<chrono::Utc>,
    /// The Source's own reference for it.
    pub source_ref: String,
    /// The Source's URL for it.
    pub source_url: String,
    /// Its Hide state.
    pub hide: AdminHide,
    /// Its thumbnail Rendition, when one is stored.
    pub thumbnail: Option<AdminRendition>,
    /// Its full Rendition, when one is stored.
    pub full: Option<AdminRendition>,
}

/// One page of an Image Collection's Images, in position order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminImagePage {
    /// The page's Images.
    pub images: Vec<AdminImage>,
    /// Where the next page starts, when there is one.
    pub next: Option<ImagePosition>,
}

/// An Image with the Image Collection and Collection above it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminImageDetail {
    /// The Image itself.
    pub image: AdminImage,
    /// The Image Collection above it.
    pub image_collection: AdminImageCollection,
    /// The Collection above that.
    pub collection: AdminCollection,
}

/// The kind of catalogue record an Admin hides or unhides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordKind {
    /// A Designer.
    Designer,
    /// A Collection.
    Collection,
    /// An Image Collection.
    ImageCollection,
    /// An Image.
    Image,
}

impl RecordKind {
    /// The table name, which is also the kind's name in the audit log.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Designer => "designer",
            Self::Collection => "collection",
            Self::ImageCollection => "image_collection",
            Self::Image => "image",
        }
    }

    /// The record's name in a sentence, such as "Image Collection".
    pub fn label(self) -> &'static str {
        match self {
            Self::Designer => "Designer",
            Self::Collection => "Collection",
            Self::ImageCollection => "Image Collection",
            Self::Image => "Image",
        }
    }

    fn id_column(self) -> &'static str {
        match self {
            Self::Designer => "designer_id",
            Self::Collection => "collection_id",
            Self::ImageCollection => "image_collection_id",
            Self::Image => "image_id",
        }
    }
}

/// A catalogue record's id, carrying its kind so a Hide names one record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordId {
    /// A Designer's id.
    Designer(DesignerId),
    /// A Collection's id.
    Collection(CollectionId),
    /// An Image Collection's id.
    ImageCollection(ImageCollectionId),
    /// An Image's id.
    Image(ImageId),
}

impl RecordId {
    /// The kind of record this id names.
    pub const fn kind(self) -> RecordKind {
        match self {
            Self::Designer(_) => RecordKind::Designer,
            Self::Collection(_) => RecordKind::Collection,
            Self::ImageCollection(_) => RecordKind::ImageCollection,
            Self::Image(_) => RecordKind::Image,
        }
    }

    /// The integer Postgres and JSON use for this id.
    pub const fn get(self) -> i64 {
        match self {
            Self::Designer(id) => id.get(),
            Self::Collection(id) => id.get(),
            Self::ImageCollection(id) => id.get(),
            Self::Image(id) => id.get(),
        }
    }

    /// This record's kind with the id a Merge read back from Postgres.
    fn with_id(self, id: i64) -> Self {
        match self {
            Self::Designer(_) => Self::Designer(DesignerId::new(id)),
            Self::Collection(_) => Self::Collection(CollectionId::new(id)),
            Self::ImageCollection(_) => Self::ImageCollection(ImageCollectionId::new(id)),
            Self::Image(_) => Self::Image(ImageId::new(id)),
        }
    }
}

impl fmt::Display for RecordId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// Why an Admin could not hide or unhide a record.
#[derive(Debug, thiserror::Error)]
pub enum HideRecordError {
    /// No record of that kind has the id.
    #[error("no such record")]
    NotFound,
    /// A merged record is hidden through the record it was merged into.
    #[error(
        "that {} is merged into {} {id}; hide {} {id} instead",
        id.kind().label(),
        id.kind().label(),
        id.kind().label()
    )]
    MergedInto {
        /// The record it was merged into, of the same kind as the one asked for.
        id: RecordId,
    },
    /// A reason must be at most 2000 characters.
    #[error("the reason must be at most 2000 characters")]
    InvalidReason,
    /// The database could not be read or written.
    #[error("changing the record's Hidden state failed")]
    Database(#[source] sqlx::Error),
    /// The record's Hide state could not be read.
    #[error(transparent)]
    Lookup(Error),
}

impl Storage {
    /// The Hide that applies to a record, itself or through what is above it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_hide(&self, id: RecordId) -> Result<AdminHide, Error> {
        match id {
            RecordId::Designer(id) => self.designer_hide(id).await,
            RecordId::Collection(id) => self.collection_hide(id).await,
            RecordId::ImageCollection(id) => self.image_collection_hide(id).await,
            RecordId::Image(id) => self.image_hide(id).await,
        }
    }

    /// Hide a record on behalf of the signed-in Admin, with the
    /// `record_hidden` audit entry naming it and the reason in the same
    /// transaction. A record already Hidden is unchanged, and its current
    /// state is answered.
    ///
    /// # Errors
    ///
    /// Returns [`HideRecordError::NotFound`],
    /// [`HideRecordError::MergedInto`] or [`HideRecordError::InvalidReason`]
    /// when the record cannot be hidden, [`HideRecordError::Lookup`] when its
    /// Hide state cannot be read, and [`HideRecordError::Database`] when a
    /// write fails.
    pub async fn hide_record(
        &self,
        actor_id: AdminId,
        id: RecordId,
        reason: Option<&str>,
    ) -> Result<AdminHide, HideRecordError> {
        let kind = id.kind();
        let integer = id.get();
        let reason = reason.map(str::trim).filter(|reason| !reason.is_empty());
        if reason.is_some_and(|reason| reason.chars().count() > 2000) {
            return Err(HideRecordError::InvalidReason);
        }
        let mut tx = self.pool.begin().await.map_err(HideRecordError::Database)?;

        match kind {
            RecordKind::Designer | RecordKind::Collection => {
                let query = format!("SELECT merged_into_id FROM {} WHERE id = $1", kind.as_str());
                let merged: Option<Option<i64>> = sqlx::query_scalar(AssertSqlSafe(query))
                    .bind(integer)
                    .fetch_optional(&mut *tx)
                    .await
                    .map_err(HideRecordError::Database)?;
                let Some(merged) = merged else {
                    return Err(HideRecordError::NotFound);
                };
                if let Some(survivor) = merged {
                    return Err(HideRecordError::MergedInto {
                        id: id.with_id(survivor),
                    });
                }
            }
            RecordKind::ImageCollection | RecordKind::Image => {
                let query = format!(
                    "SELECT EXISTS (SELECT 1 FROM {} WHERE id = $1)",
                    kind.as_str()
                );
                let exists: bool = sqlx::query_scalar(AssertSqlSafe(query))
                    .bind(integer)
                    .fetch_one(&mut *tx)
                    .await
                    .map_err(HideRecordError::Database)?;
                if !exists {
                    return Err(HideRecordError::NotFound);
                }
            }
        }

        let hidden_query = format!(
            "SELECT EXISTS (SELECT 1 FROM {}_hidden WHERE {} = $1)",
            kind.as_str(),
            kind.id_column()
        );
        let hidden: bool = sqlx::query_scalar(AssertSqlSafe(hidden_query))
            .bind(integer)
            .fetch_one(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;
        if hidden {
            tx.rollback().await.map_err(HideRecordError::Database)?;
            return self.admin_hide(id).await.map_err(HideRecordError::Lookup);
        }

        let hide_query = format!(
            "INSERT INTO {}_hidden ({}, hidden_by) VALUES ($1, $2)",
            kind.as_str(),
            kind.id_column()
        );
        sqlx::query(AssertSqlSafe(hide_query))
            .bind(integer)
            .bind(actor_id.get())
            .execute(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;
        if let Some(reason) = reason {
            let reason_query = format!(
                "INSERT INTO {}_hidden_reason ({}, reason) VALUES ($1, $2)",
                kind.as_str(),
                kind.id_column()
            );
            sqlx::query(AssertSqlSafe(reason_query))
                .bind(integer)
                .bind(reason)
                .execute(&mut *tx)
                .await
                .map_err(HideRecordError::Database)?;
        }

        let action = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'record_hidden')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(HideRecordError::Database)?;
        let target_query = if matches!(kind, RecordKind::Designer | RecordKind::Collection) {
            format!(
                "INSERT INTO admin_action_{} (action_id, {}, role)
                 VALUES ($1, $2, 'subject')",
                kind.as_str(),
                kind.id_column()
            )
        } else {
            format!(
                "INSERT INTO admin_action_{} (action_id, {}) VALUES ($1, $2)",
                kind.as_str(),
                kind.id_column()
            )
        };
        sqlx::query(AssertSqlSafe(target_query))
            .bind(action)
            .bind(integer)
            .execute(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;
        if let Some(reason) = reason {
            sqlx::query!(
                "INSERT INTO admin_action_hide_reason (action_id, reason) VALUES ($1, $2)",
                action,
                reason
            )
            .execute(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;
        }

        tx.commit().await.map_err(HideRecordError::Database)?;
        self.admin_hide(id).await.map_err(HideRecordError::Lookup)
    }

    /// Unhide a record on behalf of the signed-in Admin, deleting its Hidden
    /// row and the reason with it, and writing `record_unhidden` in the same
    /// transaction. A record with no Hidden row of its own is unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`HideRecordError::NotFound`] when the record does not exist,
    /// [`HideRecordError::Lookup`] when its Hide state cannot be read, and
    /// [`HideRecordError::Database`] when a write fails.
    pub async fn unhide_record(
        &self,
        actor_id: AdminId,
        id: RecordId,
    ) -> Result<AdminHide, HideRecordError> {
        let kind = id.kind();
        let integer = id.get();
        let mut tx = self.pool.begin().await.map_err(HideRecordError::Database)?;
        let exists_query = format!(
            "SELECT EXISTS (SELECT 1 FROM {} WHERE id = $1)",
            kind.as_str()
        );
        let exists: bool = sqlx::query_scalar(AssertSqlSafe(exists_query))
            .bind(integer)
            .fetch_one(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;
        if !exists {
            return Err(HideRecordError::NotFound);
        }

        let unhide_query = format!(
            "DELETE FROM {}_hidden WHERE {} = $1 RETURNING {}",
            kind.as_str(),
            kind.id_column(),
            kind.id_column()
        );
        let deleted: Option<i64> = sqlx::query_scalar(AssertSqlSafe(unhide_query))
            .bind(integer)
            .fetch_optional(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;
        if deleted.is_none() {
            tx.rollback().await.map_err(HideRecordError::Database)?;
            return self.admin_hide(id).await.map_err(HideRecordError::Lookup);
        }

        let action = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'record_unhidden')
             RETURNING id",
            actor_id.get()
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(HideRecordError::Database)?;
        let target_query = if matches!(kind, RecordKind::Designer | RecordKind::Collection) {
            format!(
                "INSERT INTO admin_action_{} (action_id, {}, role)
                 VALUES ($1, $2, 'subject')",
                kind.as_str(),
                kind.id_column()
            )
        } else {
            format!(
                "INSERT INTO admin_action_{} (action_id, {}) VALUES ($1, $2)",
                kind.as_str(),
                kind.id_column()
            )
        };
        sqlx::query(AssertSqlSafe(target_query))
            .bind(action)
            .bind(integer)
            .execute(&mut *tx)
            .await
            .map_err(HideRecordError::Database)?;

        tx.commit().await.map_err(HideRecordError::Database)?;
        self.admin_hide(id).await.map_err(HideRecordError::Lookup)
    }

    /// The Hide that applies to a Designer: its own or its Merge survivor's.
    async fn designer_hide(&self, id: DesignerId) -> Result<AdminHide, Error> {
        let row = sqlx::query_as!(
            HideRow,
            r#"
            WITH RECURSIVE chain (id, merged_into_id) AS (
                SELECT d.id, d.merged_into_id
                  FROM designer d
                 WHERE d.id = $1
                UNION
                SELECT d.id, d.merged_into_id
                  FROM designer d
                  JOIN chain ON d.id = chain.merged_into_id
            )
            SELECT a.login::text AS "hidden_by!",
                   r.reason::text AS "reason",
                   EXISTS (
                     SELECT 1 FROM designer_hidden d WHERE d.designer_id = $1
                   ) AS "direct!"
              FROM chain
              JOIN designer_hidden h ON h.designer_id = chain.id
              JOIN admin a ON a.id = h.hidden_by
              LEFT JOIN designer_hidden_reason r ON r.designer_id = h.designer_id
             LIMIT 1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Designer {id}'s Hide state"
        )))?;
        Ok(hide_from(row))
    }

    /// The Hide that applies to a Collection: itself or a Collection in its
    /// Merge chain, or the Designer of any of them.
    async fn collection_hide(&self, id: CollectionId) -> Result<AdminHide, Error> {
        let row = sqlx::query_as!(
            HideRow,
            r#"
            WITH RECURSIVE chain (id, merged_into_id, designer_id) AS (
                SELECT c.id, c.merged_into_id, c.designer_id
                  FROM collection c
                 WHERE c.id = $1
                UNION
                SELECT c.id, c.merged_into_id, c.designer_id
                  FROM collection c
                  JOIN chain ON c.id = chain.merged_into_id
            ),
            designer_chain (from_id, id, merged_into_id) AS (
                SELECT d.id, d.id, d.merged_into_id
                  FROM designer d
                 WHERE d.id IN (SELECT designer_id FROM chain)
                UNION
                SELECT dc.from_id, d.id, d.merged_into_id
                  FROM designer d
                  JOIN designer_chain dc ON d.id = dc.merged_into_id
            )
            SELECT a.login::text AS "hidden_by!",
                   hide.reason::text AS "reason",
                   EXISTS (
                     SELECT 1 FROM collection_hidden d WHERE d.collection_id = $1
                   ) AS "direct!"
              FROM (
                    SELECT ch.id AS hidden_id, 'collection'::text AS kind
                      FROM chain ch
                    UNION ALL
                    SELECT dc.id, 'designer'::text
                      FROM designer_chain dc
                     WHERE dc.merged_into_id IS NULL
                   ) targets
              JOIN LATERAL (
                    SELECT h.hidden_by,
                           cr.reason
                      FROM collection_hidden h
                      LEFT JOIN collection_hidden_reason cr
                        ON cr.collection_id = h.collection_id
                     WHERE targets.kind = 'collection'
                       AND h.collection_id = targets.hidden_id
                    UNION ALL
                    SELECT dh.hidden_by,
                           dr.reason
                      FROM designer_hidden dh
                      LEFT JOIN designer_hidden_reason dr
                        ON dr.designer_id = dh.designer_id
                     WHERE targets.kind = 'designer'
                       AND dh.designer_id = targets.hidden_id
                   ) hide ON true
              JOIN admin a ON a.id = hide.hidden_by
             LIMIT 1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Collection {id}'s Hide state"
        )))?;
        Ok(hide_from(row))
    }

    /// The Hide that applies to an Image Collection, its Collection or that
    /// Collection's Designer.
    async fn image_collection_hide(&self, id: ImageCollectionId) -> Result<AdminHide, Error> {
        let row = sqlx::query_as!(
            HideRow,
            r#"
            WITH RECURSIVE chain (id, merged_into_id, designer_id) AS (
                SELECT c.id, c.merged_into_id, c.designer_id
                  FROM collection c
                 WHERE c.id = (SELECT collection_id FROM image_collection WHERE id = $1)
                UNION
                SELECT c.id, c.merged_into_id, c.designer_id
                  FROM collection c
                  JOIN chain ON c.id = chain.merged_into_id
            ),
            designer_chain (from_id, id, merged_into_id) AS (
                SELECT d.id, d.id, d.merged_into_id
                  FROM designer d
                 WHERE d.id IN (SELECT designer_id FROM chain)
                UNION
                SELECT dc.from_id, d.id, d.merged_into_id
                  FROM designer d
                  JOIN designer_chain dc ON d.id = dc.merged_into_id
            )
            SELECT a.login::text AS "hidden_by!",
                   hide.reason::text AS "reason",
                   EXISTS (
                     SELECT 1 FROM image_collection_hidden d
                      WHERE d.image_collection_id = $1
                   ) AS "direct!"
              FROM (
                    SELECT $1::bigint AS hidden_id,
                           'image_collection'::text AS kind
                    UNION ALL
                    SELECT ch.id, 'collection'::text FROM chain ch
                    UNION ALL
                    SELECT dc.id, 'designer'::text
                      FROM designer_chain dc
                     WHERE dc.merged_into_id IS NULL
                   ) targets
              JOIN LATERAL (
                    SELECT h.hidden_by, ir.reason
                      FROM image_collection_hidden h
                      LEFT JOIN image_collection_hidden_reason ir
                        ON ir.image_collection_id = h.image_collection_id
                     WHERE targets.kind = 'image_collection'
                       AND h.image_collection_id = targets.hidden_id
                    UNION ALL
                    SELECT h.hidden_by, cr.reason
                      FROM collection_hidden h
                      LEFT JOIN collection_hidden_reason cr
                        ON cr.collection_id = h.collection_id
                     WHERE targets.kind = 'collection'
                       AND h.collection_id = targets.hidden_id
                    UNION ALL
                    SELECT dh.hidden_by, dr.reason
                      FROM designer_hidden dh
                      LEFT JOIN designer_hidden_reason dr
                        ON dr.designer_id = dh.designer_id
                     WHERE targets.kind = 'designer'
                       AND dh.designer_id = targets.hidden_id
                   ) hide ON true
              JOIN admin a ON a.id = hide.hidden_by
             LIMIT 1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Image Collection {id}'s Hide state"
        )))?;
        Ok(hide_from(row))
    }

    /// The Hide that applies to an Image, its Image Collection, Collection or
    /// that Collection's Designer.
    async fn image_hide(&self, id: ImageId) -> Result<AdminHide, Error> {
        let row = sqlx::query_as!(
            HideRow,
            r#"
            WITH RECURSIVE image_row (source_id, image_collection_ref) AS (
                SELECT i.source_id, i.image_collection_ref
                  FROM image i
                 WHERE i.id = $1
            ),
            image_collection_row (id, collection_id) AS (
                SELECT ic.id, ic.collection_id
                  FROM image_collection ic
                  JOIN image_row ir
                    ON ic.source_id = ir.source_id
                   AND ic.ref = ir.image_collection_ref
            ),
            chain (id, merged_into_id, designer_id) AS (
                SELECT c.id, c.merged_into_id, c.designer_id
                  FROM collection c
                 WHERE c.id = (SELECT collection_id FROM image_collection_row)
                UNION
                SELECT c.id, c.merged_into_id, c.designer_id
                  FROM collection c
                  JOIN chain ON c.id = chain.merged_into_id
            ),
            designer_chain (from_id, id, merged_into_id) AS (
                SELECT d.id, d.id, d.merged_into_id
                  FROM designer d
                 WHERE d.id IN (SELECT designer_id FROM chain)
                UNION
                SELECT dc.from_id, d.id, d.merged_into_id
                  FROM designer d
                  JOIN designer_chain dc ON d.id = dc.merged_into_id
            )
            SELECT a.login::text AS "hidden_by!",
                   hide.reason::text AS "reason",
                   EXISTS (
                     SELECT 1 FROM image_hidden d WHERE d.image_id = $1
                   ) AS "direct!"
              FROM (
                    SELECT $1::bigint AS hidden_id, 'image'::text AS kind
                    UNION ALL
                    SELECT ic.id, 'image_collection'::text
                      FROM image_collection_row ic
                    UNION ALL
                    SELECT ch.id, 'collection'::text FROM chain ch
                    UNION ALL
                    SELECT dc.id, 'designer'::text
                      FROM designer_chain dc
                     WHERE dc.merged_into_id IS NULL
                   ) targets
              JOIN LATERAL (
                    SELECT h.hidden_by, ir.reason
                      FROM image_hidden h
                      LEFT JOIN image_hidden_reason ir
                        ON ir.image_id = h.image_id
                     WHERE targets.kind = 'image'
                       AND h.image_id = targets.hidden_id
                    UNION ALL
                    SELECT h.hidden_by, ir.reason
                      FROM image_collection_hidden h
                      LEFT JOIN image_collection_hidden_reason ir
                        ON ir.image_collection_id = h.image_collection_id
                     WHERE targets.kind = 'image_collection'
                       AND h.image_collection_id = targets.hidden_id
                    UNION ALL
                    SELECT h.hidden_by, cr.reason
                      FROM collection_hidden h
                      LEFT JOIN collection_hidden_reason cr
                        ON cr.collection_id = h.collection_id
                     WHERE targets.kind = 'collection'
                       AND h.collection_id = targets.hidden_id
                    UNION ALL
                    SELECT dh.hidden_by, dr.reason
                      FROM designer_hidden dh
                      LEFT JOIN designer_hidden_reason dr
                        ON dr.designer_id = dh.designer_id
                     WHERE targets.kind = 'designer'
                       AND dh.designer_id = targets.hidden_id
                   ) hide ON true
              JOIN admin a ON a.id = hide.hidden_by
             LIMIT 1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!("reading Image {id}'s Hide state")))?;
        Ok(hide_from(row))
    }

    /// Up to `limit` Designers after `after`, Hidden and merged ones included,
    /// in normalised name order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_designers(
        &self,
        after: Option<&DesignerPosition>,
        limit: i64,
    ) -> Result<AdminDesignerPage, Error> {
        let name = after.map(|position| position.normalised_name.as_str());
        let id = after.map_or(DesignerId::new(0), |position| position.id);
        let mut rows = sqlx::query!(
            r#"
            SELECT d.id AS "id!",
                   d.name::text AS "name!",
                   d.merged_into_id,
                   normalise_name(d.name) AS "normalised_name!"
              FROM designer d
             WHERE ($1::text IS NULL OR (normalise_name(d.name), d.id) > ($1, $2))
             ORDER BY normalise_name(d.name), d.id
             LIMIT $3
            "#,
            name,
            id.get(),
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading a page of all Designers"))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| DesignerPosition {
                normalised_name: row.normalised_name.clone(),
                id: DesignerId::new(row.id),
            })
        } else {
            None
        };
        let mut designers = Vec::with_capacity(rows.len());
        for row in rows {
            let id = DesignerId::new(row.id);
            designers.push(AdminDesigner {
                id,
                name: row.name,
                merged_into: row.merged_into_id.map(DesignerId::new),
                hide: self.designer_hide(id).await?,
            });
        }
        Ok(AdminDesignerPage { designers, next })
    }

    /// Up to `limit` Designers nearest by trigram distance to `query`, Hidden
    /// and merged ones included, after `after`, closest first.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_designers_search(
        &self,
        query: &str,
        after: Option<&DesignerSearchPosition>,
        limit: i64,
    ) -> Result<AdminDesignerSearchPage, Error> {
        let (distance, name, id) = match after {
            Some(position) => (
                Some(position.distance),
                Some(position.normalised_name.as_str()),
                Some(position.id.get()),
            ),
            None => (None, None, None),
        };
        let mut rows = sqlx::query!(
            r#"
            SELECT d.id AS "id!",
                   d.name::text AS "name!",
                   d.merged_into_id,
                   normalise_name(d.name) AS "normalised_name!",
                   normalise_name(d.name) <-> normalise_name($1::text) AS "distance!"
              FROM designer d
             WHERE ($2::real IS NULL
                    OR normalise_name(d.name) <-> normalise_name($1::text) > $2
                    OR (normalise_name(d.name) <-> normalise_name($1::text) = $2
                        AND (normalise_name(d.name), d.id) > ($3::text, $4::bigint)))
             ORDER BY normalise_name(d.name) <-> normalise_name($1::text),
                      normalise_name(d.name),
                      d.id
             LIMIT $5
            "#,
            query,
            distance,
            name,
            id,
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("searching all Designers"))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| DesignerSearchPosition {
                distance: row.distance,
                normalised_name: row.normalised_name.clone(),
                id: DesignerId::new(row.id),
            })
        } else {
            None
        };
        let mut designers = Vec::with_capacity(rows.len());
        for row in rows {
            let id = DesignerId::new(row.id);
            designers.push(AdminDesigner {
                id,
                name: row.name,
                merged_into: row.merged_into_id.map(DesignerId::new),
                hide: self.designer_hide(id).await?,
            });
        }
        Ok(AdminDesignerSearchPage { designers, next })
    }

    /// One Designer, Hidden or merged, or `None` when the id names none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_designer(&self, id: DesignerId) -> Result<Option<AdminDesigner>, Error> {
        let row = sqlx::query!(
            r#"
            SELECT id AS "id!", name::text AS "name!", merged_into_id
              FROM designer
             WHERE id = $1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Designer {id} for the Console"
        )))?;
        match row {
            Some(row) => Ok(Some(AdminDesigner {
                id: DesignerId::new(row.id),
                name: row.name,
                merged_into: row.merged_into_id.map(DesignerId::new),
                hide: self.designer_hide(id).await?,
            })),
            None => Ok(None),
        }
    }

    /// Every Source Link's name for a Designer, in Source order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_designer_source_links(
        &self,
        id: DesignerId,
    ) -> Result<Vec<AdminSourceLink>, Error> {
        let rows = sqlx::query!(
            r#"
            SELECT s.name::text AS "source!", l.name::text AS "name!"
              FROM designer_source_link l
              JOIN source s ON s.id = l.source_id
             WHERE l.designer_id = $1
             ORDER BY s.name, l.name
            "#,
            id.get()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Designer {id}'s Source Links"
        )))?;
        Ok(rows
            .into_iter()
            .map(|row| AdminSourceLink {
                source: row.source,
                name: row.name,
            })
            .collect())
    }

    /// Up to `limit` Collections of a Designer, newest Season first, Hidden and
    /// merged ones included, and only its own: the Collections of Designers
    /// merged into it are not listed here.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_designer_collections(
        &self,
        designer: DesignerId,
        after: Option<&CollectionPosition>,
        limit: i64,
    ) -> Result<AdminCollectionPage, Error> {
        let filter = CollectionFilter {
            designer: Some(designer),
            ..CollectionFilter::default()
        };
        self.admin_collection_page(&filter, after, limit, false)
            .await
    }

    /// Up to `limit` Collections matching `filter`, newest Season first (year,
    /// then term, then id, descending), after `after`. Hidden and merged ones
    /// are listed as they are, each carrying the Hide that applies to it. The
    /// filters mean what they mean in the Catalogue API's Collection list: a
    /// Designer filter resolves to its survivor and counts the Designers merged
    /// into it too.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_collections(
        &self,
        filter: &CollectionFilter,
        after: Option<&CollectionPosition>,
        limit: i64,
    ) -> Result<AdminCollectionPage, Error> {
        self.admin_collection_page(filter, after, limit, true).await
    }

    async fn admin_collection_page(
        &self,
        filter: &CollectionFilter,
        after: Option<&CollectionPosition>,
        limit: i64,
        include_merged_designers: bool,
    ) -> Result<AdminCollectionPage, Error> {
        let mut rows = sqlx::query!(
            r#"
            WITH RECURSIVE
                designer_up (id, merged_into_id) AS (
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                     WHERE d.id = $1::bigint
                    UNION ALL
                    SELECT d.id, d.merged_into_id
                      FROM designer d
                      JOIN designer_up s ON d.id = s.merged_into_id
                ),
                designer_down (id) AS (
                    SELECT d.id
                      FROM designer d
                     WHERE d.id = $1::bigint
                       AND NOT $11
                    UNION ALL
                    SELECT id FROM designer_up
                     WHERE merged_into_id IS NULL
                       AND $11
                    UNION ALL
                    SELECT d.id
                      FROM designer d
                      JOIN designer_down s ON d.merged_into_id = s.id
                     WHERE $11
                ),
                page (id, designer_id, season_year, season_term, category, gender,
                      merged_into_id) AS (
                    SELECT c.id, c.designer_id, c.season_year, c.season_term,
                           c.category, c.gender, c.merged_into_id
                      FROM collection c
                     WHERE ($1::bigint IS NULL
                            OR c.designer_id IN (SELECT id FROM designer_down))
                       AND ($2::smallint IS NULL OR c.season_year = $2)
                       AND ($3::text IS NULL OR c.season_term = $3::text::season_term)
                       AND ($4::text IS NULL OR c.category = $4::text::category)
                       AND ($5::text IS NULL OR c.gender = $5::text::gender)
                       AND ($6::integer IS NULL OR EXISTS (
                               SELECT 1 FROM collection_city cc
                                WHERE cc.collection_id = c.id
                                  AND cc.city_id = $6
                           ))
                       AND ($7::smallint IS NULL
                            OR (c.season_year, c.season_term, c.id)
                               < ($7::smallint, $8::text::season_term, $9::bigint))
                     ORDER BY c.season_year DESC, c.season_term DESC, c.id DESC
                     LIMIT $10
                )
            SELECT p.id AS "id!",
                   p.merged_into_id,
                   p.season_year::smallint AS "season_year!",
                   p.season_term AS "season_term!: SeasonTerm",
                   p.category AS "category!: Category",
                   p.gender AS "gender!: Gender",
                   d.id AS "designer_id!",
                   d.name AS "designer_name!",
                   ct.id AS "city_id?",
                   ct.name::text AS "city_name",
                   ct.country::text AS "city_country"
              FROM page p
              JOIN designer d ON d.id = p.designer_id
              LEFT JOIN collection_city cc ON cc.collection_id = p.id
              LEFT JOIN city ct ON ct.id = cc.city_id
             ORDER BY p.season_year DESC, p.season_term DESC, p.id DESC
            "#,
            filter.designer.map(DesignerId::get),
            filter.season_year,
            filter.season_term.map(SeasonTerm::as_str),
            filter.category.map(Category::as_str),
            filter.gender.map(Gender::as_str),
            filter.city.map(CityId::get),
            after.map(|position| position.season_year),
            after.map(|position| position.season_term.as_str()),
            after.map(|position| position.id.get()),
            limit + 1,
            include_merged_designers
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database(
            "reading a page of the Collections for the Console",
        ))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| CollectionPosition {
                season_year: row.season_year,
                season_term: row.season_term,
                id: CollectionId::new(row.id),
            })
        } else {
            None
        };
        let mut collections = Vec::with_capacity(rows.len());
        for row in rows {
            let id = CollectionId::new(row.id);
            collections.push(AdminCollection {
                id,
                designer: Designer {
                    id: DesignerId::new(row.designer_id),
                    name: row.designer_name,
                },
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
                category: row.category,
                gender: row.gender,
                city: admin_city(row.city_id, row.city_name, row.city_country),
                merged_into: row.merged_into_id.map(CollectionId::new),
                hide: self.collection_hide(id).await?,
            });
        }
        Ok(AdminCollectionPage { collections, next })
    }

    /// One Collection, Hidden or merged, or `None` when the id names none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_collection(
        &self,
        id: CollectionId,
    ) -> Result<Option<AdminCollection>, Error> {
        let row = sqlx::query!(
            r#"
            SELECT c.id AS "id!",
                   c.merged_into_id,
                   c.season_year::smallint AS "season_year!",
                   c.season_term AS "season_term!: SeasonTerm",
                   c.category AS "category!: Category",
                   c.gender AS "gender!: Gender",
                   d.id AS "designer_id!",
                   d.name AS "designer_name!",
                   ct.id AS "city_id?",
                   ct.name::text AS "city_name",
                   ct.country::text AS "city_country"
              FROM collection c
              JOIN designer d ON d.id = c.designer_id
              LEFT JOIN collection_city cc ON cc.collection_id = c.id
              LEFT JOIN city ct ON ct.id = cc.city_id
             WHERE c.id = $1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Collection {id} for the Console"
        )))?;
        match row {
            Some(row) => Ok(Some(AdminCollection {
                id: CollectionId::new(row.id),
                designer: Designer {
                    id: DesignerId::new(row.designer_id),
                    name: row.designer_name,
                },
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
                category: row.category,
                gender: row.gender,
                city: admin_city(row.city_id, row.city_name, row.city_country),
                merged_into: row.merged_into_id.map(CollectionId::new),
                hide: self.collection_hide(id).await?,
            })),
            None => Ok(None),
        }
    }

    /// Up to `limit` Image Collections of a Collection, by id, Hidden ones
    /// included.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_collection_image_collections(
        &self,
        collection: CollectionId,
        after: Option<ImageCollectionId>,
        limit: i64,
    ) -> Result<AdminImageCollectionPage, Error> {
        let mut rows = sqlx::query!(
            r#"
            SELECT id AS "id!",
                   kind AS "kind!: ImageCollectionKind",
                   ref::text AS "source_ref!",
                   collection_id AS "collection_id!"
              FROM image_collection
             WHERE collection_id = $1
               AND ($2::bigint IS NULL OR id > $2)
             ORDER BY id
             LIMIT $3
            "#,
            collection.get(),
            after.map(ImageCollectionId::get),
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Collection {collection}'s Image Collections for the Console"
        )))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = has_more.then(|| {
            let row = rows.last().expect("a full page");
            ImageCollectionId::new(row.id)
        });
        let mut image_collections = Vec::with_capacity(rows.len());
        for row in rows {
            image_collections.push(AdminImageCollection {
                id: ImageCollectionId::new(row.id),
                kind: row.kind,
                source_ref: row.source_ref,
                collection_id: CollectionId::new(row.collection_id),
                hide: self
                    .image_collection_hide(ImageCollectionId::new(row.id))
                    .await?,
            });
        }
        Ok(AdminImageCollectionPage {
            image_collections,
            next,
        })
    }

    /// One Image Collection, Hidden or not, or `None` when the id names none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_image_collection(
        &self,
        id: ImageCollectionId,
    ) -> Result<Option<AdminImageCollection>, Error> {
        let row = sqlx::query!(
            r#"
            SELECT id AS "id!",
                   kind AS "kind!: ImageCollectionKind",
                   ref::text AS "source_ref!",
                   collection_id AS "collection_id!"
              FROM image_collection
             WHERE id = $1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Image Collection {id} for the Console"
        )))?;
        match row {
            Some(row) => Ok(Some(AdminImageCollection {
                id: ImageCollectionId::new(row.id),
                kind: row.kind,
                source_ref: row.source_ref,
                collection_id: CollectionId::new(row.collection_id),
                hide: self.image_collection_hide(id).await?,
            })),
            None => Ok(None),
        }
    }

    /// Up to `limit` Images of an Image Collection, in position order, Hidden
    /// and unlisted ones included, after `after`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_image_collection_images(
        &self,
        image_collection: ImageCollectionId,
        after: Option<&ImagePosition>,
        limit: i64,
    ) -> Result<AdminImagePage, Error> {
        let mut rows = sqlx::query!(
            r#"
            SELECT i.id AS "id!",
                   i.position::integer AS "position!",
                   i.listed AS "listed!",
                   i.last_seen_at AS "last_seen_at!",
                   i.ref::text AS "source_ref!",
                   i.url::text AS "source_url!",
                   rt.sha256 AS "thumbnail_sha256?",
                   st.width::integer AS "thumbnail_width?",
                   st.height::integer AS "thumbnail_height?",
                   st.byte_size::bigint AS "thumbnail_byte_size?",
                   st.content_type::text AS "thumbnail_content_type?",
                   rf.sha256 AS "full_sha256?",
                   sf.width::integer AS "full_width?",
                   sf.height::integer AS "full_height?",
                   sf.byte_size::bigint AS "full_byte_size?",
                   sf.content_type::text AS "full_content_type"
              FROM image i
              JOIN image_collection ic
                ON ic.source_id = i.source_id
               AND ic.ref = i.image_collection_ref
              LEFT JOIN rendition rt
                ON rt.image_id = i.id AND rt.kind = 'thumbnail'::rendition_kind
              LEFT JOIN stored_object st ON st.sha256 = rt.sha256
              LEFT JOIN rendition rf
                ON rf.image_id = i.id AND rf.kind = 'full'::rendition_kind
              LEFT JOIN stored_object sf ON sf.sha256 = rf.sha256
             WHERE ic.id = $1
               AND ($2::integer IS NULL
                    OR (i.position, i.id) > ($2::integer, $3::bigint))
             ORDER BY i.position, i.id
             LIMIT $4
            "#,
            image_collection.get(),
            after.map(|position| position.position),
            after.map(|position| position.id.get()),
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Image Collection {image_collection}'s Images for the Console"
        )))?;
        let has_more = rows.len() as i64 > limit;
        if has_more {
            rows.truncate(limit as usize);
        }
        let next = if has_more {
            rows.last().map(|row| ImagePosition {
                position: row.position,
                id: ImageId::new(row.id),
            })
        } else {
            None
        };
        let mut images = Vec::with_capacity(rows.len());
        for row in rows {
            images.push(AdminImage {
                id: ImageId::new(row.id),
                position: row.position,
                listed: row.listed,
                last_seen_at: row.last_seen_at,
                source_ref: row.source_ref,
                source_url: row.source_url,
                hide: self.image_hide(ImageId::new(row.id)).await?,
                thumbnail: admin_rendition(
                    row.thumbnail_sha256,
                    row.thumbnail_width,
                    row.thumbnail_height,
                    row.thumbnail_byte_size,
                    row.thumbnail_content_type,
                ),
                full: admin_rendition(
                    row.full_sha256,
                    row.full_width,
                    row.full_height,
                    row.full_byte_size,
                    row.full_content_type,
                ),
            });
        }
        Ok(AdminImagePage { images, next })
    }

    /// One Image with the records above it, or `None` when the id names none.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_image(&self, id: ImageId) -> Result<Option<AdminImageDetail>, Error> {
        let row = sqlx::query!(
            r#"
            SELECT i.id AS "id!",
                   i.position::integer AS "position!",
                   i.listed AS "listed!",
                   i.last_seen_at AS "last_seen_at!",
                   i.ref::text AS "source_ref!",
                   i.url::text AS "source_url!",
                   ic.id AS "image_collection_id!",
                   ic.kind AS "image_collection_kind!: ImageCollectionKind",
                   ic.ref::text AS "image_collection_source_ref!",
                   ic.collection_id AS "collection_id!",
                   rt.sha256 AS "thumbnail_sha256?",
                   st.width::integer AS "thumbnail_width?",
                   st.height::integer AS "thumbnail_height?",
                   st.byte_size::bigint AS "thumbnail_byte_size?",
                   st.content_type::text AS "thumbnail_content_type?",
                   rf.sha256 AS "full_sha256?",
                   sf.width::integer AS "full_width?",
                   sf.height::integer AS "full_height?",
                   sf.byte_size::bigint AS "full_byte_size?",
                   sf.content_type::text AS "full_content_type"
              FROM image i
              JOIN image_collection ic
                ON ic.source_id = i.source_id
               AND ic.ref = i.image_collection_ref
              LEFT JOIN rendition rt
                ON rt.image_id = i.id AND rt.kind = 'thumbnail'::rendition_kind
              LEFT JOIN stored_object st ON st.sha256 = rt.sha256
              LEFT JOIN rendition rf
                ON rf.image_id = i.id AND rf.kind = 'full'::rendition_kind
              LEFT JOIN stored_object sf ON sf.sha256 = rf.sha256
             WHERE i.id = $1
            "#,
            id.get()
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database(format!(
            "reading Image {id} for the Console"
        )))?;
        let Some(row) = row else {
            return Ok(None);
        };
        let Some(collection) = self
            .admin_collection(CollectionId::new(row.collection_id))
            .await?
        else {
            return Ok(None);
        };
        Ok(Some(AdminImageDetail {
            image: AdminImage {
                id: ImageId::new(row.id),
                position: row.position,
                listed: row.listed,
                last_seen_at: row.last_seen_at,
                source_ref: row.source_ref,
                source_url: row.source_url,
                hide: self.image_hide(ImageId::new(row.id)).await?,
                thumbnail: admin_rendition(
                    row.thumbnail_sha256,
                    row.thumbnail_width,
                    row.thumbnail_height,
                    row.thumbnail_byte_size,
                    row.thumbnail_content_type,
                ),
                full: admin_rendition(
                    row.full_sha256,
                    row.full_width,
                    row.full_height,
                    row.full_byte_size,
                    row.full_content_type,
                ),
            },
            image_collection: AdminImageCollection {
                id: ImageCollectionId::new(row.image_collection_id),
                kind: row.image_collection_kind,
                source_ref: row.image_collection_source_ref,
                collection_id: CollectionId::new(row.collection_id),
                hide: self
                    .image_collection_hide(ImageCollectionId::new(row.image_collection_id))
                    .await?,
            },
            collection,
        }))
    }

    /// Every Image with a Rendition of one stored object, in Image id order,
    /// Hidden and unlisted Images included. 0016's rendition_sha256_idx serves
    /// the lookup.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn admin_images_by_rendition(&self, sha256: &[u8]) -> Result<Vec<AdminImage>, Error> {
        let ids: Vec<ImageId> = sqlx::query_scalar!(
            r#"
            SELECT image_id AS "image_id!"
              FROM rendition
             WHERE sha256 = $1::bytea::sha256_digest
             ORDER BY image_id
            "#,
            sha256
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database(
            "reading the Images with a stored object for the Console",
        ))?
        .into_iter()
        .map(ImageId::new)
        .collect();
        let mut images = Vec::with_capacity(ids.len());
        for id in ids {
            if let Some(detail) = self.admin_image(id).await? {
                images.push(detail.image);
            }
        }
        Ok(images)
    }

    /// A stored object's Content-Type, Hidden or not, or `None` when no object
    /// has that sha256. The Console serves its bytes without 0017's check.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn admin_stored_object(&self, sha256: &[u8]) -> Result<Option<String>, Error> {
        sqlx::query_scalar!(
            r#"
            SELECT content_type::text AS "content_type!"
              FROM stored_object
             WHERE sha256 = $1::bytea::sha256_digest
            "#,
            sha256
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database("reading a stored object for the Console"))
    }
}

fn hide_from(row: Option<HideRow>) -> AdminHide {
    match row {
        Some(row) => AdminHide {
            hidden: true,
            hidden_by: row.hidden_by.to_string(),
            reason: row.reason.unwrap_or_default(),
            direct: row.direct,
        },
        None => AdminHide::default(),
    }
}

fn admin_city(
    id: Option<i32>,
    name: Option<String>,
    country: Option<String>,
) -> Option<CatalogueCity> {
    match (id, name, country) {
        (Some(id), Some(name), Some(country)) => Some(CatalogueCity {
            id: CityId::new(id),
            name,
            country,
        }),
        _ => None,
    }
}

fn admin_rendition(
    sha256: Option<Vec<u8>>,
    width: Option<i32>,
    height: Option<i32>,
    byte_size: Option<i64>,
    content_type: Option<String>,
) -> Option<AdminRendition> {
    match (sha256, width, height, byte_size, content_type) {
        (Some(sha256), Some(width), Some(height), Some(byte_size), Some(content_type)) => {
            Some(AdminRendition {
                sha256: sha256.iter().map(|byte| format!("{byte:02x}")).collect(),
                width,
                height,
                byte_size: Bytes::new(byte_size).expect("a stored object's byte size is positive"),
                content_type,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn a_record_id_carries_its_kind_and_its_merge_target() {
        let id = RecordId::Designer(DesignerId::new(42));
        assert_eq!(id.kind(), RecordKind::Designer);
        assert_eq!(id.get(), 42);

        let survivor = id.with_id(7);
        assert_eq!(survivor, RecordId::Designer(DesignerId::new(7)));
        assert_eq!(
            HideRecordError::MergedInto { id: survivor }.to_string(),
            "that Designer is merged into Designer 7; hide Designer 7 instead"
        );
    }

    #[test]
    fn a_password_error_keeps_the_hashing_cause() {
        let salt = PasswordError::Salt(argon2::password_hash::Error::Password);
        assert_eq!(salt.to_string(), "encoding a salt");
        assert!(salt.source().is_some(), "a salt error keeps its cause");

        let hash = PasswordError::Hash(argon2::password_hash::Error::PhcStringField);
        assert_eq!(hash.to_string(), "hashing the password");
        assert!(hash.source().is_some(), "a hash error keeps its cause");
    }

    #[test]
    fn every_database_error_keeps_its_cause() {
        let operation = || Error::Database {
            operation: "reading the Admins".to_string(),
            source: sqlx::Error::RowNotFound,
        };
        let errors: Vec<Box<dyn std::error::Error>> = vec![
            Box::new(CreateAdminError::Database(sqlx::Error::RowNotFound)),
            Box::new(DisableAdminError::Database(sqlx::Error::RowNotFound)),
            Box::new(RetryFailedWorkError::Database {
                operation: "starting a retry".to_string(),
                source: sqlx::Error::RowNotFound,
            }),
            Box::new(SourceControlError::Database {
                operation: "committing the Storage Budget".to_string(),
                source: sqlx::Error::RowNotFound,
            }),
            Box::new(RejectMergeCandidateError::Database(
                sqlx::Error::RowNotFound,
            )),
            Box::new(DesignerMergeError::Database(sqlx::Error::RowNotFound)),
            Box::new(CollectionMergeError::Database(sqlx::Error::RowNotFound)),
            Box::new(HideRecordError::Database(sqlx::Error::RowNotFound)),
            Box::new(HideRecordError::Lookup(operation())),
            Box::new(operation()),
        ];
        for error in errors {
            assert!(
                error.source().is_some(),
                "{error:?} keeps its database cause"
            );
        }
    }

    #[test]
    fn every_database_error_names_the_step_that_failed() {
        let retry = RetryFailedWorkError::Database {
            operation: "committing a retry".to_string(),
            source: sqlx::Error::RowNotFound,
        };
        assert_eq!(retry.to_string(), "committing a retry");

        let budget = SourceControlError::Database {
            operation: "writing the Storage Budget override".to_string(),
            source: sqlx::Error::RowNotFound,
        };
        assert_eq!(budget.to_string(), "writing the Storage Budget override");
    }
}

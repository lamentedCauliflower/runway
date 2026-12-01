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

/// One Worker Heartbeat row as the dashboard shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerHeartbeat {
    pub instance_id: String,
    pub source: String,
    pub state: String,
    pub started_at: DateTime<Utc>,
    pub last_seen_at: DateTime<Utc>,
    pub concurrency: i64,
    pub images_stored: i64,
    pub stored_bytes: i64,
    pub storage_budget: Option<i64>,
    pub listing_pages: HeartbeatQueueCounts,
    pub image_collection_fetches: HeartbeatQueueCounts,
    pub image_downloads: HeartbeatQueueCounts,
}

/// The queued and failed units a Heartbeat reports for one queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartbeatQueueCounts {
    pub queued: i64,
    pub failed: i64,
}

/// A queue's current units, counted from the work rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkQueueCounts {
    pub queued: i64,
    pub running: i64,
    pub failed: i64,
}

/// One Source's read-only state and the current work in its queues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceWork {
    pub source: String,
    pub paused: bool,
    pub listing_pages: WorkQueueCounts,
    pub image_collection_fetches: WorkQueueCounts,
    pub image_downloads: WorkQueueCounts,
}

/// Everything the Workers dashboard shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkersDashboard {
    pub storage_budget_override: Option<i64>,
    pub workers: Vec<WorkerHeartbeat>,
    pub sources: Vec<SourceWork>,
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

    /// Every Worker Heartbeat, every Source's current queues and the Storage
    /// Budget override. Heartbeats not reported for 24 hours are pruned first;
    /// their budgets go with them (`ON DELETE CASCADE`).
    pub async fn workers_dashboard(&self) -> Result<WorkersDashboard> {
        sqlx::query!(
            "DELETE FROM worker_heartbeat
              WHERE reported_at < now() - interval '24 hours'"
        )
        .execute(&self.pool)
        .await
        .context("pruning the stale Heartbeats")?;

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
        .context("reading the Heartbeats")?
        .into_iter()
        .map(|row| WorkerHeartbeat {
            instance_id: row.instance_id,
            source: row.source,
            state: row.state,
            started_at: row.started_at,
            last_seen_at: row.last_seen_at,
            concurrency: row.concurrency,
            images_stored: row.images_stored,
            stored_bytes: row.stored_bytes,
            storage_budget: row.storage_budget,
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
        .context("reading the Sources and their queues")?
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

        Ok(WorkersDashboard {
            storage_budget_override: self.storage_budget_override().await?,
            workers,
            sources,
        })
    }
}

/// One Admin in the Admins page: their row and whether they are disabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminRow {
    pub id: i64,
    pub login: String,
    pub created_at: DateTime<Utc>,
    pub disabled: bool,
}

/// One record an Admin action names: its kind, its id and a label a reader
/// knows it by, when the record has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminActionTarget {
    pub kind: String,
    pub id: i64,
    pub label: Option<String>,
}

/// One entry of the audit log, with the targets and parameters 0022 and 0023
/// record for its kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminAction {
    pub id: i64,
    pub admin_id: i64,
    pub admin_login: String,
    pub acted_at: DateTime<Utc>,
    pub kind: String,
    pub targets: Vec<AdminActionTarget>,
    pub parameters: Vec<String>,
}

/// One page of the audit log, newest first, and where the next page starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdminActionPage {
    pub actions: Vec<AdminAction>,
    pub next: Option<i64>,
}

/// Why an Admin could not disable another.
#[derive(Debug)]
pub enum DisableAdminError {
    /// An Admin may not disable themself, so the last one is never locked out.
    SelfDisable,
    /// No Admin has this id.
    NotFound,
    /// The Admin is disabled already, and a disable is final.
    AlreadyDisabled,
    Other(anyhow::Error),
}

impl std::fmt::Display for DisableAdminError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SelfDisable => write!(f, "an Admin cannot disable themself"),
            Self::NotFound => write!(f, "no Admin has that id"),
            Self::AlreadyDisabled => write!(f, "that Admin is disabled already"),
            Self::Other(_) => write!(f, "disabling the Admin failed"),
        }
    }
}

impl std::error::Error for DisableAdminError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Other(error) => Some(error.as_ref()),
            _ => None,
        }
    }
}

fn create_admin_error(login: &str, error: sqlx::Error) -> CreateAdminError {
    match &error {
        sqlx::Error::Database(database) => match database.constraint() {
            Some("admin_login_key") => CreateAdminError::TakenLogin(login.to_string()),
            Some("login_name_format") => CreateAdminError::InvalidLogin(login.to_string()),
            _ => CreateAdminError::Other(anyhow::Error::new(error)),
        },
        _ => CreateAdminError::Other(anyhow::Error::new(error)),
    }
}

impl Storage {
    /// Create an Admin on behalf of the signed-in Admin, with the
    /// `admin_created` audit entry naming both in the same transaction.
    pub async fn create_admin_by(
        &self,
        actor_id: i64,
        login: &str,
        password_hash: &str,
    ) -> Result<AdminRow, CreateAdminError> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| CreateAdminError::Other(anyhow::Error::new(error)))?;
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
            actor_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| CreateAdminError::Other(anyhow::Error::new(error)))?;
        sqlx::query!(
            "INSERT INTO admin_action_admin (action_id, admin_id) VALUES ($1, $2)",
            action,
            created.id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| CreateAdminError::Other(anyhow::Error::new(error)))?;
        tx.commit()
            .await
            .map_err(|error| CreateAdminError::Other(anyhow::Error::new(error)))?;
        Ok(AdminRow {
            id: created.id,
            login: login.to_string(),
            created_at: created.created_at,
            disabled: false,
        })
    }

    /// Disable an Admin on behalf of the signed-in Admin, with the
    /// `admin_disabled` audit entry naming both in the same transaction. 0008's
    /// trigger ends the disabled Admin's sessions in that transaction too.
    pub async fn disable_admin(
        &self,
        actor_id: i64,
        target_id: i64,
    ) -> Result<(), DisableAdminError> {
        if actor_id == target_id {
            return Err(DisableAdminError::SelfDisable);
        }
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(|error| DisableAdminError::Other(anyhow::Error::new(error)))?;
        let target = sqlx::query!(
            r#"
            SELECT EXISTS (
                     SELECT 1 FROM admin_disabled d WHERE d.admin_id = a.id
                   ) AS "disabled!"
              FROM admin a
             WHERE a.id = $1
            "#,
            target_id
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|error| DisableAdminError::Other(anyhow::Error::new(error)))?;
        let Some(target) = target else {
            return Err(DisableAdminError::NotFound);
        };
        if target.disabled {
            return Err(DisableAdminError::AlreadyDisabled);
        }
        sqlx::query!(
            "INSERT INTO admin_disabled (admin_id) VALUES ($1)",
            target_id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| DisableAdminError::Other(anyhow::Error::new(error)))?;
        let action: i64 = sqlx::query_scalar!(
            "INSERT INTO admin_action (admin_id, kind) VALUES ($1, 'admin_disabled')
             RETURNING id",
            actor_id
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|error| DisableAdminError::Other(anyhow::Error::new(error)))?;
        sqlx::query!(
            "INSERT INTO admin_action_admin (action_id, admin_id) VALUES ($1, $2)",
            action,
            target_id
        )
        .execute(&mut *tx)
        .await
        .map_err(|error| DisableAdminError::Other(anyhow::Error::new(error)))?;
        tx.commit()
            .await
            .map_err(|error| DisableAdminError::Other(anyhow::Error::new(error)))?;
        Ok(())
    }

    /// Every Admin, enabled or disabled, oldest first.
    pub async fn admins(&self) -> Result<Vec<AdminRow>> {
        sqlx::query!(
            r#"
            SELECT a.id AS "id!",
                   a.login::text AS "login!",
                   a.created_at AS "created_at!",
                   EXISTS (
                     SELECT 1 FROM admin_disabled d WHERE d.admin_id = a.id
                   ) AS "disabled!"
              FROM admin a
             ORDER BY a.id
            "#
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the Admins")
        .map(|rows| {
            rows.into_iter()
                .map(|row| AdminRow {
                    id: row.id,
                    login: row.login,
                    created_at: row.created_at,
                    disabled: row.disabled,
                })
                .collect()
        })
    }

    /// One page of the audit log, newest first: the actions before `before`,
    /// each with the targets and parameters its kind recorded.
    pub async fn admin_actions(&self, before: Option<i64>, limit: i64) -> Result<AdminActionPage> {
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
            before,
            limit + 1
        )
        .fetch_all(&self.pool)
        .await
        .context("reading the audit log")?;

        let mut actions: Vec<AdminAction> = rows
            .into_iter()
            .map(|row| AdminAction {
                id: row.id,
                admin_id: row.admin_id,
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
        let ids: Vec<i64> = actions.iter().map(|action| action.id).collect();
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
        .context("reading the audit log's targets")?;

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
        .context("reading the audit log's parameters")?;

        for target in targets {
            if let Some(action) = actions.iter_mut().find(|a| a.id == target.action_id) {
                action.targets.push(AdminActionTarget {
                    kind: target.kind,
                    id: target.id,
                    label: target.label,
                });
            }
        }
        for parameter in parameters {
            if let Some(action) = actions.iter_mut().find(|a| a.id == parameter.action_id) {
                action.parameters.push(parameter.parameter);
            }
        }
        Ok(AdminActionPage { actions, next })
    }
}

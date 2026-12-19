//! The catalogue's only way in and out of Postgres and S3.
//!
//! This slice offers Discovery's needs: the Source's listing walk, upserting
//! Designers, Collections and Image Collections, enqueuing the Fetches they
//! need, and the catalogue reads the Worker and its tests use.

use aws_sdk_s3::Client as S3;
use aws_sdk_s3::config::{Credentials, Region};
use aws_sdk_s3::error::SdkError;
use aws_sdk_s3::operation::create_bucket::CreateBucketError;
use aws_sdk_s3::operation::get_object::GetObjectError;
use aws_sdk_s3::operation::put_object::PutObjectError;
use aws_sdk_s3::primitives::{ByteStream, SdkBody};
use chrono::{DateTime, Utc};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use sqlx::PgConnection;
use sqlx::postgres::{PgPool, PgPoolOptions};
use sqlx::{Connection, Postgres, Transaction};
use std::fmt;
use std::num::NonZeroU32;
use std::time::Duration;
use uuid::Uuid;

pub mod admin;
pub mod budget;
pub mod catalogue;
pub mod clients;
pub mod declared;
mod ids;
mod migrate;

pub use budget::Bytes;
pub use ids::{
    AdminActionId, AdminId, ApiKeyId, CityId, ClientId, CollectionId, DesignerId,
    ImageCollectionFetchId, ImageCollectionId, ImageDownloadId, ImageId, ListingPageId, SourceId,
};

/// The settings this slice needs.
pub struct Settings {
    /// The Postgres URL, which may hold a password.
    pub database_url: String,
    /// The S3 endpoint.
    pub s3_endpoint: String,
    /// The S3 region.
    pub s3_region: String,
    /// The bucket the objects live in.
    pub s3_bucket: String,
    /// The S3 access key id.
    pub s3_access_key_id: String,
    /// The S3 secret access key.
    pub s3_secret_access_key: SecretString,
}

// The database URL may hold a password, so it is a secret here too.
impl std::fmt::Debug for Settings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Settings")
            .field("database_url", &"[REDACTED]")
            .field("s3_endpoint", &self.s3_endpoint)
            .field("s3_region", &self.s3_region)
            .field("s3_bucket", &self.s3_bucket)
            .field("s3_access_key_id", &self.s3_access_key_id)
            .field("s3_secret_access_key", &self.s3_secret_access_key)
            .finish()
    }
}

/// Why a storage operation failed.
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
    /// The S3 bucket could not be ensured.
    #[error("ensuring the bucket {bucket}")]
    Bucket {
        /// The bucket that could not be ensured.
        bucket: String,
        /// What S3 said.
        #[source]
        source: Box<SdkError<CreateBucketError>>,
    },
    /// An object could not be put into S3.
    #[error("putting the object {key}")]
    PutObject {
        /// The object's key.
        key: String,
        /// What S3 said.
        #[source]
        source: Box<SdkError<PutObjectError>>,
    },
    /// An object could not be read from S3.
    #[error("getting the object {key}")]
    GetObject {
        /// The object's key.
        key: String,
        /// What S3 said.
        #[source]
        source: Box<SdkError<GetObjectError>>,
    },
    /// A stored object's body could not be read.
    #[error("reading the object {key}")]
    ReadObject {
        /// The object's key.
        key: String,
        /// What failed while reading the body.
        #[source]
        source: BodyReadError,
    },
    /// A Rendition with no bytes was offered.
    #[error("cannot store an empty {kind:?} Rendition")]
    EmptyRendition {
        /// The kind that was offered.
        kind: RenditionKind,
    },
    /// The migrations could not be applied.
    #[error("applying the embedded migrations")]
    Migrate(#[source] sqlx::migrate::MigrateError),
}

/// A stored object body that could not be read.
#[derive(Debug)]
pub struct BodyReadError(Box<dyn std::error::Error + Send + Sync>);

impl BodyReadError {
    fn new(cause: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> Self {
        Self(cause.into())
    }
}

impl fmt::Display for BodyReadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl std::error::Error for BodyReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

impl Error {
    fn database(operation: impl Into<String>) -> impl FnOnce(sqlx::Error) -> Self {
        move |source| Self::Database {
            operation: operation.into(),
            source,
        }
    }
}

/// The crate's result type, with [`Error`] as the default error.
type Result<T, E = Error> = std::result::Result<T, E>;

/// The four terms a Season may add to its year, or the year alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "season_term", rename_all = "snake_case")]
pub enum SeasonTerm {
    /// The year alone, with no term.
    YearOnly,
    /// Cruise.
    Cruise,
    /// Spring/Summer.
    SpringSummer,
    /// Prefall.
    Prefall,
    /// Fall/Winter.
    FallWinter,
}

impl SeasonTerm {
    /// The term as the database stores it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::YearOnly => "year_only",
            Self::Cruise => "cruise",
            Self::SpringSummer => "spring_summer",
            Self::Prefall => "prefall",
            Self::FallWinter => "fall_winter",
        }
    }
}

/// A Season: a year and the term it adds, or the year alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Season {
    /// The four-digit year.
    pub year: i16,
    /// The term the year adds.
    pub term: SeasonTerm,
}

/// The part of fashion a Collection belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "category", rename_all = "snake_case")]
pub enum Category {
    /// Ready-to-wear.
    ReadyToWear,
    /// Haute couture.
    HauteCouture,
    /// Swimwear.
    Swim,
    /// Bridal.
    Bridal,
}

impl Category {
    /// The category as the database stores it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadyToWear => "ready_to_wear",
            Self::HauteCouture => "haute_couture",
            Self::Swim => "swim",
            Self::Bridal => "bridal",
        }
    }
}

/// Who a Collection is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "gender", rename_all = "snake_case")]
pub enum Gender {
    /// Womenswear.
    Women,
    /// Menswear.
    Men,
}

impl Gender {
    /// The gender as the database stores it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Women => "women",
            Self::Men => "men",
        }
    }
}

/// What kind of Image Collection a page of a show is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "image_collection_kind", rename_all = "snake_case")]
pub enum ImageCollectionKind {
    /// The runway show.
    Runway,
    /// Detail shots.
    Details,
    /// Atmosphere shots.
    Atmosphere,
    /// Backstage shots.
    Backstage,
    /// The lookbook.
    Lookbook,
}

impl ImageCollectionKind {
    /// The kind as the database stores it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Runway => "runway",
            Self::Details => "details",
            Self::Atmosphere => "atmosphere",
            Self::Backstage => "backstage",
            Self::Lookbook => "lookbook",
        }
    }
}

/// One listing row's catalogue meaning, as a Source reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCollectionDescriptor {
    /// The Designer's name.
    pub designer_name: String,
    /// The Season it belongs to.
    pub season: Season,
    /// Its category.
    pub category: Category,
    /// Its gender.
    pub gender: Gender,
    /// What kind of Image Collection it is.
    pub kind: ImageCollectionKind,
    /// The City it was shown in, when the Source reports one.
    pub city: Option<City>,
    /// The Source's own reference for it.
    pub source_ref: String,
    /// The Source's URL for it.
    pub source_url: String,
}

/// One Image on an Image Collection page, as a Source reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageDescriptor {
    /// The Source's own reference for the Image.
    pub source_ref: String,
    /// The Source's URL for the Image.
    pub source_url: String,
}

/// A Designer in the catalogue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Designer {
    /// The Designer's id.
    pub id: DesignerId,
    /// The Designer's name.
    pub name: String,
}

/// A City a Collection was shown in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct City {
    /// The country's name.
    pub country: String,
    /// The city's name.
    pub name: String,
}

/// A Designer's Collection: one Season, category and gender.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    /// The Collection's id.
    pub id: CollectionId,
    /// The Season it belongs to.
    pub season: Season,
    /// Its category.
    pub category: Category,
    /// Its gender.
    pub gender: Gender,
    /// The City it was shown in, when one is recorded.
    pub city: Option<City>,
}

/// One Image Collection of a Collection, with the facts of its last check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCollection {
    /// The Image Collection's id.
    pub id: ImageCollectionId,
    /// What kind of Image Collection it is.
    pub kind: ImageCollectionKind,
    /// The Source's own reference for it.
    pub source_ref: String,
    /// The Source's URL for it.
    pub source_url: String,
    /// How many Images the Source reported, when it was checked.
    pub reported_count: Option<i32>,
    /// When it was last checked.
    pub checked_at: Option<DateTime<Utc>>,
}

/// One Image of an Image Collection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    /// The Source's own reference for the Image.
    pub source_ref: String,
    /// The Source's URL for the Image.
    pub source_url: String,
    /// Its position on the page.
    pub position: i32,
    /// Whether the Source still lists it.
    pub listed: bool,
}

/// Which size of an Image a Rendition is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "rendition_kind", rename_all = "snake_case")]
pub enum RenditionKind {
    /// The full-size Rendition.
    Full,
    /// The thumbnail Rendition.
    Thumbnail,
}

impl RenditionKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Thumbnail => "thumbnail",
        }
    }
}

/// One stored size of an Image, with the facts about its stored bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendition {
    /// Which size it is.
    pub kind: RenditionKind,
    /// The sha256 of its bytes, which also names their object.
    pub sha256: Vec<u8>,
    /// Its width in pixels.
    pub width: i32,
    /// Its height in pixels.
    pub height: i32,
    /// The size of its bytes.
    pub byte_size: Bytes,
    /// Its MIME type.
    pub content_type: String,
}

/// A stored object's bytes as S3 streams them, with the length S3 reported.
#[derive(Debug)]
pub struct RenditionStream {
    key: String,
    content_length: Option<u64>,
    body: std::pin::Pin<Box<SdkBody>>,
}

impl RenditionStream {
    /// The Content-Length S3 reported, when it did.
    pub fn content_length(&self) -> Option<u64> {
        self.content_length
    }
}

impl http_body::Body for RenditionStream {
    type Data = bytes::Bytes;
    type Error = Error;

    fn poll_frame(
        self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        match http_body::Body::poll_frame(this.body.as_mut(), cx) {
            std::task::Poll::Ready(Some(Ok(frame))) => std::task::Poll::Ready(Some(Ok(frame))),
            std::task::Poll::Ready(Some(Err(source))) => {
                std::task::Poll::Ready(Some(Err(Error::ReadObject {
                    key: this.key.clone(),
                    source: BodyReadError::new(source),
                })))
            }
            std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }

    fn is_end_stream(&self) -> bool {
        http_body::Body::is_end_stream(self.body.as_ref().get_ref())
    }

    fn size_hint(&self) -> http_body::SizeHint {
        http_body::Body::size_hint(self.body.as_ref().get_ref())
    }
}

/// A Rendition row as the query reads it, before its bytes get their unit.
#[derive(Debug, sqlx::FromRow)]
struct RenditionRow {
    kind: RenditionKind,
    sha256: Vec<u8>,
    width: i32,
    height: i32,
    byte_size: i64,
    content_type: String,
}

/// One Image download claimed under a lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageDownloadWork {
    /// The work unit's id.
    pub id: ImageDownloadId,
    /// The Image's id.
    pub image_id: ImageId,
    /// The Source's own reference for the Image.
    pub source_ref: String,
    /// The Image's URL.
    pub source_url: String,
    /// Tries so far, this one included.
    pub attempts: i32,
    /// Whether the claim took a queued unit, rather than reclaiming one whose
    /// lease had expired.
    pub was_queued: bool,
}

/// The counts a progress line reads directly: the catalogue's Image
/// Collections, and the pending listing and Fetch queues. Those queues stay
/// small enough to count through their partial indexes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressCounts {
    /// Image Collections the Source has listed.
    pub image_collections_discovered: i64,
    /// Image Collections whose page has been read.
    pub image_collections_fetched: i64,
    /// Listing pages still queued.
    pub listing_pages_queued: i64,
    /// Image Collection Fetches still queued.
    pub image_collection_fetches_queued: i64,
}

/// The counts too large to repeat at full scale. The Worker reads them once at
/// startup and keeps a running figure from then on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogueCounts {
    /// Images with a full Rendition.
    pub images_stored: i64,
    /// Listing pages that finally failed.
    pub listing_pages_failed: i64,
    /// Image Collection Fetches that finally failed.
    pub image_collection_fetches_failed: i64,
    /// Image downloads still queued.
    pub image_downloads_queued: i64,
    /// Image downloads that finally failed.
    pub image_downloads_failed: i64,
}

/// The phase a Worker instance is in, as migration 0010's `worker_state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "worker_state", rename_all = "snake_case")]
pub enum WorkerState {
    /// The Worker is starting up.
    Starting,
    /// The Worker is walking listings.
    Discovering,
    /// The Worker is fetching pages and Images.
    Fetching,
    /// The Worker waits for the next Refresh.
    WaitingForRefresh,
    /// An Admin paused the Source.
    Paused,
    /// The Storage Budget is reached.
    AtStorageBudget,
    /// The Worker is stopping.
    Stopping,
}

impl WorkerState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Discovering => "discovering",
            Self::Fetching => "fetching",
            Self::WaitingForRefresh => "waiting_for_refresh",
            Self::Paused => "paused",
            Self::AtStorageBudget => "at_storage_budget",
            Self::Stopping => "stopping",
        }
    }
}

/// One Worker instance's report of itself, written to `worker_heartbeat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Heartbeat {
    /// The Worker instance's id.
    pub instance_id: Uuid,
    /// The Source it works on.
    pub source_id: SourceId,
    /// When the instance started.
    pub started_at: DateTime<Utc>,
    /// When this report was made.
    pub reported_at: DateTime<Utc>,
    /// The phase it is in.
    pub state: WorkerState,
    /// How many units it runs at once.
    pub concurrency: i64,
    /// Image Collections the Source has listed.
    pub image_collections_discovered: i64,
    /// Image Collections whose page has been read.
    pub image_collections_fetched: i64,
    /// Images with a full Rendition.
    pub images_stored: i64,
    /// The bytes it has stored.
    pub stored_bytes: Bytes,
    /// Listing pages still queued.
    pub listing_pages_queued: i64,
    /// Listing pages that finally failed.
    pub listing_pages_failed: i64,
    /// Image Collection Fetches still queued.
    pub image_collection_fetches_queued: i64,
    /// Image Collection Fetches that finally failed.
    pub image_collection_fetches_failed: i64,
    /// Image downloads still queued.
    pub image_downloads_queued: i64,
    /// Image downloads that finally failed.
    pub image_downloads_failed: i64,
}

/// What storing a Rendition did: the bytes it added to the catalogue, and
/// whether the Rendition itself is new.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredRendition {
    /// The bytes it added to the catalogue.
    pub added_bytes: Bytes,
    /// Whether the Rendition itself is new.
    pub created: bool,
}

/// Which of 0007's three work queues, as 0023's `work_queue` names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkQueue {
    /// The listing page queue.
    ListingPage,
    /// The Image Collection Fetch queue.
    ImageCollectionFetch,
    /// The Image download queue.
    ImageDownload,
}

impl WorkQueue {
    /// The queue as the database names it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ListingPage => "listing_page",
            Self::ImageCollectionFetch => "image_collection_fetch",
            Self::ImageDownload => "image_download",
        }
    }

    /// The queue a database name holds, or `None` for an unknown one.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "listing_page" => Some(Self::ListingPage),
            "image_collection_fetch" => Some(Self::ImageCollectionFetch),
            "image_download" => Some(Self::ImageDownload),
            _ => None,
        }
    }
}

/// One work unit, named by the queue it belongs to and its id in that queue,
/// so an id of one queue cannot name a unit of another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
#[serde(untagged)]
pub enum WorkUnitId {
    /// A listing page.
    ListingPage(ListingPageId),
    /// An Image Collection Fetch.
    ImageCollectionFetch(ImageCollectionFetchId),
    /// An Image download.
    ImageDownload(ImageDownloadId),
}

impl WorkUnitId {
    /// The unit of `queue` with this id, where a cursor, path or row parsed an
    /// integer into a work unit.
    pub const fn new(queue: WorkQueue, id: i64) -> Self {
        match queue {
            WorkQueue::ListingPage => Self::ListingPage(ListingPageId::new(id)),
            WorkQueue::ImageCollectionFetch => {
                Self::ImageCollectionFetch(ImageCollectionFetchId::new(id))
            }
            WorkQueue::ImageDownload => Self::ImageDownload(ImageDownloadId::new(id)),
        }
    }

    /// The queue the unit belongs to.
    pub const fn queue(self) -> WorkQueue {
        match self {
            Self::ListingPage(_) => WorkQueue::ListingPage,
            Self::ImageCollectionFetch(_) => WorkQueue::ImageCollectionFetch,
            Self::ImageDownload(_) => WorkQueue::ImageDownload,
        }
    }

    /// The integer Postgres and JSON use for this unit's id.
    pub const fn get(self) -> i64 {
        match self {
            Self::ListingPage(id) => id.get(),
            Self::ImageCollectionFetch(id) => id.get(),
            Self::ImageDownload(id) => id.get(),
        }
    }
}

impl fmt::Display for WorkUnitId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.get().fmt(f)
    }
}

/// One listing page claimed under a lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingPageWork {
    /// The work unit's id.
    pub id: ListingPageId,
    /// The page's URL.
    pub url: String,
    /// Tries so far, this one included.
    pub attempts: i32,
}

/// One Image Collection Fetch claimed under a lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageCollectionFetchWork {
    /// The work unit's id.
    pub id: ImageCollectionFetchId,
    /// The Source's own reference for the Image Collection.
    pub source_ref: String,
    /// The Image Collection's URL.
    pub source_url: String,
    /// Tries so far, this one included.
    pub attempts: i32,
    /// The Crawl Order key it was enqueued under; its Images inherit it.
    pub order_key: i64,
}

/// One Image Collection whose last check is old enough for a Recheck, with
/// what its Crawl Order key needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DueRecheck {
    /// The Source's own reference for the Image Collection.
    pub source_ref: String,
    /// The Season its Crawl Order key needs.
    pub season: Season,
}

/// How long a pooled connection may sit idle before the next acquire pings it.
/// A connection cut while idle for longer is discarded and reopened before the
/// request uses it; a cut during shorter idle fails the first request on it.
const IDLE_BEFORE_PING: Duration = Duration::from_secs(1);

tokio::task_local! {
    /// The connection one request reuses across its statements, so it pays one
    /// pool round trip instead of one per statement.
    static REQUEST_CONNECTION: std::cell::RefCell<Option<sqlx::pool::PoolConnection<Postgres>>>;
}

/// Run `future` with one pooled connection reused by the catalogue reads it
/// makes. The connection is acquired on the first read and returned to the
/// pool when `future` ends.
pub async fn with_request_connection<F: std::future::Future>(future: F) -> F::Output {
    REQUEST_CONNECTION
        .scope(std::cell::RefCell::new(None), future)
        .await
}

/// Return the request's reused connection to the pool now, so the rest of the
/// request does not hold it during non-database work. A later read in the same
/// request acquires a connection again. Outside a request scope this does
/// nothing.
pub fn release_request_connection() {
    let conn = REQUEST_CONNECTION
        .try_with(|cell| cell.borrow_mut().take())
        .ok()
        .flatten();
    drop(conn);
}

/// One query's use of the request's connection, returned to the request's
/// scope on drop, or to the pool when no request scope is active.
pub(crate) struct RequestConnection {
    conn: Option<sqlx::pool::PoolConnection<Postgres>>,
}

impl std::ops::Deref for RequestConnection {
    type Target = PgConnection;

    fn deref(&self) -> &PgConnection {
        self.conn.as_ref().expect("the request connection")
    }
}

impl std::ops::DerefMut for RequestConnection {
    fn deref_mut(&mut self) -> &mut PgConnection {
        self.conn.as_mut().expect("the request connection")
    }
}

impl Drop for RequestConnection {
    fn drop(&mut self) {
        let Some(conn) = self.conn.take() else {
            return;
        };
        let mut conn = Some(conn);
        let previous = REQUEST_CONNECTION.try_with(|cell| {
            cell.borrow_mut()
                .replace(conn.take().expect("the request connection"))
        });
        drop(previous);
        // Outside a request scope, `conn` still holds the connection, which
        // drops here and returns it to the pool.
        drop(conn);
    }
}

/// The catalogue's Postgres pool, its S3 client, and the bucket its objects
/// live in.
#[derive(Debug, Clone)]
pub struct Storage {
    pool: PgPool,
    s3: S3,
    bucket: String,
}

impl Storage {
    /// Connect to Postgres and S3 from `settings`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when Postgres cannot be reached.
    pub async fn connect(settings: &Settings) -> Result<Self> {
        let pool = PgPoolOptions::new()
            .test_before_acquire(false)
            .before_acquire(|conn, meta| {
                Box::pin(async move {
                    if meta.idle_for >= IDLE_BEFORE_PING {
                        conn.ping().await?;
                    }
                    Ok(true)
                })
            })
            .connect(&settings.database_url)
            .await
            .map_err(Error::database("connecting to Postgres"))?;
        let credentials = Credentials::new(
            &settings.s3_access_key_id,
            settings.s3_secret_access_key.expose_secret(),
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

    /// The request's reused connection when one is in scope, otherwise one
    /// acquired from the pool for this query.
    pub(crate) async fn connection(&self) -> Result<RequestConnection, sqlx::Error> {
        if let Ok(Some(conn)) = REQUEST_CONNECTION.try_with(|cell| cell.borrow_mut().take()) {
            return Ok(RequestConnection { conn: Some(conn) });
        }
        let conn = self.pool.acquire().await?;
        Ok(RequestConnection { conn: Some(conn) })
    }

    /// Apply the embedded migrations.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Migrate`] when a migration fails.
    pub async fn migrate(&self) -> Result<()> {
        migrate::run(&self.pool).await
    }

    /// RustFS answers 200 for a bucket it already owns; other S3 providers say
    /// 409 BucketAlreadyOwnedByYou. Both mean the bucket is there.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Bucket`] when the bucket cannot be ensured.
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
            Err(source) => Err(Error::Bucket {
                bucket: self.bucket.clone(),
                source: Box::new(source),
            }),
        }
    }

    /// The Source with this name, creating it when it is new.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn register_source(&self, name: &str) -> Result<SourceId> {
        let id = sqlx::query_scalar!(
            "INSERT INTO source (name) VALUES ($1::text)
             ON CONFLICT (name) DO UPDATE SET name = EXCLUDED.name
             RETURNING id",
            name
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("registering the Source {name}"),
            source,
        })?;
        Ok(SourceId::new(id))
    }

    /// Every Source's name, in name order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn list_sources(&self) -> Result<Vec<String>> {
        sqlx::query_scalar!("SELECT name::text AS \"name!\" FROM source ORDER BY name")
            .fetch_all(&self.pool)
            .await
            .map_err(Error::database("listing the Sources"))
    }

    /// Store one listing row's Image Collection, with its Designer and
    /// Collection, and enqueue the Fetch it needs under its Crawl Order key, in
    /// one transaction.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn discover_image_collection(
        &self,
        source_id: SourceId,
        descriptor: &ImageCollectionDescriptor,
        order_key: i64,
    ) -> Result<()> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting a Discovery transaction"))?;
        let designer_id = upsert_designer(&mut tx, source_id, &descriptor.designer_name).await?;
        let collection_id = upsert_collection(&mut tx, source_id, designer_id, descriptor).await?;
        let image_collection_id =
            upsert_image_collection(&mut tx, source_id, collection_id, descriptor).await?;
        enqueue_fetch(
            &mut tx,
            source_id,
            image_collection_id,
            &descriptor.source_ref,
            order_key,
        )
        .await?;
        tx.commit()
            .await
            .map_err(Error::database("committing a Discovery transaction"))
    }

    /// Every surviving Designer, in normalised name order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn designers(&self) -> Result<Vec<Designer>> {
        let rows = sqlx::query!(
            "SELECT id, name::text AS \"name!\" FROM designer
              WHERE merged_into_id IS NULL
              ORDER BY normalise_name(name), id"
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the Designers"))?;
        Ok(rows
            .into_iter()
            .map(|row| Designer {
                id: DesignerId::new(row.id),
                name: row.name,
            })
            .collect())
    }

    /// One surviving Designer's surviving Collections.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn designer_collections(&self, designer_id: DesignerId) -> Result<Vec<Collection>> {
        let rows = sqlx::query!(
            r#"
            SELECT c.id AS "id!",
                   c.season_year::smallint AS "season_year!",
                   c.season_term AS "season_term!: SeasonTerm",
                   c.category AS "category!: Category",
                   c.gender AS "gender!: Gender",
                   city.country::text AS "country",
                   city.name::text AS "city_name"
              FROM collection c
              LEFT JOIN collection_city cc ON cc.collection_id = c.id
              LEFT JOIN city ON city.id = cc.city_id
             WHERE c.designer_id = $1 AND c.merged_into_id IS NULL
             ORDER BY c.season_year DESC, c.season_term, c.category, c.gender, c.id
            "#,
            designer_id.get()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("reading Designer {designer_id}'s Collections"),
            source,
        })?;
        Ok(rows
            .into_iter()
            .map(|row| Collection {
                id: CollectionId::new(row.id),
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
                category: row.category,
                gender: row.gender,
                city: match (row.country, row.city_name) {
                    (Some(country), Some(name)) => Some(City { country, name }),
                    _ => None,
                },
            })
            .collect())
    }

    /// One Collection's Image Collections, with the check when one was made.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn collection_image_collections(
        &self,
        collection_id: CollectionId,
    ) -> Result<Vec<ImageCollection>> {
        let rows = sqlx::query!(
            r#"
            SELECT ic.id AS "id!",
                   ic.kind AS "kind!: ImageCollectionKind",
                   ic.ref::text AS "source_ref!",
                   ic.url::text AS "source_url!",
                   (SELECT reported_count::integer
                      FROM image_collection_check
                     WHERE image_collection_id = ic.id) AS "reported_count",
                   (SELECT checked_at
                      FROM image_collection_check
                     WHERE image_collection_id = ic.id) AS "checked_at"
              FROM image_collection ic
             WHERE ic.collection_id = $1
             ORDER BY ic.kind, ic.ref
            "#,
            collection_id.get()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("reading Collection {collection_id}'s Image Collections"),
            source,
        })?;
        Ok(rows
            .into_iter()
            .map(|row| ImageCollection {
                id: ImageCollectionId::new(row.id),
                kind: row.kind,
                source_ref: row.source_ref,
                source_url: row.source_url,
                reported_count: row.reported_count,
                checked_at: row.checked_at,
            })
            .collect())
    }

    /// Every Image Collection whose last check is older than `age`,
    /// with the Season its Crawl Order key needs.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn due_image_collection_rechecks(
        &self,
        source_id: SourceId,
        age: Duration,
    ) -> Result<Vec<DueRecheck>> {
        let rows = sqlx::query!(
            r#"
            SELECT ic.ref::text AS "source_ref!",
                   c.season_year::smallint AS "season_year!",
                   c.season_term AS "season_term!: SeasonTerm"
              FROM image_collection ic
              JOIN collection c ON c.id = ic.collection_id
              JOIN image_collection_check k ON k.image_collection_id = ic.id
             WHERE ic.source_id = $1::smallint
               AND k.checked_at < now() - make_interval(secs => $2)
             ORDER BY ic.ref
            "#,
            source_id.get(),
            age.as_secs_f64()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the due Image Collection rechecks"))?;
        Ok(rows
            .into_iter()
            .map(|row| DueRecheck {
                source_ref: row.source_ref,
                season: Season {
                    year: row.season_year,
                    term: row.season_term,
                },
            })
            .collect())
    }

    /// Enqueue one Image Collection's recheck Fetch under its Crawl Order key;
    /// one already pending is left alone. Returns whether a unit became due.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn enqueue_image_collection_recheck(
        &self,
        source_id: SourceId,
        source_ref: &str,
        order_key: i64,
    ) -> Result<bool> {
        let enqueued = sqlx::query_scalar!(
            "INSERT INTO image_collection_fetch_work
                 (source_id, image_collection_ref, order_key)
             VALUES ($1::smallint, $2::text::source_ref, $3)
             ON CONFLICT (source_id, image_collection_ref)
                 WHERE state IN ('queued', 'running')
             DO NOTHING
             RETURNING id",
            source_id.get(),
            source_ref,
            order_key
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("enqueuing Image Collection {source_ref}'s recheck"),
            source,
        })?;
        Ok(enqueued.is_some())
    }

    /// Enqueue a fresh Fetch for every Image Collection whose latest Fetch
    /// failed, so it gets a new round of attempts. Returns how many became
    /// pending.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn retry_failed_image_collection_fetches(
        &self,
        source_id: SourceId,
    ) -> Result<usize> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting the failed Fetches' retry"))?;
        let enqueued = enqueue_failed_fetches(&mut tx, source_id)
            .await
            .map_err(Error::database("enqueuing the failed Fetches again"))?;
        tx.commit()
            .await
            .map_err(Error::database("committing the failed Fetches' retry"))?;
        Ok(enqueued)
    }

    /// Enqueue one listing page; a page already pending is a no-op.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn enqueue_listing_page(&self, source_id: SourceId, url: &str) -> Result<()> {
        sqlx::query!(
            "INSERT INTO listing_page_work (source_id, url, order_key)
             VALUES ($1::smallint, $2::text::http_url, 0)
             ON CONFLICT (source_id, url) WHERE state IN ('queued', 'running')
             DO NOTHING",
            source_id.get(),
            url
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("enqueuing the listing page {url}"),
            source,
        })?;
        Ok(())
    }

    /// Claim one pending listing page under a lease, if there is one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn claim_listing_page(
        &self,
        source_id: SourceId,
        lease: Duration,
    ) -> Result<Option<ListingPageWork>> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting a claim transaction"))?;
        let claimed = sqlx::query!(
            r#"
            WITH claimed AS (
                SELECT id
                  FROM listing_page_work
                 WHERE source_id = $1::smallint
                   AND state IN ('queued', 'running')
                   AND ((state = 'queued' AND not_before <= now())
                     OR (state = 'running' AND lease_expires_at <= now()))
                 ORDER BY order_key, id
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED
            )
            UPDATE listing_page_work w
               SET state = 'running',
                   claimed_at = now(),
                   lease_expires_at = now() + make_interval(secs => $2),
                   attempts = w.attempts + 1
              FROM claimed
             WHERE w.id = claimed.id
            RETURNING w.id, w.url::text AS "url!", w.attempts::integer AS "attempts!"
            "#,
            source_id.get(),
            lease.as_secs_f64()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::database("claiming a listing page"))?;
        tx.commit()
            .await
            .map_err(Error::database("committing a claim"))?;
        Ok(claimed.map(|claimed| ListingPageWork {
            id: ListingPageId::new(claimed.id),
            url: claimed.url,
            attempts: claimed.attempts,
        }))
    }

    /// Mark a listing page done.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn complete_listing_page(&self, id: ListingPageId) -> Result<()> {
        sqlx::query!(
            "UPDATE listing_page_work
                SET state = 'done', claimed_at = NULL, lease_expires_at = NULL
              WHERE id = $1",
            id.get()
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("completing listing page work {id}"),
            source,
        })?;
        Ok(())
    }

    /// Record a failed try: queue the unit again after `backoff`, or
    /// mark it failed once it has had `max_attempts` tries. Returns whether it
    /// finally failed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn fail_listing_page(
        &self,
        id: ListingPageId,
        error: &str,
        max_attempts: NonZeroU32,
        backoff: Duration,
    ) -> Result<bool> {
        let failed = sqlx::query_scalar!(
            "UPDATE listing_page_work
                SET state = CASE WHEN attempts >= $3::bigint THEN 'failed'::work_state
                                 ELSE 'queued'::work_state END,
                    last_error = $2::text::error_text,
                    not_before = CASE WHEN attempts >= $3::bigint THEN not_before
                                      ELSE now() + make_interval(secs => $4) END,
                    claimed_at = NULL, lease_expires_at = NULL
              WHERE id = $1
            RETURNING state = 'failed' AS \"failed!\"",
            id.get(),
            error,
            i64::from(max_attempts.get()),
            backoff.as_secs_f64()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("failing listing page work {id}"),
            source,
        })?;
        Ok(failed)
    }

    /// Return a claimed listing page to its queue for a clean stop. The
    /// interrupted try is not a failure, so it gives its attempt back.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn release_listing_page(&self, id: ListingPageId) -> Result<()> {
        sqlx::query!(
            "UPDATE listing_page_work
                SET state = 'queued', claimed_at = NULL, lease_expires_at = NULL,
                    attempts = GREATEST(attempts - 1, 0)::attempt_count
              WHERE id = $1 AND state = 'running'",
            id.get()
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("releasing listing page work {id}"),
            source,
        })?;
        Ok(())
    }

    /// Whether any of the Source's listing pages is still queued or running.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn pending_listing_pages(&self, source_id: SourceId) -> Result<bool> {
        let pending = sqlx::query_scalar!(
            "SELECT count(*) AS \"pending!\" FROM listing_page_work
              WHERE source_id = $1::smallint AND state IN ('queued', 'running')",
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("counting the pending listing pages"))?;
        Ok(pending > 0)
    }

    /// The URLs of the Source's pending listing pages.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn pending_listing_page_urls(&self, source_id: SourceId) -> Result<Vec<String>> {
        sqlx::query_scalar!(
            "SELECT url::text AS \"url!\" FROM listing_page_work
              WHERE source_id = $1::smallint AND state IN ('queued', 'running')
              ORDER BY id",
            source_id.get()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the pending listing pages"))
    }

    /// Record that a listing's latest walk completed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn record_listing_walk(&self, source_id: SourceId, listing: &str) -> Result<()> {
        sqlx::query!(
            "INSERT INTO source_listing_walk (source_id, listing, completed_at)
             VALUES ($1::smallint, $2::text::listing_key, now())
             ON CONFLICT (source_id, listing)
             DO UPDATE SET completed_at = EXCLUDED.completed_at",
            source_id.get(),
            listing
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("recording the completed {listing} walk"),
            source,
        })?;
        Ok(())
    }

    /// Whether every one of the Source's listings has a completed walk.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn has_completed_walks(
        &self,
        source_id: SourceId,
        listings: &[&str],
    ) -> Result<bool> {
        if listings.is_empty() {
            return Ok(false);
        }
        let listings = listings
            .iter()
            .map(|listing| listing.to_string())
            .collect::<Vec<_>>();
        let walked = sqlx::query_scalar!(
            "SELECT count(*) AS \"walked!\" FROM source_listing_walk
              WHERE source_id = $1::smallint
                AND listing::text = ANY($2::text[])",
            source_id.get(),
            &listings
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("reading the completed listing walks"))?;
        Ok(walked as usize == listings.len())
    }

    /// The Source's listings whose latest completed walk is missing or older
    /// than `age`; a Refresh walks those again.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn stale_listings(
        &self,
        source_id: SourceId,
        listings: &[&str],
        age: Duration,
    ) -> Result<Vec<String>> {
        if listings.is_empty() {
            return Ok(Vec::new());
        }
        let listings = listings
            .iter()
            .map(|listing| listing.to_string())
            .collect::<Vec<_>>();
        sqlx::query_scalar!(
            r#"
            SELECT l.listing AS "listing!"
              FROM unnest($2::text[]) AS l(listing)
              LEFT JOIN source_listing_walk w
                ON w.source_id = $1::smallint AND w.listing::text = l.listing
             WHERE w.completed_at IS NULL
                OR w.completed_at < now() - make_interval(secs => $3)
             ORDER BY l.listing
            "#,
            source_id.get(),
            &listings,
            age.as_secs_f64()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(Error::database("reading the stale listings"))
    }

    /// Claim one pending Fetch under a lease, if there is one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn claim_image_collection_fetch(
        &self,
        source_id: SourceId,
        lease: Duration,
    ) -> Result<Option<ImageCollectionFetchWork>> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting a Fetch claim transaction"))?;
        let claimed = sqlx::query!(
            r#"
            WITH claimed AS (
                SELECT id
                  FROM image_collection_fetch_work
                 WHERE source_id = $1::smallint
                   AND state IN ('queued', 'running')
                   AND ((state = 'queued' AND not_before <= now())
                     OR (state = 'running' AND lease_expires_at <= now()))
                 ORDER BY order_key, id
                 LIMIT 1
                 FOR UPDATE SKIP LOCKED
            )
            UPDATE image_collection_fetch_work w
               SET state = 'running',
                   claimed_at = now(),
                   lease_expires_at = now() + make_interval(secs => $2),
                   attempts = w.attempts + 1
              FROM claimed
             WHERE w.id = claimed.id
            RETURNING w.id, w.image_collection_ref::text AS "source_ref!", w.order_key,
                      w.attempts::integer AS "attempts!"
            "#,
            source_id.get(),
            lease.as_secs_f64()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::database("claiming an Image Collection Fetch"))?;
        let Some(claimed) = claimed else {
            tx.commit()
                .await
                .map_err(Error::database("committing a Fetch claim"))?;
            return Ok(None);
        };
        let mut work = ImageCollectionFetchWork {
            id: ImageCollectionFetchId::new(claimed.id),
            source_ref: claimed.source_ref,
            source_url: String::new(),
            attempts: claimed.attempts,
            order_key: claimed.order_key,
        };
        work.source_url = sqlx::query_scalar!(
            "SELECT url::text AS \"url!\" FROM image_collection
              WHERE source_id = $1::smallint AND ref = $2::text::source_ref",
            source_id.get(),
            work.source_ref
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::database(
            "reading the claimed Image Collection's URL",
        ))?;
        tx.commit()
            .await
            .map_err(Error::database("committing a Fetch claim"))?;
        Ok(Some(work))
    }

    /// Mark an Image Collection Fetch done.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn complete_image_collection_fetch(&self, id: ImageCollectionFetchId) -> Result<()> {
        sqlx::query!(
            "UPDATE image_collection_fetch_work
                SET state = 'done', claimed_at = NULL, lease_expires_at = NULL
              WHERE id = $1",
            id.get()
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("completing Image Collection Fetch work {id}"),
            source,
        })?;
        Ok(())
    }

    /// Record a failed try: queue the unit again after `backoff`, or
    /// mark it failed once it has had `max_attempts` tries. Returns whether it
    /// finally failed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn fail_image_collection_fetch(
        &self,
        id: ImageCollectionFetchId,
        error: &str,
        max_attempts: NonZeroU32,
        backoff: Duration,
    ) -> Result<bool> {
        let failed = sqlx::query_scalar!(
            "UPDATE image_collection_fetch_work
                SET state = CASE WHEN attempts >= $3::bigint THEN 'failed'::work_state
                                 ELSE 'queued'::work_state END,
                    last_error = $2::text::error_text,
                    not_before = CASE WHEN attempts >= $3::bigint THEN not_before
                                      ELSE now() + make_interval(secs => $4) END,
                    claimed_at = NULL, lease_expires_at = NULL
              WHERE id = $1
            RETURNING state = 'failed' AS \"failed!\"",
            id.get(),
            error,
            i64::from(max_attempts.get()),
            backoff.as_secs_f64()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("failing Image Collection Fetch work {id}"),
            source,
        })?;
        Ok(failed)
    }

    /// Return a claimed Fetch to its queue for a clean stop, giving its
    /// attempt back because the stop is not a failure.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn release_image_collection_fetch(&self, id: ImageCollectionFetchId) -> Result<()> {
        sqlx::query!(
            "UPDATE image_collection_fetch_work
                SET state = 'queued', claimed_at = NULL, lease_expires_at = NULL,
                    attempts = GREATEST(attempts - 1, 0)::attempt_count
              WHERE id = $1 AND state = 'running'",
            id.get()
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("releasing Image Collection Fetch work {id}"),
            source,
        })?;
        Ok(())
    }

    /// Whether any of the Source's Fetches is still queued or running.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn pending_image_collection_fetches(&self, source_id: SourceId) -> Result<bool> {
        let pending = sqlx::query_scalar!(
            "SELECT count(*) AS \"pending!\" FROM image_collection_fetch_work
              WHERE source_id = $1::smallint AND state IN ('queued', 'running')",
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("counting the pending Fetches"))?;
        Ok(pending > 0)
    }

    /// Apply one page of Images: upsert them in order, keep the ones the
    /// Source dropped as unlisted, record the check, and queue downloads under
    /// their Image Collection's Crawl Order key. Returns how many downloads it
    /// newly enqueued.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn apply_image_collection_images(
        &self,
        source_id: SourceId,
        image_collection_ref: &str,
        reported_count: i32,
        order_key: i64,
        images: &[ImageDescriptor],
    ) -> Result<usize> {
        let mut tx = self.pool.begin().await.map_err(Error::database(
            "starting an Image Collection apply transaction",
        ))?;
        let previous = sqlx::query_scalar!(
            r#"
            SELECT c.reported_count::integer AS "reported_count!"
              FROM image_collection_check c
              JOIN image_collection ic ON ic.id = c.image_collection_id
             WHERE ic.source_id = $1::smallint AND ic.ref = $2::text::source_ref
             FOR UPDATE OF c
            "#,
            source_id.get(),
            image_collection_ref
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("reading Image Collection {image_collection_ref}'s last count"),
            source,
        })?;

        // An unchanged count means nothing on the page moved, so leave the
        // Images alone and record only that the page was read again.
        if previous == Some(reported_count) {
            sqlx::query!(
                "UPDATE image_collection_check c
                    SET checked_at = now()
                   FROM image_collection ic
                  WHERE ic.id = c.image_collection_id
                    AND ic.source_id = $1::smallint
                    AND ic.ref = $2::text::source_ref",
                source_id.get(),
                image_collection_ref
            )
            .execute(&mut *tx)
            .await
            .map_err(|source| Error::Database {
                operation: format!("recording Image Collection {image_collection_ref}'s check"),
                source,
            })?;
            tx.commit().await.map_err(Error::database(
                "committing an unchanged Image Collection check",
            ))?;
            return Ok(0);
        }

        // A reordered show moves positions past each other before it settles.
        sqlx::query!("SET CONSTRAINTS image_listed_position_excl DEFERRED")
            .execute(&mut *tx)
            .await
            .map_err(Error::database("deferring the Image position constraint"))?;

        sqlx::query!(
            "INSERT INTO image_collection_check
                 (image_collection_id, reported_count, checked_at)
             SELECT id, $2::int::picture_count, now()
               FROM image_collection
              WHERE source_id = $1::smallint AND ref = $3::text::source_ref
             ON CONFLICT (image_collection_id) DO UPDATE
                SET reported_count = EXCLUDED.reported_count,
                    checked_at = EXCLUDED.checked_at",
            source_id.get(),
            reported_count,
            image_collection_ref
        )
        .execute(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("recording Image Collection {image_collection_ref}'s check"),
            source,
        })?;

        for (position, image) in images.iter().enumerate() {
            sqlx::query!(
                "INSERT INTO image
                     (source_id, ref, url, image_collection_ref, position,
                      listed, last_seen_at)
                 VALUES ($1::smallint, $2::text::source_ref, $3::text::http_url,
                         $4::text::source_ref, $5::int::image_position, true, now())
                 ON CONFLICT (source_id, ref) DO UPDATE
                    SET url = EXCLUDED.url,
                        image_collection_ref = EXCLUDED.image_collection_ref,
                        position = EXCLUDED.position,
                        listed = true,
                        last_seen_at = now()",
                source_id.get(),
                image.source_ref,
                image.source_url,
                image_collection_ref,
                position as i32
            )
            .execute(&mut *tx)
            .await
            .map_err(|source| Error::Database {
                operation: format!("storing Image {}", image.source_ref),
                source,
            })?;
        }

        let seen = images
            .iter()
            .map(|image| image.source_ref.clone())
            .collect::<Vec<_>>();
        sqlx::query!(
            "UPDATE image
                SET listed = false
              WHERE source_id = $1::smallint
                AND image_collection_ref = $2::text::source_ref
                AND listed
                AND NOT (ref::text = ANY($3::text[]))",
            source_id.get(),
            image_collection_ref,
            &seen
        )
        .execute(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("unlisting dropped Images of {image_collection_ref}"),
            source,
        })?;

        let enqueued = sqlx::query!(
            "INSERT INTO image_download_work (source_id, image_ref, order_key)
             SELECT i.source_id, i.ref, $3
               FROM image i
              WHERE i.source_id = $1::smallint
                AND i.image_collection_ref = $2::text::source_ref
                AND i.listed
                AND NOT EXISTS (
                    SELECT 1 FROM rendition r
                     WHERE r.image_id = i.id AND r.kind = 'full'::rendition_kind)
             ON CONFLICT (source_id, image_ref)
                 WHERE state IN ('queued', 'running')
             DO NOTHING",
            source_id.get(),
            image_collection_ref,
            order_key
        )
        .execute(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("enqueuing the downloads of {image_collection_ref}"),
            source,
        })?
        .rows_affected() as usize;

        tx.commit()
            .await
            .map_err(Error::database("committing an Image Collection apply"))?;
        Ok(enqueued)
    }

    /// Claim one pending Image download under a lease, if there is one.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn claim_image_download(
        &self,
        source_id: SourceId,
        lease: Duration,
    ) -> Result<Option<ImageDownloadWork>> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting a download claim transaction"))?;
        let claimed = sqlx::query!(
            r#"
            WITH claimed AS (
                SELECT w.id, w.state
                  FROM image_download_work w
                  JOIN image i
                    ON i.source_id = w.source_id AND i.ref = w.image_ref
                 WHERE w.source_id = $1::smallint
                   AND w.state IN ('queued', 'running')
                   AND ((w.state = 'queued' AND w.not_before <= now())
                     OR (w.state = 'running' AND w.lease_expires_at <= now()))
                 -- An Image download inherits its Image Collection's key; its
                 -- position breaks the tie, so a show downloads as it walked.
                 ORDER BY w.order_key, i.position, w.id
                 LIMIT 1
                 FOR UPDATE OF w SKIP LOCKED
            )
            UPDATE image_download_work w
               SET state = 'running',
                   claimed_at = now(),
                   lease_expires_at = now() + make_interval(secs => $2),
                   attempts = w.attempts + 1
              FROM claimed
             WHERE w.id = claimed.id
            RETURNING w.id, w.image_ref::text AS "source_ref!",
                      w.attempts::integer AS "attempts!",
                      claimed.state = 'queued' AS "was_queued!"
            "#,
            source_id.get(),
            lease.as_secs_f64()
        )
        .fetch_optional(&mut *tx)
        .await
        .map_err(Error::database("claiming an Image download"))?;
        let Some(claimed) = claimed else {
            tx.commit()
                .await
                .map_err(Error::database("committing a download claim"))?;
            return Ok(None);
        };
        let image = sqlx::query!(
            "SELECT id, url::text AS \"url!\" FROM image
              WHERE source_id = $1::smallint AND ref = $2::text::source_ref",
            source_id.get(),
            claimed.source_ref
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(Error::database("reading the claimed Image's URL"))?;
        tx.commit()
            .await
            .map_err(Error::database("committing a download claim"))?;
        Ok(Some(ImageDownloadWork {
            id: ImageDownloadId::new(claimed.id),
            image_id: ImageId::new(image.id),
            source_ref: claimed.source_ref,
            source_url: image.url,
            attempts: claimed.attempts,
            was_queued: claimed.was_queued,
        }))
    }

    /// Mark an Image download done.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn complete_image_download(&self, id: ImageDownloadId) -> Result<()> {
        sqlx::query!(
            "UPDATE image_download_work
                SET state = 'done', claimed_at = NULL, lease_expires_at = NULL
              WHERE id = $1",
            id.get()
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("completing Image download work {id}"),
            source,
        })?;
        Ok(())
    }

    /// Record a failed try: queue the unit again after `backoff`, or
    /// mark it failed once it has had `max_attempts` tries. Returns whether the
    /// unit finally failed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn fail_image_download(
        &self,
        id: ImageDownloadId,
        error: &str,
        max_attempts: NonZeroU32,
        backoff: Duration,
    ) -> Result<bool> {
        let failed = sqlx::query_scalar!(
            "UPDATE image_download_work
                SET state = CASE WHEN attempts >= $3::bigint THEN 'failed'::work_state
                                 ELSE 'queued'::work_state END,
                    last_error = $2::text::error_text,
                    not_before = CASE WHEN attempts >= $3::bigint THEN not_before
                                      ELSE now() + make_interval(secs => $4) END,
                    claimed_at = NULL, lease_expires_at = NULL
              WHERE id = $1
            RETURNING state = 'failed' AS \"failed!\"",
            id.get(),
            error,
            i64::from(max_attempts.get()),
            backoff.as_secs_f64()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("failing Image download work {id}"),
            source,
        })?;
        Ok(failed)
    }

    /// Return a claimed Image download to its queue for a clean stop, giving
    /// its attempt back because the stop is not a failure.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be written.
    pub async fn release_image_download(&self, id: ImageDownloadId) -> Result<()> {
        sqlx::query!(
            "UPDATE image_download_work
                SET state = 'queued', claimed_at = NULL, lease_expires_at = NULL,
                    attempts = GREATEST(attempts - 1, 0)::attempt_count
              WHERE id = $1 AND state = 'running'",
            id.get()
        )
        .execute(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("releasing Image download work {id}"),
            source,
        })?;
        Ok(())
    }

    /// Whether any of the Source's Image downloads is still queued or running.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn pending_image_downloads(&self, source_id: SourceId) -> Result<bool> {
        let pending = sqlx::query_scalar!(
            "SELECT count(*) AS \"pending!\" FROM image_download_work
              WHERE source_id = $1::smallint AND state IN ('queued', 'running')",
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("counting the pending Image downloads"))?;
        Ok(pending > 0)
    }

    /// Enqueue a fresh download for every Image whose latest download failed
    /// and which still has no thumbnail. A download only ends done after both
    /// Renditions are stored, so a thumbnail is exactly its finished marker; a
    /// full Rendition alone can be left behind by a failed unit's second half.
    /// Returns how many became pending.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn retry_failed_image_downloads(&self, source_id: SourceId) -> Result<usize> {
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting the failed downloads' retry"))?;
        let enqueued =
            enqueue_failed_downloads(&mut tx, source_id)
                .await
                .map_err(Error::database(
                    "enqueuing the failed Image downloads again",
                ))?;
        tx.commit()
            .await
            .map_err(Error::database("committing the failed downloads' retry"))?;
        Ok(enqueued)
    }

    /// How many of the Source's units are running, over every queue.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn running_work(&self, source_id: SourceId) -> Result<usize> {
        let running = sqlx::query_scalar!(
            "SELECT (SELECT count(*) FROM listing_page_work
                      WHERE source_id = $1::smallint AND state = 'running')
                  + (SELECT count(*) FROM image_collection_fetch_work
                      WHERE source_id = $1::smallint AND state = 'running')
                  + (SELECT count(*) FROM image_download_work
                      WHERE source_id = $1::smallint AND state = 'running')
                  AS \"running!\"",
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("counting the running work"))?;
        Ok(running as usize)
    }

    /// Store a Rendition's bytes once under their sha256, then record the
    /// stored object and the Rendition in one transaction.
    ///
    /// Returns the bytes it added to the catalogue, and whether the Rendition
    /// itself is new (an Image may be downloaded again after its thumbnail
    /// failed, keeping its full Rendition).
    ///
    /// # Errors
    ///
    /// Returns [`Error::EmptyRendition`] when `bytes` is empty,
    /// [`Error::PutObject`] when S3 refuses the object, and
    /// [`Error::Database`] when a read or write fails.
    pub async fn store_rendition(
        &self,
        image_id: ImageId,
        kind: RenditionKind,
        bytes: &[u8],
        width: i32,
        height: i32,
        content_type: &str,
    ) -> Result<StoredRendition> {
        if bytes.is_empty() {
            return Err(Error::EmptyRendition { kind });
        }
        let sha256 = Sha256::digest(bytes);
        let key = object_key(&sha256);
        match self
            .s3
            .put_object()
            .bucket(&self.bucket)
            .key(&key)
            .content_type(content_type)
            .if_none_match("*")
            .body(ByteStream::from(bytes.to_vec()))
            .send()
            .await
        {
            Ok(_) => {}
            // 412 means the object is already stored; the retry adopts it.
            Err(err)
                if err
                    .raw_response()
                    .is_some_and(|response| response.status().as_u16() == 412) => {}
            Err(source) => {
                return Err(Error::PutObject {
                    key: key.clone(),
                    source: Box::new(source),
                });
            }
        }

        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting a Rendition transaction"))?;
        let object = sqlx::query!(
            "INSERT INTO stored_object
                 (sha256, byte_size, width, height, content_type)
             VALUES ($1::bytea::sha256_digest, $2::bigint::byte_count,
                     $3::int::pixel_count, $4::int::pixel_count,
                     $5::text::image_media_type)
             ON CONFLICT (sha256) DO NOTHING",
            &sha256[..],
            bytes.len() as i64,
            width,
            height,
            content_type
        )
        .execute(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("recording the stored object {key}"),
            source,
        })?;
        let added = match object.rows_affected() {
            1 => Bytes::new(bytes.len() as i64).expect("a slice's length fits in i64"),
            _ => Bytes::ZERO,
        };
        // An inserted row has xmax = 0; a row updated through ON CONFLICT has
        // the current transaction's id there instead.
        let created = sqlx::query_scalar!(
            "INSERT INTO rendition (image_id, kind, sha256)
             VALUES ($1, $2::text::rendition_kind, $3::bytea::sha256_digest)
             ON CONFLICT (image_id, kind) DO UPDATE
                SET sha256 = EXCLUDED.sha256
             RETURNING (xmax = 0) AS \"created!\"",
            image_id.get(),
            kind.as_str(),
            &sha256[..]
        )
        .fetch_one(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("recording Image {image_id}'s {kind:?} Rendition"),
            source,
        })?;
        tx.commit()
            .await
            .map_err(Error::database("committing a Rendition transaction"))?;
        Ok(StoredRendition {
            added_bytes: added,
            created,
        })
    }

    /// One Image's Renditions, full before thumbnail.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn image_renditions(&self, image_id: ImageId) -> Result<Vec<Rendition>> {
        let rows = sqlx::query_as!(
            RenditionRow,
            r#"
            SELECT r.kind AS "kind!: RenditionKind",
                   r.sha256,
                   so.width::integer AS "width!",
                   so.height::integer AS "height!",
                   so.byte_size::bigint AS "byte_size!",
                   so.content_type::text AS "content_type!"
              FROM rendition r
              JOIN stored_object so ON so.sha256 = r.sha256
             WHERE r.image_id = $1
             ORDER BY r.kind
            "#,
            image_id.get()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("reading Image {image_id}'s Renditions"),
            source,
        })?;
        Ok(rows
            .into_iter()
            .map(|row| Rendition {
                kind: row.kind,
                sha256: row.sha256,
                width: row.width,
                height: row.height,
                byte_size: Bytes::new(row.byte_size)
                    .expect("a stored object's byte size is positive"),
                content_type: row.content_type,
            })
            .collect())
    }

    /// A stored object's bytes, by the sha256 that names it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GetObject`] when S3 refuses the object and
    /// [`Error::ReadObject`] when its body cannot be read.
    pub async fn rendition_bytes(&self, sha256: &[u8]) -> Result<Vec<u8>> {
        let key = object_key(sha256);
        let response = self
            .s3
            .get_object()
            .bucket(&self.bucket)
            .key(&key)
            .send()
            .await
            .map_err(|source| Error::GetObject {
                key: key.clone(),
                source: Box::new(source),
            })?;
        let bytes = response
            .body
            .collect()
            .await
            .map_err(|source| Error::ReadObject {
                key,
                source: BodyReadError::new(source),
            })?;
        Ok(bytes.into_bytes().to_vec())
    }

    /// A stored object's body streamed from S3, by the sha256 that names it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GetObject`] when S3 refuses the object.
    pub async fn rendition_stream(&self, sha256: &[u8]) -> Result<RenditionStream> {
        let key = object_key(sha256);
        let response = self
            .s3
            .get_object()
            .bucket(&self.bucket)
            .key(&key)
            .send()
            .await
            .map_err(|source| Error::GetObject {
                key: key.clone(),
                source: Box::new(source),
            })?;
        let content_length = response
            .content_length()
            .and_then(|length| u64::try_from(length).ok());
        Ok(RenditionStream {
            key,
            content_length,
            body: Box::pin(response.body.into_inner()),
        })
    }

    /// The Storage Budget: every stored object's byte size, each once.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the sum cannot be read.
    pub async fn stored_bytes(&self) -> Result<Bytes> {
        let bytes = sqlx::query_scalar!(
            "SELECT coalesce(sum(byte_size), 0)::bigint AS \"bytes!\" FROM stored_object"
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("reading the bytes stored"))?;
        Ok(Bytes::new(bytes).expect("stored byte sizes are non-negative"))
    }

    /// Whether an Admin has paused this Source's crawl (migration 0011). A row
    /// means paused; deleting it means resumed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn source_paused(&self, source_id: SourceId) -> Result<bool> {
        sqlx::query_scalar!(
            "SELECT EXISTS (SELECT 1 FROM source_pause WHERE source_id = $1::smallint)
                AS \"paused!\"",
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("reading the Source's pause"))
    }

    /// The Storage Budget an Admin set, if one is set; otherwise
    /// `RUNWAY_STORAGE_BUDGET` applies.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the row cannot be read.
    pub async fn storage_budget_override(&self) -> Result<Option<Bytes>> {
        let budget = sqlx::query_scalar!(
            "SELECT budget::bigint AS \"budget!\" FROM storage_budget_override"
        )
        .fetch_optional(&self.pool)
        .await
        .map_err(Error::database("reading the Storage Budget override"))?;
        Ok(budget.map(|bytes| Bytes::new(bytes).expect("a Storage Budget is non-negative")))
    }

    /// The progress counts whose tables stay small enough to read every time.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the counts cannot be read.
    pub async fn progress_counts(&self, source_id: SourceId) -> Result<ProgressCounts> {
        let row = sqlx::query!(
            r#"
            SELECT
                (SELECT count(*) FROM image_collection
                  WHERE source_id = $1::smallint) AS "image_collections_discovered!",
                (SELECT count(*) FROM image_collection_check k
                   JOIN image_collection ic ON ic.id = k.image_collection_id
                  WHERE ic.source_id = $1::smallint) AS "image_collections_fetched!",
                (SELECT count(*) FILTER (WHERE state = 'queued')
                   FROM listing_page_work
                  WHERE source_id = $1::smallint
                    AND state IN ('queued', 'running')) AS "listing_pages_queued!",
                (SELECT count(*) FILTER (WHERE state = 'queued')
                   FROM image_collection_fetch_work
                  WHERE source_id = $1::smallint
                    AND state IN ('queued', 'running'))
                    AS "image_collection_fetches_queued!"
            "#,
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("reading the progress counts"))?;
        Ok(ProgressCounts {
            image_collections_discovered: row.image_collections_discovered,
            image_collections_fetched: row.image_collections_fetched,
            listing_pages_queued: row.listing_pages_queued,
            image_collection_fetches_queued: row.image_collection_fetches_queued,
        })
    }

    /// Upsert this Worker instance's Heartbeat and, in the same transaction,
    /// the Storage Budget it applies. With no budget its budget row is removed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when a read or write fails.
    pub async fn report_heartbeat(
        &self,
        heartbeat: &Heartbeat,
        budget: Option<Bytes>,
    ) -> Result<()> {
        let instance_id = heartbeat.instance_id.to_string();
        let mut tx = self
            .pool
            .begin()
            .await
            .map_err(Error::database("starting the Heartbeat transaction"))?;
        sqlx::query!(
            r#"
            INSERT INTO worker_heartbeat
                (instance_id, source_id, started_at, reported_at, state, concurrency,
                 image_collections_discovered, image_collections_fetched, images_stored,
                 stored_bytes, listing_pages_queued, listing_pages_failed,
                 image_collection_fetches_queued, image_collection_fetches_failed,
                 image_downloads_queued, image_downloads_failed)
            VALUES ($1::text::uuid, $2::smallint, $3, $4, $5::text::worker_state,
                    $6::bigint, $7::bigint, $8::bigint, $9::bigint, $10::bigint,
                    $11::bigint, $12::bigint, $13::bigint, $14::bigint, $15::bigint,
                    $16::bigint)
            ON CONFLICT (instance_id) DO UPDATE
               SET reported_at = EXCLUDED.reported_at,
                   state = EXCLUDED.state,
                   concurrency = EXCLUDED.concurrency,
                   image_collections_discovered = EXCLUDED.image_collections_discovered,
                   image_collections_fetched = EXCLUDED.image_collections_fetched,
                   images_stored = EXCLUDED.images_stored,
                   stored_bytes = EXCLUDED.stored_bytes,
                   listing_pages_queued = EXCLUDED.listing_pages_queued,
                   listing_pages_failed = EXCLUDED.listing_pages_failed,
                   image_collection_fetches_queued = EXCLUDED.image_collection_fetches_queued,
                   image_collection_fetches_failed = EXCLUDED.image_collection_fetches_failed,
                   image_downloads_queued = EXCLUDED.image_downloads_queued,
                   image_downloads_failed = EXCLUDED.image_downloads_failed
            "#,
            instance_id.as_str(),
            heartbeat.source_id.get(),
            heartbeat.started_at,
            heartbeat.reported_at,
            heartbeat.state.as_str(),
            heartbeat.concurrency,
            heartbeat.image_collections_discovered,
            heartbeat.image_collections_fetched,
            heartbeat.images_stored,
            heartbeat.stored_bytes.get(),
            heartbeat.listing_pages_queued,
            heartbeat.listing_pages_failed,
            heartbeat.image_collection_fetches_queued,
            heartbeat.image_collection_fetches_failed,
            heartbeat.image_downloads_queued,
            heartbeat.image_downloads_failed
        )
        .execute(&mut *tx)
        .await
        .map_err(|source| Error::Database {
            operation: format!("writing the Heartbeat of {instance_id}"),
            source,
        })?;
        match budget {
            Some(budget) => sqlx::query!(
                "INSERT INTO worker_heartbeat_budget (instance_id, budget)
                 VALUES ($1::text::uuid, $2::bigint::byte_budget)
                 ON CONFLICT (instance_id) DO UPDATE SET budget = EXCLUDED.budget",
                instance_id.as_str(),
                budget.get()
            )
            .execute(&mut *tx)
            .await
            .map_err(|source| Error::Database {
                operation: format!("writing the Heartbeat's budget of {instance_id}"),
                source,
            })?,
            None => sqlx::query!(
                "DELETE FROM worker_heartbeat_budget WHERE instance_id = $1::text::uuid",
                instance_id.as_str()
            )
            .execute(&mut *tx)
            .await
            .map_err(|source| Error::Database {
                operation: format!("removing the Heartbeat's budget of {instance_id}"),
                source,
            })?,
        };
        tx.commit()
            .await
            .map_err(Error::database("committing the Heartbeat"))
    }

    /// The progress counts too large to repeat: the Images with a full
    /// Rendition, and every queue's failed units and Image downloads. The
    /// Worker seeds its running figures from these once at startup.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the counts cannot be read.
    pub async fn catalogue_counts(&self, source_id: SourceId) -> Result<CatalogueCounts> {
        let row = sqlx::query!(
            r#"
            SELECT
                (SELECT count(*) FROM image i
                   JOIN rendition r ON r.image_id = i.id AND r.kind = 'full'
                  WHERE i.source_id = $1::smallint) AS "images_stored!",
                (SELECT count(*) FROM listing_page_work
                  WHERE source_id = $1::smallint AND state = 'failed')
                    AS "listing_pages_failed!",
                (SELECT count(*) FROM image_collection_fetch_work
                  WHERE source_id = $1::smallint AND state = 'failed')
                    AS "image_collection_fetches_failed!",
                (SELECT count(*) FROM image_download_work
                  WHERE source_id = $1::smallint AND state = 'queued')
                    AS "image_downloads_queued!",
                (SELECT count(*) FROM image_download_work
                  WHERE source_id = $1::smallint AND state = 'failed')
                    AS "image_downloads_failed!"
            "#,
            source_id.get()
        )
        .fetch_one(&self.pool)
        .await
        .map_err(Error::database("reading the catalogue counts"))?;
        Ok(CatalogueCounts {
            images_stored: row.images_stored,
            listing_pages_failed: row.listing_pages_failed,
            image_collection_fetches_failed: row.image_collection_fetches_failed,
            image_downloads_queued: row.image_downloads_queued,
            image_downloads_failed: row.image_downloads_failed,
        })
    }

    /// One Image Collection's Images in position order.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Database`] when the rows cannot be read.
    pub async fn image_collection_images(
        &self,
        image_collection_id: ImageCollectionId,
    ) -> Result<Vec<Image>> {
        sqlx::query_as!(
            Image,
            r#"
            SELECT i.ref::text AS "source_ref!",
                   i.url::text AS "source_url!",
                   i.position::integer AS "position!",
                   i.listed
              FROM image i
              JOIN image_collection ic
                ON ic.source_id = i.source_id
               AND ic.ref = i.image_collection_ref
             WHERE ic.id = $1
             ORDER BY i.position, i.id
            "#,
            image_collection_id.get()
        )
        .fetch_all(&self.pool)
        .await
        .map_err(|source| Error::Database {
            operation: format!("reading Image Collection {image_collection_id}'s Images"),
            source,
        })
    }
}

/// Find the Designer by normalised name among all Designers, follow its Merge
/// chain to the survivor, and create one only when there is none.
async fn upsert_designer(
    conn: &mut Transaction<'_, Postgres>,
    source_id: SourceId,
    name: &str,
) -> Result<DesignerId> {
    let survivor = sqlx::query_scalar!(
        r#"
        WITH RECURSIVE chain AS (
            SELECT id, merged_into_id
              FROM designer
             WHERE normalise_name(name) = normalise_name($1)
            UNION
            SELECT d.id, d.merged_into_id
              FROM designer d
              JOIN chain ON d.id = chain.merged_into_id
        )
        SELECT id AS "id!" FROM chain WHERE merged_into_id IS NULL
        "#,
        name
    )
    .fetch_optional(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("finding the Designer named {name:?}"),
        source,
    })?;

    let designer_id = match survivor {
        Some(id) => DesignerId::new(id),
        None => DesignerId::new(
            sqlx::query_scalar!(
                "INSERT INTO designer (name) VALUES ($1::text) RETURNING id",
                name.trim()
            )
            .fetch_one(&mut **conn)
            .await
            .map_err(|source| Error::Database {
                operation: format!("creating the Designer named {name:?}"),
                source,
            })?,
        ),
    };

    // firstVIEW wrote the name; keep it on the link, even if another row's
    // spelling got there first.
    sqlx::query!(
        "INSERT INTO designer_source_link (designer_id, source_id, name)
         VALUES ($1, $2::smallint, $3::text)
         ON CONFLICT (designer_id, source_id) DO NOTHING",
        designer_id.get(),
        source_id.get(),
        name
    )
    .execute(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("linking Designer {designer_id} to its Source"),
        source,
    })?;
    Ok(designer_id)
}

/// Upsert the Collection on the surviving Designer, following the Collection's
/// own Merge pointers too.
async fn upsert_collection(
    conn: &mut Transaction<'_, Postgres>,
    source_id: SourceId,
    designer_id: DesignerId,
    descriptor: &ImageCollectionDescriptor,
) -> Result<CollectionId> {
    let survivor = sqlx::query_scalar!(
        r#"
        WITH RECURSIVE
            designers AS (
                SELECT $1::bigint AS id
                UNION
                SELECT d.id
                  FROM designer d
                  JOIN designers ON d.merged_into_id = designers.id
            ),
            matches AS (
                SELECT c.id, c.designer_id, c.merged_into_id
                  FROM collection c
                 WHERE c.designer_id IN (SELECT id FROM designers)
                   AND c.season_year = $2::smallint
                   AND c.season_term = $3::text::season_term
                   AND c.category = $4::text::category
                   AND c.gender = $5::text::gender
            ),
            chain AS (
                SELECT id, designer_id, merged_into_id FROM matches
                UNION
                SELECT c.id, c.designer_id, c.merged_into_id
                  FROM collection c
                  JOIN chain ON c.id = chain.merged_into_id
            )
        SELECT id AS "id!" FROM chain WHERE merged_into_id IS NULL
        -- The survivor's own Collection wins, so a Merge that left the same
        -- identity on the merged Designer's Collection cannot move it onto the
        -- survivor and violate collection_identity_key.
        ORDER BY (designer_id = $1) DESC, id
        LIMIT 1
        "#,
        designer_id.get(),
        descriptor.season.year,
        descriptor.season.term.as_str(),
        descriptor.category.as_str(),
        descriptor.gender.as_str()
    )
    .fetch_optional(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!(
            "finding {}'s {:?} Collection",
            descriptor.designer_name, descriptor.season
        ),
        source,
    })?;

    let collection_id = match survivor {
        Some(id) => {
            // A Merge may have left this Collection on a Designer that was
            // folded into the survivor; Discovery attaches it to the survivor
            // when it re-observes the Collection.
            sqlx::query!(
                "UPDATE collection SET designer_id = $1
                  WHERE id = $2 AND designer_id <> $1",
                designer_id.get(),
                id
            )
            .execute(&mut **conn)
            .await
            .map_err(|source| Error::Database {
                operation: format!("attaching Collection {id} to Designer {designer_id}"),
                source,
            })?;
            CollectionId::new(id)
        }
        None => CollectionId::new(
            sqlx::query_scalar!(
                "INSERT INTO collection
                 (designer_id, season_year, season_term, category, gender)
             VALUES ($1, $2::smallint, $3::text::season_term,
                     $4::text::category, $5::text::gender)
             RETURNING id",
                designer_id.get(),
                descriptor.season.year,
                descriptor.season.term.as_str(),
                descriptor.category.as_str(),
                descriptor.gender.as_str()
            )
            .fetch_one(&mut **conn)
            .await
            .map_err(|source| Error::Database {
                operation: format!(
                    "creating {}'s {:?} Collection",
                    descriptor.designer_name, descriptor.season
                ),
                source,
            })?,
        ),
    };

    if let Some(city) = &descriptor.city {
        set_collection_city(conn, collection_id, city).await?;
    }

    sqlx::query!(
        "INSERT INTO collection_source_link (collection_id, source_id)
         VALUES ($1, $2::smallint)
         ON CONFLICT (collection_id, source_id) DO NOTHING",
        collection_id.get(),
        source_id.get()
    )
    .execute(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("linking Collection {collection_id} to its Source"),
        source,
    })?;
    Ok(collection_id)
}

/// Record the Collection's City the first time a row names one. The schema
/// allows a Collection one City, so a later row with another City keeps the
/// first and logs a warning.
async fn set_collection_city(
    conn: &mut Transaction<'_, Postgres>,
    collection_id: CollectionId,
    city: &City,
) -> Result<()> {
    let existing = sqlx::query!(
        "SELECT city.country::text AS \"country!\", city.name::text AS \"name!\"
           FROM collection_city
           JOIN city ON city.id = collection_city.city_id
          WHERE collection_city.collection_id = $1",
        collection_id.get()
    )
    .fetch_optional(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("reading Collection {collection_id}'s City"),
        source,
    })?;

    if let Some(existing) = existing {
        if existing.country != city.country || existing.name != city.name {
            tracing::warn!(
                collection_id = collection_id.get(),
                kept = %format!("{}, {}", existing.country, existing.name),
                given = %format!("{}, {}", city.country, city.name),
                "keeping the first City a Collection was given"
            );
        }
        return Ok(());
    }

    let city_id = sqlx::query_scalar!(
        "INSERT INTO city (country, name) VALUES ($1::text, $2::text)
         ON CONFLICT (country, name) DO UPDATE SET name = EXCLUDED.name
         RETURNING id",
        city.country,
        city.name
    )
    .fetch_one(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("upserting the City {} in {}", city.name, city.country),
        source,
    })?;

    sqlx::query!(
        "INSERT INTO collection_city (collection_id, city_id)
         VALUES ($1, $2)
         ON CONFLICT (collection_id) DO NOTHING",
        collection_id.get(),
        city_id
    )
    .execute(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("giving Collection {collection_id} its City"),
        source,
    })?;
    Ok(())
}

async fn upsert_image_collection(
    conn: &mut Transaction<'_, Postgres>,
    source_id: SourceId,
    collection_id: CollectionId,
    descriptor: &ImageCollectionDescriptor,
) -> Result<ImageCollectionId> {
    let id = sqlx::query_scalar!(
        "INSERT INTO image_collection (source_id, ref, url, collection_id, kind)
         VALUES ($1::smallint, $2::text::source_ref, $3::text::http_url, $4,
                 $5::text::image_collection_kind)
         ON CONFLICT (source_id, ref) DO UPDATE
            SET url = EXCLUDED.url,
                collection_id = EXCLUDED.collection_id,
                kind = EXCLUDED.kind
         RETURNING id",
        source_id.get(),
        descriptor.source_ref,
        descriptor.source_url,
        collection_id.get(),
        descriptor.kind.as_str()
    )
    .fetch_one(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!(
            "storing Image Collection {} for Collection {collection_id}",
            descriptor.source_ref
        ),
        source,
    })?;
    Ok(ImageCollectionId::new(id))
}

/// Enqueue every failed listing page again, newest failed row per URL and
/// Crawl Order key. A page already pending is left alone.
pub(crate) async fn enqueue_failed_listing_pages(
    conn: &mut PgConnection,
    source_id: SourceId,
) -> Result<usize, sqlx::Error> {
    let enqueued = sqlx::query_scalar!(
        r#"
        INSERT INTO listing_page_work (source_id, url, order_key)
        SELECT DISTINCT ON (w.url) w.source_id, w.url, w.order_key
          FROM listing_page_work w
         WHERE w.source_id = $1::smallint
           AND w.state = 'failed'
         ORDER BY w.url, w.id DESC
        ON CONFLICT (source_id, url)
            WHERE state IN ('queued', 'running')
        DO NOTHING
        RETURNING id
        "#,
        source_id.get()
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(enqueued.len())
}

pub(crate) async fn enqueue_failed_fetches(
    conn: &mut PgConnection,
    source_id: SourceId,
) -> Result<usize, sqlx::Error> {
    let enqueued = sqlx::query_scalar!(
        r#"
        INSERT INTO image_collection_fetch_work
            (source_id, image_collection_ref, order_key)
        SELECT DISTINCT ON (w.image_collection_ref)
               w.source_id, w.image_collection_ref, w.order_key
          FROM image_collection_fetch_work w
         WHERE w.source_id = $1::smallint
           AND w.state = 'failed'
           AND NOT EXISTS (
               SELECT 1
                 FROM image_collection ic
                 JOIN image_collection_check k ON k.image_collection_id = ic.id
                WHERE ic.source_id = w.source_id
                  AND ic.ref = w.image_collection_ref)
         ORDER BY w.image_collection_ref, w.id DESC
        ON CONFLICT (source_id, image_collection_ref)
            WHERE state IN ('queued', 'running')
        DO NOTHING
        RETURNING id
        "#,
        source_id.get()
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(enqueued.len())
}

pub(crate) async fn enqueue_failed_downloads(
    conn: &mut PgConnection,
    source_id: SourceId,
) -> Result<usize, sqlx::Error> {
    let enqueued = sqlx::query_scalar!(
        r#"
        INSERT INTO image_download_work (source_id, image_ref, order_key)
        SELECT DISTINCT ON (w.image_ref) w.source_id, w.image_ref, w.order_key
          FROM image_download_work w
          JOIN image i ON i.source_id = w.source_id AND i.ref = w.image_ref
         WHERE w.source_id = $1::smallint
           AND w.state = 'failed'
           AND NOT EXISTS (
               SELECT 1 FROM rendition r
                WHERE r.image_id = i.id AND r.kind = 'thumbnail'::rendition_kind)
         ORDER BY w.image_ref, w.id DESC
        ON CONFLICT (source_id, image_ref)
            WHERE state IN ('queued', 'running')
        DO NOTHING
        RETURNING id
        "#,
        source_id.get()
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(enqueued.len())
}

/// Enqueue a Fetch for an Image Collection that has never been checked.
async fn enqueue_fetch(
    conn: &mut Transaction<'_, Postgres>,
    source_id: SourceId,
    image_collection_id: ImageCollectionId,
    source_ref: &str,
    order_key: i64,
) -> Result<()> {
    let checked = sqlx::query_scalar!(
        "SELECT EXISTS (SELECT 1 FROM image_collection_check
                         WHERE image_collection_id = $1) AS \"checked!\"",
        image_collection_id.get()
    )
    .fetch_one(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("reading Image Collection {image_collection_id}'s check"),
        source,
    })?;
    if checked {
        return Ok(());
    }

    sqlx::query!(
        "INSERT INTO image_collection_fetch_work
             (source_id, image_collection_ref, order_key)
         VALUES ($1::smallint, $2::text::source_ref, $3)
         ON CONFLICT (source_id, image_collection_ref)
             WHERE state IN ('queued', 'running')
         DO NOTHING",
        source_id.get(),
        source_ref,
        order_key
    )
    .execute(&mut **conn)
    .await
    .map_err(|source| Error::Database {
        operation: format!("enqueuing Image Collection {image_collection_id}'s Fetch"),
        source,
    })?;
    Ok(())
}

/// `objects/<first two hex>/<64 hex of sha256>`.
fn object_key(sha256: &[u8]) -> String {
    use std::fmt::Write;

    let mut hex = String::with_capacity(sha256.len() * 2);
    for byte in sha256 {
        write!(hex, "{byte:02x}").expect("writing to a String cannot fail");
    }
    format!("objects/{}/{hex}", &hex[..2])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    fn settings() -> Settings {
        Settings {
            database_url: "postgres://runway:the-db-password@localhost/runway".to_string(),
            s3_endpoint: "http://127.0.0.1:9000".to_string(),
            s3_region: "us-east-1".to_string(),
            s3_bucket: "runway".to_string(),
            s3_access_key_id: "access-key".to_string(),
            s3_secret_access_key: "the-s3-secret".into(),
        }
    }

    #[test]
    fn a_database_error_names_the_operation_and_keeps_its_cause() {
        let error = Error::Database {
            operation: "reading the Designers".to_string(),
            source: sqlx::Error::RowNotFound,
        };
        assert_eq!(error.to_string(), "reading the Designers");
        assert!(
            error.source().is_some(),
            "{error:?} keeps its database cause"
        );
    }

    #[test]
    fn a_body_read_error_keeps_its_cause() {
        let error = BodyReadError::new(std::io::Error::other("connection reset"));
        assert_eq!(error.to_string(), "connection reset");
        assert_eq!(
            error.source().expect("the cause is kept").to_string(),
            "connection reset"
        );
    }

    #[test]
    fn an_empty_rendition_names_its_kind() {
        let error = Error::EmptyRendition {
            kind: RenditionKind::Thumbnail,
        };
        assert_eq!(
            error.to_string(),
            "cannot store an empty Thumbnail Rendition"
        );
    }

    #[test]
    fn a_work_unit_id_carries_its_queue_and_its_id() {
        let unit = WorkUnitId::new(WorkQueue::ImageDownload, 42);
        assert_eq!(unit.queue(), WorkQueue::ImageDownload);
        assert_eq!(unit.get(), 42);
        assert_eq!(unit.to_string(), "42");
    }

    #[test]
    fn settings_debug_does_not_print_secrets() {
        let debug = format!("{:?}", settings());
        assert!(!debug.contains("the-s3-secret"), "{debug}");
        assert!(!debug.contains("the-db-password"), "{debug}");
        assert!(debug.contains("REDACTED"), "{debug}");
    }
}

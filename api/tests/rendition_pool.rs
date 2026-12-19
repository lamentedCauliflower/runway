//! A 200 Rendition returns its request connection to the pool before reading
//! the object from S3, so S3 reads cannot exhaust the pool.

mod harness;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode as AxumStatus;
use axum::response::{IntoResponse, Response};
use harness::{Api, fresh_env, seed_client, seed_image};
use reqwest::StatusCode;
use runway_storage::RenditionKind;
use sha2::{Digest, Sha256};
use tokio::sync::watch;

const KEY: &str = "rendition-pool-test-key";
const STORED_BYTES: &[u8] = b"the stored rendition bytes";

#[derive(Clone)]
struct FakeS3State {
    hits: Arc<AtomicUsize>,
    release: watch::Receiver<bool>,
}

async fn serve(State(state): State<FakeS3State>, method: Method) -> Response {
    if method != Method::GET {
        // Startup's CreateBucket.
        return AxumStatus::OK.into_response();
    }
    state.hits.fetch_add(1, Ordering::SeqCst);
    let mut release = state.release.clone();
    let _ = release.wait_for(|released| *released).await;
    (AxumStatus::OK, STORED_BYTES.to_vec()).into_response()
}

struct FakeS3 {
    endpoint: String,
    hits: Arc<AtomicUsize>,
    release: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeS3 {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_fake_s3() -> FakeS3 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a fake S3 endpoint");
    let address = listener.local_addr().expect("the fake S3 address");
    let (release, release_rx) = watch::channel(false);
    let hits = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().fallback(serve).with_state(FakeS3State {
        hits: Arc::clone(&hits),
        release: release_rx,
    });
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    FakeS3 {
        endpoint: format!("http://{address}"),
        hits,
        release,
        task,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rendition_returns_its_connection_before_reading_s3() {
    let env = fresh_env().await;
    seed_client(&env, "rendition-pool", KEY).await;
    let image = seed_image(&env, "Chanel", "pool-look-1", "pool-image-1").await;
    env.storage
        .store_rendition(
            runway_storage::ImageId::new(image.image_id),
            RenditionKind::Full,
            STORED_BYTES,
            1200,
            800,
            "image/jpeg",
        )
        .await
        .expect("store the Rendition");
    let sha256: String = Sha256::digest(STORED_BYTES)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    let fake_s3 = start_fake_s3().await;
    let api = Api::start(&env, &[("RUNWAY_S3_ENDPOINT", &fake_s3.endpoint)]).await;
    let client = reqwest::Client::new();

    // sqlx's default pool has ten connections. Hold ten 200 Rendition responses
    // inside the S3 read so every connection would be checked out if the
    // handler kept it.
    let mut renditions = Vec::new();
    for _ in 0..10 {
        let client = client.clone();
        let url = api.url(&format!("/v1/renditions/{sha256}"));
        renditions.push(tokio::spawn(async move {
            let response = client.get(url).send().await.expect("GET the Rendition");
            let status = response.status();
            let bytes = response.bytes().await.expect("read the Rendition");
            (status, bytes)
        }));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while fake_s3.hits.load(Ordering::SeqCst) < 10 {
        assert!(
            Instant::now() < deadline,
            "only {} Rendition reads reached S3",
            fake_s3.hits.load(Ordering::SeqCst)
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Every pool connection must be available to another request while all ten
    // Renditions wait on S3.
    let response = client
        .get(api.url("/v1/cities"))
        .bearer_auth(KEY)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .expect("GET /v1/cities while Renditions wait on S3");
    assert_eq!(response.status(), StatusCode::OK);
    response.bytes().await.expect("read the Cities");

    fake_s3.release.send(true).expect("release the S3 reads");
    for rendition in renditions {
        let (status, bytes) = rendition.await.expect("the Rendition task finishes");
        assert_eq!(status, StatusCode::OK);
        assert_eq!(bytes.as_ref(), STORED_BYTES);
    }
}

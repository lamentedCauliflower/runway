//! Streaming Rendition bytes from S3: Content-Length and bytes match the stored
//! object, an object missing from S3 still answers 500, If-None-Match never
//! reads S3, and an S3 failure after the response starts breaks the body.

mod harness;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::State;
use axum::http::{Method, StatusCode as AxumStatus};
use axum::response::{IntoResponse, Response};
use harness::{Api, TestEnv, error_code, fresh_env, seed_image};
use reqwest::StatusCode;
use reqwest::header;
use runway_storage::{ImageId, RenditionKind};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CONTENT_TYPE: &str = "image/jpeg";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn large_bytes(label: &str, len: usize) -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0];
    let mut block = 0_u32;
    while bytes.len() < len {
        bytes.extend_from_slice(label.as_bytes());
        bytes.extend_from_slice(&block.to_be_bytes());
        block += 1;
    }
    bytes.truncate(len);
    bytes
}

async fn store_rendition(
    env: &TestEnv,
    image_id: i64,
    kind: RenditionKind,
    bytes: &[u8],
) -> String {
    env.storage
        .store_rendition(ImageId::new(image_id), kind, bytes, 1200, 800, CONTENT_TYPE)
        .await
        .expect("store the Rendition");
    hex(&Sha256::digest(bytes))
}

#[derive(Clone)]
struct FakeS3State {
    gets: Arc<AtomicUsize>,
    missing: bool,
}

async fn serve(State(state): State<FakeS3State>, method: Method) -> Response {
    if method != Method::GET {
        // Startup's CreateBucket.
        return AxumStatus::OK.into_response();
    }
    state.gets.fetch_add(1, Ordering::SeqCst);
    if state.missing {
        return AxumStatus::NOT_FOUND.into_response();
    }
    (AxumStatus::OK, b"unused".to_vec()).into_response()
}

struct FakeS3 {
    endpoint: String,
    gets: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeS3 {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn start_fake_s3(missing: bool) -> FakeS3 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a fake S3 endpoint");
    let address = listener.local_addr().expect("the fake S3 address");
    let gets = Arc::new(AtomicUsize::new(0));
    let app = axum::Router::new().fallback(serve).with_state(FakeS3State {
        gets: Arc::clone(&gets),
        missing,
    });
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    FakeS3 {
        endpoint: format!("http://{address}"),
        gets,
        task,
    }
}

#[tokio::test]
async fn a_full_size_rendition_streams_its_bytes_and_content_length() {
    let env = fresh_env().await;
    let image = seed_image(&env, "Chanel", "stream-look-1", "stream-image-1").await;
    let full = large_bytes("full-size", 250 * 1024);
    let thumbnail = large_bytes("thumbnail", 20 * 1024);
    let full_sha = store_rendition(&env, image.image_id, RenditionKind::Full, &full).await;
    let thumbnail_sha =
        store_rendition(&env, image.image_id, RenditionKind::Thumbnail, &thumbnail).await;
    let api = Api::start(&env, &[]).await;
    let client = reqwest::Client::new();

    for (sha, expected, label) in [
        (&full_sha, full.as_slice(), "full"),
        (&thumbnail_sha, thumbnail.as_slice(), "thumbnail"),
    ] {
        let response = client
            .get(api.url(&format!("/v1/renditions/{sha}")))
            .send()
            .await
            .expect("GET a stored Rendition");
        assert_eq!(response.status(), StatusCode::OK, "{label}");
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_LENGTH)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.parse::<usize>().ok()),
            Some(expected.len()),
            "{label} Content-Length matches the stored object"
        );
        assert_eq!(
            response.bytes().await.expect("the streamed bytes").as_ref(),
            expected,
            "{label} bytes match the stored object"
        );
    }
}

#[tokio::test]
async fn a_missing_s3_object_while_its_row_is_visible_answers_500() {
    let env = fresh_env().await;
    let image = seed_image(&env, "Dior", "missing-look-1", "missing-image-1").await;
    let sha = store_rendition(
        &env,
        image.image_id,
        RenditionKind::Full,
        b"stored in rustfs",
    )
    .await;
    let fake_s3 = start_fake_s3(true).await;
    let api = Api::start(&env, &[("RUNWAY_S3_ENDPOINT", &fake_s3.endpoint)]).await;

    let response = reqwest::Client::new()
        .get(api.url(&format!("/v1/renditions/{sha}")))
        .send()
        .await
        .expect("GET a Rendition whose object is missing");
    assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(error_code(response).await, "internal");
    assert_eq!(fake_s3.gets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_matching_if_none_match_never_reads_s3() {
    let env = fresh_env().await;
    let image = seed_image(&env, "Prada", "not-modified-look-1", "not-modified-image-1").await;
    let sha = store_rendition(
        &env,
        image.image_id,
        RenditionKind::Full,
        b"not modified bytes",
    )
    .await;
    let fake_s3 = start_fake_s3(false).await;
    let api = Api::start(&env, &[("RUNWAY_S3_ENDPOINT", &fake_s3.endpoint)]).await;

    let response = reqwest::Client::new()
        .get(api.url(&format!("/v1/renditions/{sha}")))
        .header(header::IF_NONE_MATCH, format!("\"{sha}\""))
        .send()
        .await
        .expect("GET with a matching If-None-Match");
    assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
    assert!(response.bytes().await.expect("the 304 body").is_empty());
    assert_eq!(
        fake_s3.gets.load(Ordering::SeqCst),
        0,
        "If-None-Match answers before reading S3"
    );
}

struct RawS3 {
    endpoint: String,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for RawS3 {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Answers CreateBucket normally and sends a GetObject that promises 100 bytes
/// but closes the connection after 7, so the body fails mid-stream.
async fn start_broken_body_s3() -> RawS3 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind a fake S3 endpoint");
    let address = listener.local_addr().expect("the fake S3 address");
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut piece = [0_u8; 1024];
                while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                    let Ok(read) = stream.read(&mut piece).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    request.extend_from_slice(&piece[..read]);
                }
                let response: &[u8] = if request.starts_with(b"GET ") {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nContent-Type: image/jpeg\r\nConnection: close\r\n\r\npartial"
                } else {
                    b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                };
                let _ = stream.write_all(response).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    RawS3 {
        endpoint: format!("http://{address}"),
        task,
    }
}

#[tokio::test]
async fn an_s3_failure_after_the_200_breaks_the_response_body() {
    let env = fresh_env().await;
    let image = seed_image(&env, "Gucci", "broken-look-1", "broken-image-1").await;
    let sha = store_rendition(&env, image.image_id, RenditionKind::Full, b"a full object").await;
    let fake_s3 = start_broken_body_s3().await;
    let api = Api::start(&env, &[("RUNWAY_S3_ENDPOINT", &fake_s3.endpoint)]).await;

    let response = reqwest::Client::new()
        .get(api.url(&format!("/v1/renditions/{sha}")))
        .send()
        .await
        .expect("GET a Rendition whose S3 body breaks");
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok()),
        Some("100")
    );
    let body = response.bytes().await;
    assert!(
        body.is_err(),
        "a failed S3 body must end as a failed transfer, not a short body: {:?}",
        body.map(|bytes| bytes.len())
    );
}

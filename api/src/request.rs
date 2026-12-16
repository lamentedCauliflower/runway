//! Measures every request's CPU Time and wall time, adds them to the response's
//! `Server-Timing` header and logs them once its body ends (ADR 0014).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::header::HeaderName;
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use http_body::{Frame, SizeHint};

/// The router's name, as the request log line reports it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RouterName(pub &'static str);

/// The measuring middleware, outermost on each router's shared layers.
pub(crate) async fn measure(
    State(RouterName(router)): State<RouterName>,
    request: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let route = request
        .extensions()
        .get::<axum::extract::MatchedPath>()
        .map(|path| path.as_str().to_string())
        .unwrap_or_else(|| request.uri().path().to_string());
    let cpu_ns = Arc::new(AtomicU64::new(0));

    let future = MeasuredFuture {
        inner: Box::pin(next.run(request)),
        cpu_ns: Arc::clone(&cpu_ns),
    };
    let mut response = future.await;

    let head_cpu_ns = cpu_ns.load(Ordering::SeqCst);
    let head_wall_ns = started.elapsed().as_nanos() as u64;
    // Database Time goes beside cpu when it is measured.
    let timing = format!(
        "cpu;dur={:.3}, total;dur={:.3}",
        head_cpu_ns as f64 / 1_000_000.0,
        head_wall_ns as f64 / 1_000_000.0
    );
    response.headers_mut().insert(
        HeaderName::from_static("server-timing"),
        HeaderValue::from_str(&timing).expect("a numeric Server-Timing value"),
    );

    let (parts, body) = response.into_parts();
    let cost = RequestCost {
        router,
        method,
        route,
        status: parts.status,
        started,
        cpu_ns,
        logged: AtomicBool::new(false),
    };
    let body = Body::new(MeasuredBody {
        inner: Box::pin(body),
        cost,
    });
    Response::from_parts(parts, body)
}

#[derive(Debug)]
struct RequestCost {
    router: &'static str,
    method: Method,
    route: String,
    status: StatusCode,
    started: Instant,
    cpu_ns: Arc<AtomicU64>,
    logged: AtomicBool,
}

impl RequestCost {
    fn log(&self) {
        if self.logged.swap(true, Ordering::SeqCst) {
            return;
        }
        let wall_us = self.started.elapsed().as_micros() as u64;
        let cpu_us = self.cpu_ns.load(Ordering::SeqCst) / 1000;
        tracing::info!(
            target: "runway_api::request",
            step = "request",
            router = self.router,
            method = %self.method,
            route = %self.route,
            status = self.status.as_u16(),
            wall_us,
            cpu_us,
            // db_us and statements go beside wall_us and cpu_us when Database
            // Time is measured.
            "request"
        );
    }
}

#[derive(Debug)]
struct MeasuredFuture<F> {
    inner: Pin<Box<F>>,
    cpu_ns: Arc<AtomicU64>,
}

impl<F: Future> Future for MeasuredFuture<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let before = thread_cpu_ns();
        let output = this.inner.as_mut().poll(cx);
        let after = thread_cpu_ns();
        this.cpu_ns.fetch_add(after - before, Ordering::SeqCst);
        output
    }
}

#[derive(Debug)]
struct MeasuredBody {
    inner: Pin<Box<Body>>,
    cost: RequestCost,
}

impl http_body::Body for MeasuredBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Self::Data>, Self::Error>>> {
        let this = self.get_mut();
        let before = thread_cpu_ns();
        let output = this.inner.as_mut().poll_frame(cx);
        let after = thread_cpu_ns();
        this.cost.cpu_ns.fetch_add(after - before, Ordering::SeqCst);
        if matches!(&output, Poll::Ready(None | Some(Err(_)))) {
            this.cost.log();
        }
        output
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for MeasuredBody {
    fn drop(&mut self) {
        self.cost.log();
    }
}

/// The calling thread's CPU Time, in nanoseconds, user and system together.
fn thread_cpu_ns() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid, uniquely borrowed write destination and
    // `CLOCK_THREAD_CPUTIME_ID` is a supported clock on Linux.
    unsafe {
        libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time);
    }
    time.tv_sec as u64 * 1_000_000_000 + time.tv_nsec as u64
}

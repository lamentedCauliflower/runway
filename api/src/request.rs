//! Measures every request's CPU Time, Database Time and wall time, adds them
//! to the response's `Server-Timing` header and logs them once its body ends
//! (ADR 0014).

use std::cell::RefCell;
use std::fmt::{self, Write as _};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Instant;

use axum::body::{Body, Bytes};
use axum::extract::{MatchedPath, Request, State};
use axum::http::header::HeaderName;
use axum::http::{HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::Response;
use http_body::{Frame, SizeHint};
use tracing::field::{Field, Visit};
use tracing::{Event, Subscriber};
use tracing_subscriber::layer::{Context as LayerContext, Layer};

/// The subscriber layer that adds each `sqlx::query` event's elapsed time and
/// statement count to the request being polled.
#[derive(Debug)]
pub struct StatementLayer;

impl<S: Subscriber> Layer<S> for StatementLayer {
    fn on_event(&self, event: &Event<'_>, _ctx: LayerContext<'_, S>) {
        let mut elapsed = ElapsedSecs(None);
        event.record(&mut elapsed);
        if let Some(seconds) = elapsed.0 {
            record_statement(seconds);
        }
    }
}

#[derive(Debug)]
struct ElapsedSecs(Option<f64>);

impl Visit for ElapsedSecs {
    fn record_f64(&mut self, field: &Field, value: f64) {
        if field.name() == "elapsed_secs" {
            self.0 = Some(value);
        }
    }

    fn record_debug(&mut self, _field: &Field, _value: &dyn std::fmt::Debug) {}
}

/// The Database Time and statement count a request has accumulated so far.
#[derive(Debug, Default)]
struct DbCost {
    ns: AtomicU64,
    statements: AtomicU64,
}

impl DbCost {
    fn add(&self, elapsed_secs: f64) {
        let nanos = (elapsed_secs.max(0.0) * 1_000_000_000.0).round() as u64;
        self.ns.fetch_add(nanos, Ordering::SeqCst);
        self.statements.fetch_add(1, Ordering::SeqCst);
    }
}

thread_local! {
    static CURRENT_REQUEST: RefCell<Option<Arc<DbCost>>> = const { RefCell::new(None) };
}

fn record_statement(elapsed_secs: f64) {
    CURRENT_REQUEST.with(|current| {
        if let Some(db) = current.borrow().as_ref() {
            db.add(elapsed_secs);
        }
    });
}

struct CurrentRequest(Option<Arc<DbCost>>);

impl CurrentRequest {
    fn enter(db: &Arc<DbCost>) -> Self {
        let previous = CURRENT_REQUEST.with(|current| current.replace(Some(Arc::clone(db))));
        Self(previous)
    }
}

impl Drop for CurrentRequest {
    fn drop(&mut self) {
        let previous = self.0.take();
        CURRENT_REQUEST.with(|current| {
            current.replace(previous);
        });
    }
}

fn poll_as_current<T>(db: &Arc<DbCost>, poll: impl FnOnce() -> T) -> T {
    let _current = CurrentRequest::enter(db);
    poll()
}

/// The router's name, as the request log line reports it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RouterName(pub &'static str);

/// The route the request log line reports: the matched path's shared string,
/// or the request path for an unmatched route.
#[derive(Debug)]
enum Route {
    Matched(MatchedPath),
    Path(String),
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Route::Matched(path) => f.write_str(path.as_str()),
            Route::Path(path) => f.write_str(path),
        }
    }
}

/// A stack buffer for the `Server-Timing` header, so formatting it does not
/// allocate a `String`.
struct TimingBuffer {
    bytes: [u8; 256],
    len: usize,
}

impl Default for TimingBuffer {
    fn default() -> Self {
        Self {
            bytes: [0; 256],
            len: 0,
        }
    }
}

impl fmt::Write for TimingBuffer {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.len + value.len();
        let target = self.bytes.get_mut(self.len..end).ok_or(fmt::Error)?;
        target.copy_from_slice(value.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// The measuring middleware, outermost on each router's shared layers.
pub(crate) async fn measure(
    State(RouterName(router)): State<RouterName>,
    request: Request,
    next: Next,
) -> Response {
    let started = Instant::now();
    let method = request.method().clone();
    let route = match request.extensions().get::<MatchedPath>() {
        Some(path) => Route::Matched(path.clone()),
        None => Route::Path(request.uri().path().to_string()),
    };
    let db = Arc::new(DbCost::default());

    let mut future = MeasuredFuture {
        inner: Box::pin(next.run(request)),
        db: Arc::clone(&db),
        cpu_ns: 0,
        clock_reads: 0,
    };
    let mut response = (&mut future).await;
    let head_cpu_ns = future.cpu_ns;
    let head_clock_reads = future.clock_reads;
    drop(future);

    let head_db_ns = db.ns.load(Ordering::SeqCst);
    let head_statements = db.statements.load(Ordering::SeqCst);
    let head_wall_ns = started.elapsed().as_nanos() as u64;
    let statement_word = if head_statements == 1 {
        "statement"
    } else {
        "statements"
    };
    let mut timing = TimingBuffer::default();
    write!(
        &mut timing,
        "cpu;dur={:.3}, db;dur={:.3};desc=\"{head_statements} {statement_word}\", total;dur={:.3}",
        head_cpu_ns as f64 / 1_000_000.0,
        head_db_ns as f64 / 1_000_000.0,
        head_wall_ns as f64 / 1_000_000.0
    )
    .expect("the Server-Timing header fits its buffer");
    response.headers_mut().insert(
        HeaderName::from_static("server-timing"),
        HeaderValue::from_bytes(&timing.bytes[..timing.len])
            .expect("a numeric Server-Timing value"),
    );

    let (parts, body) = response.into_parts();
    let cost = RequestCost {
        router,
        method,
        route,
        status: parts.status,
        started,
        cpu_ns: head_cpu_ns,
        clock_reads: head_clock_reads,
        db,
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
    route: Route,
    status: StatusCode,
    started: Instant,
    cpu_ns: u64,
    clock_reads: u64,
    db: Arc<DbCost>,
    logged: AtomicBool,
}

impl RequestCost {
    fn log(&self) {
        if self.logged.swap(true, Ordering::SeqCst) {
            return;
        }
        let wall_us = self.started.elapsed().as_micros() as u64;
        let cpu_us = self.cpu_ns / 1000;
        let clock_reads = self.clock_reads;
        let db_us = self.db.ns.load(Ordering::SeqCst) / 1000;
        let statements = self.db.statements.load(Ordering::SeqCst);
        tracing::info!(
            target: "runway_api::request",
            step = "request",
            router = self.router,
            method = %self.method,
            route = %self.route,
            status = self.status.as_u16(),
            wall_us,
            cpu_us,
            clock_reads,
            db_us,
            statements,
            "request"
        );
    }
}

#[derive(Debug)]
struct MeasuredFuture<F> {
    inner: Pin<Box<F>>,
    db: Arc<DbCost>,
    cpu_ns: u64,
    clock_reads: u64,
}

impl<F: Future> Future for MeasuredFuture<F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.get_mut();
        let before = thread_cpu_ns();
        let output = poll_as_current(&this.db, || this.inner.as_mut().poll(cx));
        let after = thread_cpu_ns();
        this.cpu_ns += after - before;
        this.clock_reads += 2;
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
        let output = poll_as_current(&this.cost.db, || this.inner.as_mut().poll_frame(cx));
        let after = thread_cpu_ns();
        this.cost.cpu_ns += after - before;
        this.cost.clock_reads += 2;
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

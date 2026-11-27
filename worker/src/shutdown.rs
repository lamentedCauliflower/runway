//! Stopping the Worker: a signal stops new claims, gives the unit in flight a
//! moment to finish, and releases it if it cannot.

use std::future::Future;
use std::time::Duration;

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;
use tokio::time::timeout;

/// How long the unit in flight may take to finish once a stop is requested.
/// The whole stop, release included, must fit Docker's 10 second grace.
const GRACE: Duration = Duration::from_secs(3);

/// How long a phase waits for a lease another task holds, or a backoff to end.
pub const POLL: Duration = Duration::from_secs(1);

/// A stop requested by SIGTERM or SIGINT. Cloning one gives another handle on
/// the same request.
#[derive(Clone)]
pub struct Shutdown {
    requested: watch::Receiver<bool>,
}

/// Install the signal handlers and return the handle that watches them. The
/// handlers are installed before the Worker can log that it is ready, so a
/// later signal is never lost to the default action.
pub fn install() -> Shutdown {
    let (sender, requested) = watch::channel(false);
    tokio::spawn(async move {
        let mut sigterm = signal(SignalKind::terminate()).expect("installing the SIGTERM handler");
        let cause = tokio::select! {
            _ = sigterm.recv() => "SIGTERM",
            _ = tokio::signal::ctrl_c() => "SIGINT",
        };
        tracing::info!(step = "stop", signal = cause, "shutting down");
        let _ = sender.send(true);
    });
    Shutdown { requested }
}

impl Shutdown {
    pub fn requested(&self) -> bool {
        *self.requested.borrow()
    }

    /// Wait until a stop is requested; returns at once if one already is.
    pub async fn wait(&mut self) {
        if self.requested() {
            return;
        }
        let _ = self.requested.changed().await;
    }

    /// Run one unit of work. A stop requested while it runs gives it `GRACE`
    /// to finish; `None` means it was abandoned and must be released.
    pub async fn run<F: Future>(&mut self, unit: F) -> Option<F::Output> {
        if self.requested() {
            return None;
        }
        tokio::pin!(unit);
        tokio::select! {
            output = &mut unit => Some(output),
            _ = self.wait() => timeout(GRACE, &mut unit).await.ok(),
        }
    }

    /// Sleep for `duration`, or less if a stop is requested first.
    pub async fn pause(&mut self, duration: Duration) {
        tokio::select! {
            _ = tokio::time::sleep(duration) => {}
            _ = self.wait() => {}
        }
    }
}

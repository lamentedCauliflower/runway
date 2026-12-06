//! Stopping the Worker: a signal stops new claims, gives the unit in flight a
//! moment to finish, and releases it if it cannot.

use std::future::Future;
use std::io;
use std::time::Duration;

use tokio::signal::unix::{Signal, SignalKind, signal};
use tokio::sync::watch;
use tokio::time::timeout;

/// How long the unit in flight may take to finish once a stop is requested.
/// The whole stop, release included, must fit Docker's 10 second grace.
const GRACE: Duration = Duration::from_secs(3);

/// How long a phase waits for a lease another task holds, or a backoff to end.
pub const POLL: Duration = Duration::from_secs(1);

/// A stop requested by SIGTERM or SIGINT. Cloning one gives another handle on
/// the same request.
#[derive(Debug, Clone)]
pub struct Shutdown {
    requested: watch::Receiver<bool>,
}

/// Install the signal handlers and return the handle that watches them. The
/// SIGTERM handler is installed before this returns, so start-up fails rather
/// than running on with the default action and a later signal is not lost.
pub fn install() -> io::Result<Shutdown> {
    install_with(|| signal(SignalKind::terminate()))
}

/// `install`, with the SIGTERM handler's creation supplied, so the failure path
/// is testable.
fn install_with<F>(sigterm: F) -> io::Result<Shutdown>
where
    F: FnOnce() -> io::Result<Signal>,
{
    let mut sigterm = sigterm()?;
    let (sender, requested) = watch::channel(false);
    // Detached on purpose: it must outlive every handle that watches the
    // request, it ends with the process, and aborting it would hand the next
    // signal back to the default action.
    tokio::spawn(async move {
        let cause = tokio::select! {
            _ = sigterm.recv() => "SIGTERM",
            _ = tokio::signal::ctrl_c() => "SIGINT",
        };
        tracing::info!(step = "stop", signal = cause, "shutting down");
        let _ = sender.send(true);
    });
    Ok(Shutdown { requested })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_sigterm_install_is_an_error() {
        let err = install_with(|| Err(io::Error::other("no SIGTERM handler")))
            .expect_err("a failed install is an Err, not a panic in a detached task");
        assert_eq!(err.to_string(), "no SIGTERM handler");
    }
}

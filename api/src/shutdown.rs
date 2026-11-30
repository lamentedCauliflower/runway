//! Stopping `runway-api`: SIGTERM or SIGINT stops the server cleanly, so the
//! process exits 0.

use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;

/// A stop requested by SIGTERM or SIGINT. Cloning one gives another handle on
/// the same request.
#[derive(Clone)]
pub struct Shutdown {
    requested: watch::Receiver<bool>,
}

/// Install the signal handlers and return the handle that watches them. They
/// are installed before the server logs that it is ready, so a later signal is
/// never lost to the default action.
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
}

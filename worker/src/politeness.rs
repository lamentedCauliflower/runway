//! Politeness: one concurrency limit per Source, and a pause when it pushes
//! back (ADR 0004).

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use tokio::sync::Notify;

use crate::retry::Retry;

/// Successful requests in a row before the limit grows by one.
const SUCCESS_RUN: u32 = 20;

/// The limit halves no further than this.
const FLOOR: u32 = 1;

/// A Source's concurrency limit and its pause, shared by every request the
/// Worker makes to it: listing pages, Image Collection pages and images.
#[derive(Clone)]
pub struct Politeness {
    inner: Arc<Inner>,
}

struct Inner {
    maximum: u32,
    retry: Retry,
    state: Mutex<State>,
    changed: Notify,
}

struct State {
    limit: u32,
    in_flight: u32,
    successes: u32,
    /// Push-backs in a row, which make the pause's backoff exponential.
    pushbacks: u32,
    paused_until: Option<Instant>,
}

impl Politeness {
    pub fn new(maximum: u32, retry: Retry) -> Self {
        let maximum = maximum.max(FLOOR);
        Self {
            inner: Arc::new(Inner {
                maximum,
                retry,
                state: Mutex::new(State {
                    limit: maximum,
                    in_flight: 0,
                    successes: 0,
                    pushbacks: 0,
                    paused_until: None,
                }),
                changed: Notify::new(),
            }),
        }
    }

    /// The limit now, for a log line or a test.
    pub fn limit(&self) -> u32 {
        self.inner.state.lock().expect("the limit").limit
    }

    /// Wait for the pause to end and for a slot under the limit.
    pub async fn acquire(&self) -> Permit {
        loop {
            let notified = self.inner.changed.notified();
            let pause = {
                let mut state = self.inner.state.lock().expect("the limit");
                let now = Instant::now();
                match state.paused_until {
                    Some(until) if until > now => Some(until - now),
                    Some(_) => {
                        state.paused_until = None;
                        None
                    }
                    None => {
                        if state.in_flight < state.limit {
                            state.in_flight += 1;
                            return Permit {
                                politeness: self.clone(),
                            };
                        }
                        None
                    }
                }
            };
            match pause {
                Some(pause) => tokio::time::sleep(pause).await,
                None => notified.await,
            }
        }
    }

    /// A 429, a 5xx, a timeout or a listing page with no count: halve the
    /// limit, down to 1, and pause every request. The pause is exponential
    /// with full jitter, and never shorter than the response's `Retry-After`.
    pub fn pushed_back(&self, retry_after: Option<Duration>) {
        let (backoff, limit) = {
            let mut state = self.inner.state.lock().expect("the limit");
            state.limit = (state.limit / 2).max(FLOOR);
            state.successes = 0;
            state.pushbacks = state.pushbacks.saturating_add(1);
            let backoff = self
                .inner
                .retry
                .backoff(
                    (state.pushbacks - 1).min(i32::MAX as u32) as i32,
                    fastrand::f64(),
                )
                .max(retry_after.unwrap_or_default());
            let until = Instant::now() + backoff;
            state.paused_until = Some(state.paused_until.map_or(until, |old| old.max(until)));
            (backoff, state.limit)
        };
        tracing::info!(
            concurrency = limit,
            pause_seconds = backoff.as_secs_f64(),
            "the Source pushed back; halving the limit and pausing"
        );
        self.inner.changed.notify_waiters();
    }

    /// A successful request. A run of them grows the limit by one, up to the
    /// maximum.
    pub fn succeeded(&self) {
        let grown = {
            let mut state = self.inner.state.lock().expect("the limit");
            state.pushbacks = 0;
            state.successes = state.successes.saturating_add(1);
            if state.successes >= SUCCESS_RUN && state.limit < self.inner.maximum {
                state.limit += 1;
                state.successes = 0;
                true
            } else {
                false
            }
        };
        if grown {
            let limit = self.limit();
            tracing::info!(concurrency = limit, "the Source's limit grew");
            self.inner.changed.notify_waiters();
        }
    }
}

/// One request's hold on the limit: dropping it frees the slot.
pub struct Permit {
    politeness: Politeness,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.politeness.inner.state.lock().expect("the limit");
        state.in_flight -= 1;
        drop(state);
        self.politeness.inner.changed.notify_one();
    }
}

/// `Retry-After`: delay-seconds or an HTTP-date (RFC 9110 §10.2.3), which
/// reqwest does not parse. Anything else is ignored.
pub fn retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    let date = chrono::DateTime::parse_from_rfc2822(value).ok()?;
    let now: chrono::DateTime<chrono::Utc> = now.into();
    let wait = date.signed_duration_since(now);
    Some(Duration::from_secs(wait.num_seconds().max(0) as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn politeness(maximum: u32) -> Politeness {
        Politeness::new(
            maximum,
            Retry {
                max_attempts: 5,
                base: Duration::from_millis(10),
                cap: Duration::from_millis(20),
            },
        )
    }

    #[test]
    fn the_limit_halves_down_to_one() {
        let politeness = politeness(8);

        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 4);
        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 2);
        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 1);
        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 1, "the floor is one");
    }

    #[test]
    fn a_run_of_successes_grows_the_limit_up_to_the_maximum() {
        let politeness = politeness(3);
        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 1);

        for _ in 0..SUCCESS_RUN - 1 {
            politeness.succeeded();
        }
        assert_eq!(politeness.limit(), 1, "a short run grows nothing");
        politeness.succeeded();
        assert_eq!(politeness.limit(), 2);
        for _ in 0..SUCCESS_RUN {
            politeness.succeeded();
        }
        assert_eq!(politeness.limit(), 3);

        for _ in 0..SUCCESS_RUN * 2 {
            politeness.succeeded();
        }
        assert_eq!(politeness.limit(), 3, "the maximum is the cap");
    }

    #[test]
    fn a_pushback_after_successes_halves_from_the_grown_limit() {
        let politeness = politeness(4);
        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 2);
        for _ in 0..SUCCESS_RUN {
            politeness.succeeded();
        }
        assert_eq!(politeness.limit(), 3);
        politeness.pushed_back(None);
        assert_eq!(politeness.limit(), 1);
    }

    #[test]
    fn retry_after_reads_delay_seconds() {
        let now = SystemTime::UNIX_EPOCH;
        assert_eq!(retry_after("2", now), Some(Duration::from_secs(2)));
        assert_eq!(retry_after(" 0 ", now), Some(Duration::ZERO));
        assert_eq!(retry_after("120", now), Some(Duration::from_secs(120)));
    }

    #[test]
    fn retry_after_reads_an_http_date() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(784_111_770); // 08:49:30
        assert_eq!(
            retry_after("Sun, 06 Nov 1994 08:49:37 GMT", now),
            Some(Duration::from_secs(7))
        );
        assert_eq!(
            retry_after("Sun, 06 Nov 1994 08:49:00 GMT", now),
            Some(Duration::ZERO),
            "a date in the past waits no time, it is not ignored"
        );
    }

    #[test]
    fn retry_after_ignores_garbage() {
        let now = SystemTime::UNIX_EPOCH;
        for value in ["", "soon", "-1", "1.5", "Sun, 06 Nov 1994", "0x10"] {
            assert_eq!(retry_after(value, now), None, "{value:?} is not a wait");
        }
    }
}

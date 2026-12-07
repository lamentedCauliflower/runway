//! Bounded retries: how long a failed unit waits before its next try.

use std::num::NonZeroU32;
use std::time::Duration;

/// Exponential backoff with full jitter (research §7 on #3).
#[derive(Debug, Clone)]
pub struct Retry {
    pub max_attempts: NonZeroU32,
    pub base: Duration,
    pub cap: Duration,
}

impl Retry {
    /// `random(0, min(cap, base * 2^attempts))`, for a unit whose `attempts`-th
    /// try just failed.
    pub fn delay(&self, attempts: i32) -> Duration {
        self.backoff(attempts, fastrand::f64())
    }

    /// The same, with the jitter supplied, so the bounds are testable.
    pub fn backoff(&self, attempts: i32, jitter: f64) -> Duration {
        let ceiling = (self.base.as_secs_f64() * 2f64.powi(attempts)).min(self.cap.as_secs_f64());
        Duration::from_secs_f64(ceiling * jitter.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retry() -> Retry {
        Retry {
            max_attempts: NonZeroU32::new(5).expect("five tries"),
            base: Duration::from_secs(1),
            cap: Duration::from_secs(10),
        }
    }

    #[test]
    fn backoff_doubles_from_the_base_and_stops_at_the_cap() {
        let retry = retry();

        for (attempts, ceiling) in [(1, 2), (2, 4), (3, 8)] {
            assert_eq!(
                retry.backoff(attempts, 1.0),
                Duration::from_secs(ceiling),
                "attempt {attempts} may wait up to {ceiling}s"
            );
        }
        assert_eq!(
            retry.backoff(4, 1.0),
            Duration::from_secs(10),
            "the fourth attempt's 16s is capped at 10s"
        );
        assert_eq!(
            retry.backoff(40, 1.0),
            Duration::from_secs(10),
            "the cap holds every later attempt"
        );
    }

    #[test]
    fn backoff_is_a_jittered_fraction_of_the_ceiling() {
        let retry = retry();

        for attempts in 1..=6 {
            let ceiling = retry.backoff(attempts, 1.0);
            assert_eq!(retry.backoff(attempts, 0.0), Duration::ZERO);
            assert!(retry.backoff(attempts, 0.5) <= ceiling);
            assert!(retry.backoff(attempts, 0.999) <= ceiling);
        }
    }

    #[test]
    fn backoff_is_never_negative() {
        let retry = retry();

        assert_eq!(retry.backoff(3, -1.0), Duration::ZERO);
        assert_eq!(retry.backoff(3, -0.001), Duration::ZERO);
        assert_eq!(retry.backoff(0, 1.0), Duration::from_secs(1));
        assert_eq!(
            retry.backoff(-1, 1.0),
            Duration::from_millis(500),
            "a nonsense attempt count still gives a non-negative wait"
        );
    }
}

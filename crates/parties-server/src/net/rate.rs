//! The rate classes of requests, per connection
//! (`docs/architecture/03-protocol-v2.md` section 9, "Rate classes").
//!
//! Every request is charged to its class before the world sees it, also one
//! this version does not know ([`rate_class`]). A
//! request over the budget of its class is answered `RATE_LIMITED` with
//! `retry_after_ms` and costs the world nothing; [`RATE_LIMIT_STRIKES`]
//! such answers within [`RATE_LIMIT_STRIKE_WINDOW`] are "sustained abuse"
//! and close the connection with `RATE_LIMITED`.
//!
//! Pure: time is an argument, in microseconds of a monotonic clock.

use parties_media::TokenBucket;
use parties_proto::limits::RateClass;
use parties_proto::request::RequestKind;

use super::limits::{RATE_LIMIT_STRIKE_WINDOW, RATE_LIMIT_STRIKES};

/// The class a request is charged to. A frame whose body this version does
/// not know is refused by the world, which costs it a command, so it is
/// charged as well: to the class with the smallest budget, since nothing
/// says what the request is.
#[must_use]
pub fn rate_class(kind: Option<RequestKind>) -> RateClass {
    kind.map_or(RateClass::Search, |kind| kind.rate_class())
}

/// What to do with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    /// Within budget: hand it to the world.
    Pass,
    /// Over budget: answer `RATE_LIMITED`, try again after this many
    /// milliseconds.
    Limited {
        /// When to try again.
        retry_after_ms: u32,
    },
    /// Over budget once too often: close the connection with
    /// `RATE_LIMITED`.
    Close,
}

/// The token buckets of one connection, one per rate class, and the count
/// of its strikes.
#[derive(Debug)]
pub struct RequestRates {
    buckets: [TokenBucket; RateClass::ALL.len()],
    strikes: u32,
    window_started_us: i64,
}

impl Default for RequestRates {
    fn default() -> Self {
        Self::new()
    }
}

const fn index(class: RateClass) -> usize {
    match class {
        RateClass::Presence => 0,
        RateClass::Join => 1,
        RateClass::ChatSend => 2,
        RateClass::Pages => 3,
        RateClass::Search => 4,
        RateClass::Admin => 5,
        RateClass::KeyframeRequest => 6,
    }
}

impl RequestRates {
    /// Full buckets.
    #[must_use]
    pub fn new() -> Self {
        Self {
            buckets: RateClass::ALL.map(|class| TokenBucket::from_rate_limit(class.limit())),
            strikes: 0,
            window_started_us: 0,
        }
    }

    /// Charges one request of `class` at `now_us`.
    pub fn charge(&mut self, class: RateClass, now_us: i64) -> Charge {
        let Some(bucket) = self.buckets.get_mut(index(class)) else {
            return Charge::Pass;
        };
        if bucket.try_take(now_us) {
            return Charge::Pass;
        }
        let window = i64::try_from(RATE_LIMIT_STRIKE_WINDOW.as_micros()).unwrap_or(i64::MAX);
        if self.strikes == 0 || now_us.saturating_sub(self.window_started_us) >= window {
            self.window_started_us = now_us;
            self.strikes = 0;
        }
        self.strikes = self.strikes.saturating_add(1);
        if self.strikes >= RATE_LIMIT_STRIKES {
            return Charge::Close;
        }
        let interval = class.limit().interval();
        Charge::Limited {
            retry_after_ms: u32::try_from(interval.as_millis())
                .unwrap_or(u32::MAX)
                .max(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_nobody_knows_has_the_smallest_budget() {
        let unknown = rate_class(None).limit();
        for class in RateClass::ALL {
            let limit = class.limit();
            assert!(unknown.burst <= limit.burst, "{class:?}");
            assert!(unknown.interval() >= limit.interval(), "{class:?}");
        }
        assert_eq!(
            rate_class(Some(RequestKind::SendMessage)),
            RateClass::ChatSend
        );
    }

    #[test]
    fn a_burst_passes_then_the_class_is_limited_with_a_retry_time() {
        let mut rates = RequestRates::new();
        let burst = RateClass::Join.limit().burst;
        for _ in 0..burst {
            assert_eq!(rates.charge(RateClass::Join, 0), Charge::Pass);
        }
        assert_eq!(
            rates.charge(RateClass::Join, 0),
            Charge::Limited {
                retry_after_ms: 1000
            }
        );
        // Another class has its own bucket.
        assert_eq!(rates.charge(RateClass::Presence, 0), Charge::Pass);
        // A second later one more passes.
        assert_eq!(rates.charge(RateClass::Join, 1_000_000), Charge::Pass);
    }

    #[test]
    fn sustained_abuse_closes_and_a_quiet_window_forgives() {
        let mut rates = RequestRates::new();
        for _ in 0..RateClass::Join.limit().burst {
            rates.charge(RateClass::Join, 0);
        }
        for _ in 1..RATE_LIMIT_STRIKES {
            assert!(matches!(
                rates.charge(RateClass::Join, 1),
                Charge::Limited { .. }
            ));
        }
        assert_eq!(rates.charge(RateClass::Join, 2), Charge::Close);

        let mut rates = RequestRates::new();
        for _ in 0..RateClass::Join.limit().burst {
            rates.charge(RateClass::Join, 0);
        }
        for _ in 1..RATE_LIMIT_STRIKES {
            rates.charge(RateClass::Join, 1);
        }
        // Eleven seconds later the window starts again (and the bucket has
        // refilled, so drain it once more).
        let later = 11_000_000;
        for _ in 0..RateClass::Join.limit().burst {
            rates.charge(RateClass::Join, later);
        }
        assert!(matches!(
            rates.charge(RateClass::Join, later),
            Charge::Limited { .. }
        ));
    }
}

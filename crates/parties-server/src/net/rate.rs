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
use parties_proto::limits::{RateClass, RateLimit};
use parties_proto::request;
use parties_proto::v2::client_frame::Body;

use super::limits::{RATE_LIMIT_STRIKE_WINDOW, RATE_LIMIT_STRIKES};

/// The class a request is charged to. A frame whose body this version does
/// not know is refused by the world, which costs it a command, so it is
/// charged as well: to the class with the smallest budget, since nothing
/// says what the request is.
#[must_use]
pub fn rate_class(body: Option<&Body>) -> RateClass {
    body.map_or(RateClass::Search, request::rate_class)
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

/// The budget of every rate class: what the protocol states, unless a test
/// sets another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RateBudgets([RateLimit; RateClass::ALL.len()]);

impl Default for RateBudgets {
    fn default() -> Self {
        Self(RateClass::ALL.map(RateClass::limit))
    }
}

impl RateBudgets {
    /// The same with another budget for `class`.
    #[must_use]
    pub fn with(mut self, class: RateClass, limit: RateLimit) -> Self {
        self.0[index(class)] = limit;
        self
    }
}

/// The token buckets of one connection, one per rate class, and the count
/// of its strikes.
#[derive(Debug)]
pub struct RequestRates {
    budgets: RateBudgets,
    buckets: [TokenBucket; RateClass::ALL.len()],
    strikes: u32,
    window_started_us: i64,
}

const fn index(class: RateClass) -> usize {
    match class {
        RateClass::Presence => 0,
        RateClass::Join => 1,
        RateClass::ChatSend => 2,
        RateClass::Pages => 3,
        RateClass::HeavyPages => 4,
        RateClass::Search => 5,
        RateClass::Admin => 6,
        RateClass::KeyframeRequest => 7,
    }
}

impl RequestRates {
    /// Full buckets of the given sizes.
    #[must_use]
    pub fn new(budgets: &RateBudgets) -> Self {
        Self {
            buckets: budgets.0.map(TokenBucket::from_rate_limit),
            budgets: budgets.clone(),
            strikes: 0,
            window_started_us: 0,
        }
    }

    /// Charges one request of `class` at `now_us`.
    pub fn charge(&mut self, class: RateClass, now_us: i64) -> Charge {
        if self.buckets[index(class)].try_take(now_us) {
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
        let interval = self.budgets.0[index(class)].interval();
        Charge::Limited {
            retry_after_ms: u32::try_from(interval.as_millis())
                .unwrap_or(u32::MAX)
                .max(1),
        }
    }
}

#[cfg(test)]
mod tests {
    use parties_proto::v2;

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
            rate_class(Some(&Body::SendMessage(v2::SendMessage::default()))),
            RateClass::ChatSend
        );
    }

    #[test]
    fn a_burst_passes_then_the_class_is_limited_with_a_retry_time() {
        let limit = RateLimit::per_second(1, 3);
        let budgets = RateBudgets::default().with(RateClass::Join, limit);
        let mut rates = RequestRates::new(&budgets);
        let burst = limit.burst;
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
        let mut rates = RequestRates::new(&RateBudgets::default());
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

        let mut rates = RequestRates::new(&RateBudgets::default());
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

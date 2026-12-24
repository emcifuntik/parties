//! The rate classes of requests and their budgets
//! (`docs/architecture/03-protocol-v2.md` section 9, "Rate classes").

use core::time::Duration;

/// The budget of a rate class as a token bucket: `count` requests per
/// `period` in the long run, and at most `burst` at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RateLimit {
    /// How many requests are allowed per `period`.
    pub count: u32,
    /// The time over which `count` requests are allowed.
    pub period: Duration,
    /// How many requests may be made at once after a quiet time: the size
    /// of the bucket.
    pub burst: u32,
}

impl RateLimit {
    /// `count` requests per second with the given burst.
    #[must_use]
    pub const fn per_second(count: u32, burst: u32) -> Self {
        Self {
            count,
            period: Duration::from_secs(1),
            burst,
        }
    }

    /// The time after which one more request is allowed: `period / count`.
    #[must_use]
    pub const fn interval(&self) -> Duration {
        // `count` is never 0 in a budget of this module; a zero count would
        // mean "never", which the longest duration stands for.
        match self.period.checked_div(self.count) {
            Some(interval) => interval,
            None => Duration::MAX,
        }
    }
}

/// The rate classes of requests (03 section 9, "Rate classes"). A request
/// over budget gets the status `RATE_LIMITED` with `retry_after_ms`;
/// sustained abuse closes the connection.
///
/// Authentication is not a token bucket: see [`MAX_AUTH_ATTEMPTS`](super::MAX_AUTH_ATTEMPTS). Chat
/// sends are limited by the channel's slow mode as well.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RateClass {
    /// Presence, typing, voice state.
    Presence,
    /// Join, leave, move.
    Join,
    /// Chat send.
    ChatSend,
    /// History and member pages.
    Pages,
    /// Reads that may go through a whole table, and many pictures at once.
    HeavyPages,
    /// Search.
    Search,
    /// Administrative changes.
    Admin,
    /// Keyframe requests, per session (03 section 6.4).
    KeyframeRequest,
}

impl RateClass {
    /// Every rate class, in the order the design document lists them.
    pub const ALL: [Self; 8] = [
        Self::Presence,
        Self::Join,
        Self::ChatSend,
        Self::Pages,
        Self::HeavyPages,
        Self::Search,
        Self::Admin,
        Self::KeyframeRequest,
    ];

    /// The budget of the class.
    #[must_use]
    pub const fn limit(self) -> RateLimit {
        match self {
            Self::Presence => RATE_PRESENCE,
            Self::Join => RATE_JOIN,
            Self::ChatSend => RATE_CHAT_SEND,
            Self::Pages => RATE_PAGES,
            Self::HeavyPages => RATE_HEAVY_PAGES,
            Self::Search => RATE_SEARCH,
            Self::Admin => RATE_ADMIN,
            Self::KeyframeRequest => RATE_KEYFRAME_REQUEST,
        }
    }
}

/// Presence, typing, voice state (03 section 9).
pub const RATE_PRESENCE: RateLimit = RateLimit::per_second(20, 40);

/// Join, leave, move (03 section 9).
pub const RATE_JOIN: RateLimit = RateLimit::per_second(5, 30);

/// Chat send (03 section 9). The burst: a message, its ten files, one more.
pub const RATE_CHAT_SEND: RateLimit = RateLimit {
    count: 10,
    period: Duration::from_secs(5),
    burst: 12,
};

/// History and member pages (03 section 9).
pub const RATE_PAGES: RateLimit = RateLimit::per_second(10, 40);

/// Reads that may take the server more than about 5 ms (03 section 9).
pub const RATE_HEAVY_PAGES: RateLimit = RateLimit::per_second(2, 4);

/// So many pictures of one request are read within that time; a request for
/// more counts against [`RATE_HEAVY_PAGES`].
pub const LIGHT_PICTURE_FETCH: usize = 4;

/// Search (03 section 9), and what the server does not know: the smallest.
pub const RATE_SEARCH: RateLimit = RateLimit::per_second(2, 4);

/// Administrative changes (03 section 9).
pub const RATE_ADMIN: RateLimit = RateLimit::per_second(10, 40);

/// Keyframe requests: 4 per second per session, burst 4 (03 sections 6.4
/// and 9).
pub const RATE_KEYFRAME_REQUEST: RateLimit = RateLimit::per_second(4, 4);

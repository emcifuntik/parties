//! Asking servers how they are, without a connection: the client's side of
//! the server query (`docs/rust-rewrite/03-protocol-v2.md` section 8).
//!
//! A server answers one small UDP datagram with one signed datagram: its
//! name, and when its operator allows it how many are signed in, how many
//! it admits and whether a new identity needs a join credential. The
//! engine asks in two cases and in no other:
//!
//! - **The saved parties**, while the host says that somebody looks at
//!   them ([`QueryControl::set_watching`]). What they answered is state:
//!   [`QueryState::parties`]. Nothing is asked while nobody looks.
//! - **An address the user named**: [`Lookups::ask`], for a join dialog.
//!
//! # What an answer is worth
//!
//! An answer is trusted as far as its signature goes, and no further.
//!
//! - **A saved party** is asked with the key the client has pinned for it,
//!   and only an answer that key signed is the party's
//!   ([`Reach::Online`]). An answer signed by another key is not shown as
//!   the party's state: whoever answers at that address is not the party
//!   the user saved ([`Reach::WrongKey`]). A party without a pin (its key
//!   was accepted for one session only) is not asked at all: nothing it
//!   answered could be verified.
//! - **An address with a key** (a caller that has the whole key passes
//!   it, and the address of a saved party has its pin) is verified the
//!   same way. **An address with the hash of a key**, as a join code names
//!   it, is verified too: an answer names the key it is signed with, and
//!   counts when that key has the hash and the signature holds under it.
//! - **An address without a key** gets an answer nobody vouches for:
//!   [`ServerAnswer::verified`] is `false`, and anyone who can answer from
//!   that address could have written it. It is good for one thing, a line
//!   of text that helps the user see whether they typed the right address
//!   before they connect. Nothing is stored of it, nothing is pinned for
//!   it, and connecting asks the user about the server's key as if no
//!   answer had come.
//!
//! The name in an answer is a server's text: it is taken only when it is a
//! server name by the rules of the protocol (`parties_proto::text`, at
//! most [`QUERY_NAME_CHARS`](crate::limits::QUERY_NAME_CHARS) characters,
//! none of them invisible or changing how text around it is drawn), and
//! left out otherwise. It is never interpreted and never written to a
//! log.
//!
//! # What is sent, and where
//!
//! A query is one datagram of 512 bytes, as the protocol pads it; the
//! answer is shorter, so nobody can use a client's address to make a
//! server flood it with more than was sent. Each query has a socket of its
//! own that is connected to the address asked, so the system drops what
//! any other address sends to it, and a token chosen at random that the
//! answer has to repeat. The socket is closed when the query ends: an
//! answer that comes late, or a second time, reaches nobody. A name is
//! resolved on the blocking pool, in bounded time, and an address that
//! does not name one host (the unspecified address, a multicast or
//! broadcast address) is never asked. The addresses of a name are asked
//! in turn within the one deadline of the query, a datagram each,
//! staggered as a connect tries them
//! ([`Resolver`](crate::Resolver)); with a key, an answer it signed
//! counts from whichever of them it comes, and without one the first
//! answer with its token does.
//!
//! Everything is bounded and paced ([`limits`](crate::limits), "Server
//! query"); the times are a [`QueryPolicy`].

mod ask;
mod schedule;
mod service;

use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use parties_store::{PartyAddress, PartyId};
use thiserror::Error;
use tokio::sync::watch;
use tokio::time::Instant;

pub(crate) use self::service::QueryService;
use crate::engine::Shared;
use crate::error::NamedKey;
use crate::limits::{
    ADDRESS_STAGGER, MAX_LOOKUPS_PER_MINUTE, QUERY_ANSWER_LIFETIME, QUERY_BACKOFF_MAX,
    QUERY_PERIOD, QUERY_RESOLVE_TIMEOUT, QUERY_SILENCE_LIFETIME, QUERY_TIMEOUT,
};

/// The times of the server query. The defaults are those of
/// [`limits`](crate::limits); a test gives an engine shorter ones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryPolicy {
    /// How often a saved party that answers is asked, and the shortest
    /// time between two queries of one party.
    pub period: Duration,
    /// The longest wait between two queries of a party that does not
    /// answer.
    pub backoff_max: Duration,
    /// How long a query waits for its answer.
    pub timeout: Duration,
    /// How long the name of a host may take to resolve.
    pub resolve_timeout: Duration,
    /// How long after one address of a name was asked the next one is
    /// asked as well, while none has given an answer that counts.
    pub stagger: Duration,
    /// How long an answer is held.
    pub answer_lifetime: Duration,
    /// How long it is held that a party did not answer.
    pub silence_lifetime: Duration,
    /// How many queries one [`Lookups`] sends in
    /// [`QueryPolicy::lookup_window`].
    pub lookups: usize,
    /// The time [`QueryPolicy::lookups`] is counted over: a minute.
    pub lookup_window: Duration,
}

impl QueryPolicy {
    /// The times of [`limits`](crate::limits).
    pub const DEFAULT: Self = Self {
        period: QUERY_PERIOD,
        backoff_max: QUERY_BACKOFF_MAX,
        timeout: QUERY_TIMEOUT,
        resolve_timeout: QUERY_RESOLVE_TIMEOUT,
        stagger: ADDRESS_STAGGER,
        answer_lifetime: QUERY_ANSWER_LIFETIME,
        silence_lifetime: QUERY_SILENCE_LIFETIME,
        lookups: MAX_LOOKUPS_PER_MINUTE,
        lookup_window: Duration::from_secs(60),
    };

    /// The largest exponent of the backoff: beyond it the wait is
    /// [`QueryPolicy::backoff_max`] with any sensible numbers, and the
    /// shift cannot overflow with any.
    const MAX_SHIFT: u32 = 16;

    /// How long to wait before a party is asked again that did not answer
    /// `failures` times in a row: the period after the first, then twice
    /// as long each time, up to [`QueryPolicy::backoff_max`]. Never less
    /// than the period.
    #[must_use]
    pub fn backoff(&self, failures: u32) -> Duration {
        let factor = 1_u32 << failures.saturating_sub(1).min(Self::MAX_SHIFT);
        self.period
            .saturating_mul(factor)
            .min(self.backoff_max)
            .max(self.period)
    }
}

impl Default for QueryPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What a server tells only when its operator shows everything (the
/// privacy setting `full`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct ServerDetails {
    /// How many sessions are signed in.
    pub users: u32,
    /// How many sessions the server admits; 0 for no limit.
    pub capacity: u32,
    /// Whether a new identity needs a join credential to become a member:
    /// a join code or the join password.
    pub needs_join_credential: bool,
}

/// What a server answered to a query.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ServerAnswer {
    /// The name the server gave itself. A server's text: show it as text
    /// and never interpret it. It is a server name by the rules of the
    /// protocol, and empty when what the server sent was not one.
    pub name: String,
    /// The counts and the join requirement; `None` when the operator
    /// keeps them to the members.
    pub details: Option<ServerDetails>,
    /// From the request to the answer.
    pub round_trip: Duration,
    /// Whether the key the query was made with signed the answer. `false`
    /// only for a query without a key: then nobody vouches for anything
    /// the answer says.
    pub verified: bool,
    /// Whether the server speaks the major version of the protocol this
    /// client speaks. One that does not cannot be connected to.
    pub compatible: bool,
}

/// Why a query has no answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Error)]
pub enum QueryFailure {
    /// Nothing answered in time. A server that is not there, one whose
    /// operator switched the query off, one that holds this address to its
    /// rate, a name that does not resolve and a network that is down look
    /// the same.
    #[error("the server did not answer")]
    NoAnswer,
    /// Answers came, and none was signed by the key the query was made
    /// with: whoever answers at that address is not the party.
    #[error("the answer was not signed by the party's key")]
    WrongKey,
    /// The engine is shutting down.
    #[error("the engine is shutting down")]
    Stopped,
}

/// What is known of a saved party that the engine is not connected to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Reach {
    /// It answered, and the key pinned for it signed the answer.
    Online(ServerAnswer),
    /// It did not answer the last queries.
    Silent,
    /// Something answers at its address, with another key than the pinned
    /// one. Nothing of what it said is kept: it is not the party's state.
    WrongKey,
}

impl Reach {
    /// The answer of a party that is there.
    #[must_use]
    pub const fn answer(&self) -> Option<&ServerAnswer> {
        match self {
            Self::Online(answer) => Some(answer),
            Self::Silent | Self::WrongKey => None,
        }
    }
}

/// What the engine knows from the server query, at one moment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueryState {
    /// Whether the host says that somebody looks at the saved parties:
    /// they are asked only then.
    pub watching: bool,
    /// The saved parties that were asked, by their record. A party has no
    /// row while nothing is known of it: it was not asked yet, what was
    /// known has expired, it has no pin, or the engine has a session with
    /// it, which knows more than a query.
    pub parties: BTreeMap<PartyId, Reach>,
}

/// How many queries the engine sent, and what became of them, since it
/// started. For a diagnostics view and for tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct QueryCounters {
    /// Datagrams sent: one for each address a query asked. A query of an
    /// address sends one; one of a name sends one to each of its addresses
    /// whose turn came before the deadline, at most
    /// [`MAX_ADDRESSES_PER_NAME`](crate::limits::MAX_ADDRESSES_PER_NAME).
    pub sent: u64,
    /// Queries that were answered, with a verified answer where a key was
    /// known.
    pub answered: u64,
    /// Queries nothing answered in time, and those that were not sent
    /// because the name did not resolve.
    pub unanswered: u64,
    /// Queries whose answers another key signed.
    pub wrong_key: u64,
}

/// The handle to the server queries of an engine. Cloning it is cheap.
///
/// Nothing here waits but [`Lookups::ask`].
#[derive(Clone)]
pub struct QueryControl {
    engine: Arc<Shared>,
    state: watch::Receiver<Arc<QueryState>>,
}

impl core::fmt::Debug for QueryControl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("QueryControl").finish_non_exhaustive()
    }
}

impl QueryControl {
    pub(crate) fn new(engine: Arc<Shared>) -> Self {
        let state = engine.queries.state();
        Self { engine, state }
    }

    /// Says whether somebody looks at the saved parties: the host's list
    /// of them is on show. While somebody does, every saved party that has
    /// a pin and no session is asked how it is, each at most every
    /// [`QueryPolicy::period`]; a party that does not answer is asked less
    /// and less often. While nobody does, nothing is sent, and what was
    /// known expires.
    ///
    /// An engine that is never told assumes that nobody looks.
    pub fn set_watching(&self, watching: bool) {
        QueryService::set_watching(&self.engine, watching);
    }

    /// What is known right now.
    #[must_use]
    pub fn state(&self) -> Arc<QueryState> {
        Arc::clone(&self.state.borrow())
    }

    /// Waits for a state newer than the last one this handle returned
    /// from here.
    pub async fn changed(&mut self) -> Arc<QueryState> {
        // The engine keeps the sender alive; if it did not, the state it
        // has is the last there will be.
        let _ = self.state.changed().await;
        Arc::clone(&self.state.borrow_and_update())
    }

    /// Waits until the state satisfies `wanted` and returns it.
    pub async fn wait_for(
        &mut self,
        mut wanted: impl FnMut(&QueryState) -> bool,
    ) -> Arc<QueryState> {
        loop {
            {
                let state = self.state.borrow_and_update();
                if wanted(&state) {
                    return Arc::clone(&state);
                }
            }
            if self.state.changed().await.is_err() {
                return Arc::clone(&self.state.borrow());
            }
        }
    }

    /// How many queries were sent so far, and what became of them.
    #[must_use]
    pub fn counters(&self) -> QueryCounters {
        self.engine.queries.counters()
    }

    /// The queries of one join dialog: addresses the user typed, links
    /// they opened. Each `Lookups` has a budget of its own
    /// ([`QueryPolicy::lookups`] a minute).
    #[must_use]
    pub fn lookups(&self) -> Lookups {
        Lookups {
            engine: Arc::clone(&self.engine),
            sent: VecDeque::new(),
        }
    }
}

/// One-off queries for addresses the user named, as a join dialog makes
/// them. It sends at most [`QueryPolicy::lookups`] queries a minute,
/// whatever it is asked.
pub struct Lookups {
    engine: Arc<Shared>,
    /// When the last queries were sent: at most [`QueryPolicy::lookups`].
    sent: VecDeque<Instant>,
}

impl core::fmt::Debug for Lookups {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Lookups")
            .field("sent", &self.sent.len())
            .finish_non_exhaustive()
    }
}

/// How long a lookup waits before it may send, given when the last ones
/// were sent: nothing while fewer than `budget` were sent within `window`,
/// else until the oldest of them is that old. Entries older than the
/// window are dropped.
fn lookup_wait(
    sent: &mut VecDeque<Instant>,
    now: Instant,
    budget: usize,
    window: Duration,
) -> Duration {
    while sent
        .front()
        .is_some_and(|oldest| now.saturating_duration_since(*oldest) >= window)
    {
        sent.pop_front();
    }
    match sent.front() {
        Some(oldest) if sent.len() >= budget.max(1) => {
            window.saturating_sub(now.saturating_duration_since(*oldest))
        }
        _ => Duration::ZERO,
    }
}

impl Lookups {
    /// Asks the server at `address` how it is, once, and waits for its
    /// answer at most [`QueryPolicy::timeout`] (and
    /// [`QueryPolicy::resolve_timeout`] for its name).
    ///
    /// With `key` (a whole key the caller holds, or the hash a join code
    /// names a key by) the answer counts only when that key signed it: an
    /// answer names the key it is signed with, and with a hash that key must
    /// have the hash. When the address is that of a saved party,
    /// the party's pin is the key, whatever `key` says: the record is not
    /// overruled. Without either, the answer is unverified
    /// ([`ServerAnswer::verified`]); see the [module documentation](self)
    /// for what it may be used for.
    ///
    /// Dropping the future ends the query: its socket closes, and nothing
    /// of it is left.
    ///
    /// # Errors
    ///
    /// A [`QueryFailure`]. None of them is worth a dialog: the address
    /// does not answer, and the user may still connect to it.
    pub async fn ask(
        &mut self,
        address: PartyAddress,
        key: Option<NamedKey>,
    ) -> Result<ServerAnswer, QueryFailure> {
        let policy = self.engine.config.queries;
        // The budget first: a query over it waits its turn.
        loop {
            let now = Instant::now();
            let wait = lookup_wait(&mut self.sent, now, policy.lookups, policy.lookup_window);
            if wait.is_zero() {
                self.sent.push_back(now);
                break;
            }
            tokio::time::sleep(wait).await;
        }
        QueryService::lookup(&self.engine, address, key).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_party_that_does_not_answer_is_asked_less_and_less_often() {
        let policy = QueryPolicy::DEFAULT;
        let waits: Vec<u64> = (1..=7)
            .map(|failures| policy.backoff(failures).as_secs())
            .collect();
        assert_eq!(waits, [5, 10, 20, 40, 60, 60, 60]);
        // Never sooner than the period, and never an overflow.
        assert_eq!(policy.backoff(0), policy.period);
        assert_eq!(policy.backoff(u32::MAX), policy.backoff_max);
        let odd = QueryPolicy {
            backoff_max: Duration::from_secs(1),
            ..policy
        };
        assert_eq!(odd.backoff(3), odd.period);
    }

    #[test]
    fn a_lookup_over_its_budget_waits_until_the_oldest_is_a_minute_old() {
        let window = Duration::from_secs(60);
        let start = Instant::now();
        let mut sent = VecDeque::new();
        // Three within the budget of three: each goes at once.
        for second in 0..3 {
            let now = start + Duration::from_secs(second);
            assert_eq!(lookup_wait(&mut sent, now, 3, window), Duration::ZERO);
            sent.push_back(now);
        }
        // The fourth waits until the first is a minute old.
        let now = start + Duration::from_secs(10);
        assert_eq!(
            lookup_wait(&mut sent, now, 3, window),
            Duration::from_secs(50)
        );
        assert_eq!(sent.len(), 3, "nothing is forgotten early");
        // Then the first has left the window, and one may go.
        let now = start + Duration::from_secs(60);
        assert_eq!(lookup_wait(&mut sent, now, 3, window), Duration::ZERO);
        assert_eq!(sent.len(), 2);
        // A budget of nothing still lets one query through a window.
        let mut none = VecDeque::new();
        assert_eq!(lookup_wait(&mut none, start, 0, window), Duration::ZERO);
        none.push_back(start);
        assert_eq!(lookup_wait(&mut none, start, 0, window), window);
    }
}

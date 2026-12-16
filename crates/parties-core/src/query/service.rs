//! The part of the server query that waits: the task that asks the saved
//! parties while somebody looks at them, and the one-off lookups.
//!
//! One task per engine, started the first time the host says that somebody
//! looks. It holds the [`Schedule`], starts the queries that are due as
//! tasks of their own (so that a party that is slow to answer holds nobody
//! else up), takes their outcomes and publishes what is held. While nobody
//! looks it starts nothing; it then only lets what is held run out, and
//! sleeps until it is told otherwise once nothing is held.
//!
//! The queries of the saved parties and the lookups share
//! [`MAX_QUERIES_IN_FLIGHT`] places. Nothing here holds a lock across an
//! `await`: the schedule belongs to the task alone.

use core::time::Duration;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use parties_store::{PartyAddress, PartyId};
use parties_transport::QueryKey;
use tokio::sync::{Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::Instant;

use super::ask::ask;
use super::schedule::{Schedule, Target};
use super::{QueryCounters, QueryFailure, QueryPolicy, QueryState, Reach, ServerAnswer};
use crate::engine::Shared;
use crate::error::NamedKey;
use crate::limits::MAX_QUERIES_IN_FLIGHT;

/// The shortest period the task works with, whatever the policy says: a
/// policy of nothing must not make it spin.
const SHORTEST_PERIOD: Duration = Duration::from_millis(50);

/// What the engine's queries share.
pub(crate) struct QueryService {
    state: watch::Sender<Arc<QueryState>>,
    /// Whether somebody looks at the saved parties: the host's word.
    watching: watch::Sender<bool>,
    /// Whether the task that asks the saved parties was started.
    started: AtomicBool,
    /// The places of the queries under way.
    places: Arc<Semaphore>,
    sent: AtomicU64,
    answered: AtomicU64,
    unanswered: AtomicU64,
    wrong_key: AtomicU64,
}

/// Ends a task when it is dropped: a query nobody waits for is not made.
struct EndWithCaller<T>(JoinHandle<T>);

impl<T> Drop for EndWithCaller<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl QueryService {
    pub(crate) fn new() -> Self {
        Self {
            state: watch::Sender::new(Arc::default()),
            watching: watch::Sender::new(false),
            started: AtomicBool::new(false),
            places: Arc::new(Semaphore::new(MAX_QUERIES_IN_FLIGHT)),
            sent: AtomicU64::new(0),
            answered: AtomicU64::new(0),
            unanswered: AtomicU64::new(0),
            wrong_key: AtomicU64::new(0),
        }
    }

    pub(crate) fn state(&self) -> watch::Receiver<Arc<QueryState>> {
        self.state.subscribe()
    }

    pub(crate) fn counters(&self) -> QueryCounters {
        QueryCounters {
            sent: self.sent.load(Ordering::Relaxed),
            answered: self.answered.load(Ordering::Relaxed),
            unanswered: self.unanswered.load(Ordering::Relaxed),
            wrong_key: self.wrong_key.load(Ordering::Relaxed),
        }
    }

    /// A datagram is about to be sent: one per address a query asks.
    pub(super) fn count_sent(&self) {
        self.sent.fetch_add(1, Ordering::Relaxed);
    }

    fn count(&self, outcome: &Result<ServerAnswer, QueryFailure>) {
        let counter = match outcome {
            Ok(_) => &self.answered,
            Err(QueryFailure::NoAnswer) => &self.unanswered,
            Err(QueryFailure::WrongKey) => &self.wrong_key,
            Err(QueryFailure::Stopped) => return,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    /// The host says whether somebody looks at the saved parties.
    pub(crate) fn set_watching(shared: &Arc<Shared>, watching: bool) {
        let service = &shared.queries;
        // The task exists from the first time somebody looks. An engine
        // that is ending starts none.
        if watching && !*shared.shutdown().borrow() && !service.started.swap(true, Ordering::AcqRel)
        {
            shared.runtime.spawn(poll(Arc::clone(shared)));
        }
        service.watching.send_if_modified(|wish| {
            let changed = *wish != watching;
            *wish = watching;
            changed
        });
    }

    fn publish(&self, watching: bool, parties: BTreeMap<PartyId, Reach>) {
        self.state.send_if_modified(|state| {
            if state.watching == watching && state.parties == parties {
                return false;
            }
            *state = Arc::new(QueryState { watching, parties });
            true
        });
    }

    /// One query for an address the user named. The pin of a saved party
    /// at that address is the key the answer is verified with; `key` (a
    /// whole key, or the hash of a join code) is for an address nothing is
    /// saved for.
    pub(crate) async fn lookup(
        shared: &Arc<Shared>,
        address: PartyAddress,
        key: Option<NamedKey>,
    ) -> Result<ServerAnswer, QueryFailure> {
        if *shared.shutdown().borrow() {
            return Err(QueryFailure::Stopped);
        }
        let pinned = {
            let address = address.clone();
            shared
                .with_store(move |store, _| {
                    store
                        .party_by_address(&address)
                        .ok()
                        .flatten()
                        .and_then(|party| party.pin)
                        .map(|pin| pin.key)
                })
                .await
                .ok_or(QueryFailure::Stopped)?
        };
        let key = pinned.map(NamedKey::Key).or(key);
        // The query opens a socket, so it runs on the engine's runtime,
        // whichever runtime asks; and it ends with the caller.
        let engine = Arc::clone(shared);
        let mut query = EndWithCaller(shared.runtime.spawn(async move {
            let service = &engine.queries;
            let place = Arc::clone(&service.places)
                .acquire_owned()
                .await
                .map_err(|_| QueryFailure::Stopped)?;
            let outcome = ask(
                &engine.runtime,
                &engine.config.queries,
                &engine.config.resolver,
                &address,
                match &key {
                    None => QueryKey::Unknown,
                    Some(NamedKey::Key(key)) => QueryKey::Pinned(key),
                    Some(NamedKey::Hash(hash)) => QueryKey::Hash(hash),
                },
                place,
                service,
            )
            .await;
            service.count(&outcome);
            outcome
        }));
        (&mut query.0).await.unwrap_or(Err(QueryFailure::Stopped))
    }
}

/// What reading the list of the saved parties gave.
enum Roster {
    /// The runtime is shutting down.
    Stop,
    /// The list could not be read: who is asked stays as it was.
    Keep,
    /// The parties to ask, in the order of the list.
    List(Vec<(PartyId, Target)>),
}

/// Reads who is to be asked: every saved party that has a pin and no
/// session. A party the engine has a session with is not asked: the
/// session knows more than a query, and says so itself.
async fn read_roster(shared: &Arc<Shared>) -> Roster {
    let Some(parties) = shared.with_store(|store, _| store.parties()).await else {
        return Roster::Stop;
    };
    let parties = match parties {
        Ok(parties) => parties,
        Err(error) => {
            tracing::warn!(%error, "the saved parties could not be read for the server query");
            return Roster::Keep;
        }
    };
    let engine = shared.engine_state();
    let state = engine.borrow();
    Roster::List(
        parties
            .into_iter()
            .filter_map(|party| {
                // Without a pin nothing the party answered could be
                // verified.
                let key = party.pin?.key;
                let in_session = state
                    .sessions
                    .iter()
                    .any(|session| session.party == Some(party.id) || session.server_key == key);
                (!in_session).then_some((
                    party.id,
                    Target {
                        address: party.address,
                        key,
                    },
                ))
            })
            .collect(),
    )
}

/// What a query of a saved party came to.
type Outcome = (PartyId, u64, Result<ServerAnswer, QueryFailure>);

/// Asks the saved parties while somebody looks at them, until the engine
/// ends.
async fn poll(shared: Arc<Shared>) {
    let service = &shared.queries;
    let policy = QueryPolicy {
        period: shared.config.queries.period.max(SHORTEST_PERIOD),
        ..shared.config.queries
    };
    let mut shutdown = shared.shutdown();
    let mut watching = service.watching.subscribe();
    let mut engine = shared.engine_state();
    let mut schedule: Schedule<PartyId> = Schedule::new(policy);
    let mut running: JoinSet<Outcome> = JoinSet::new();
    // Which query each task makes, for a task that ends without saying.
    let mut tasks: HashMap<tokio::task::Id, (PartyId, u64)> = HashMap::new();
    // When the list of the saved parties was last read.
    let mut roster_read: Option<Instant> = None;
    let mut watched = false;
    loop {
        if *shutdown.borrow() {
            break;
        }
        let now = Instant::now();
        let looking = *watching.borrow_and_update();
        if looking && !watched {
            // Somebody looks again: who is due, and who there is.
            schedule.resume(now);
            roster_read = None;
        }
        watched = looking;
        schedule.sweep(now);
        // A query is due and every place is taken.
        let mut blocked = false;
        if watched {
            let stale =
                roster_read.is_none_or(|read| now.saturating_duration_since(read) >= policy.period);
            if stale {
                match read_roster(&shared).await {
                    Roster::Stop => break,
                    Roster::Keep => {}
                    Roster::List(roster) => {
                        schedule.set_roster(roster, now);
                    }
                }
                roster_read = Some(now);
            }
            loop {
                // The list was read off this task, and that took time:
                // whoever looked may have stopped looking meanwhile, and a
                // session may have ended, which puts its party on the
                // list. Nothing is asked once nobody looks; the change is
                // still unseen, so the wait below ends at once and the
                // next round takes it.
                if !*watching.borrow() {
                    break;
                }
                let Ok(place) = Arc::clone(&service.places).try_acquire_owned() else {
                    blocked = schedule.next_due().is_some_and(|due| due <= now);
                    break;
                };
                let Some(due) = schedule.take_due(now) else {
                    break;
                };
                let engine = Arc::clone(&shared);
                let (party, serial) = (due.party, due.serial);
                let task = running.spawn(async move {
                    let service = &engine.queries;
                    let outcome = ask(
                        &engine.runtime,
                        &policy,
                        &engine.config.resolver,
                        &due.target.address,
                        QueryKey::Pinned(&due.target.key),
                        place,
                        service,
                    )
                    .await;
                    service.count(&outcome);
                    (party, serial, outcome)
                });
                tasks.insert(task.id(), (party, serial));
            }
        }
        service.publish(watched, schedule.reaches());

        // What is held runs out whether or not anybody looks; the rest
        // happens only while somebody does.
        let mut wake = schedule.next_expiry();
        if watched {
            let next_roster = roster_read.map(|read| read + policy.period);
            let next_due = if blocked { None } else { schedule.next_due() };
            for at in [next_roster, next_due].into_iter().flatten() {
                wake = Some(wake.map_or(at, |earliest| earliest.min(at)));
            }
        }
        tokio::select! {
            _ = shutdown.changed() => break,
            _ = watching.changed() => {}
            // A session came or went: who is asked changes with it.
            changed = engine.changed(), if watched => {
                if changed.is_err() {
                    break;
                }
                engine.borrow_and_update();
                roster_read = None;
            }
            Some(done) = running.join_next_with_id(), if !running.is_empty() => {
                let now = Instant::now();
                match done {
                    Ok((task, (party, serial, outcome))) => {
                        tasks.remove(&task);
                        schedule.answered(party, serial, outcome, now);
                    }
                    // A query that ended without an outcome got no answer.
                    Err(error) => {
                        if let Some((party, serial)) = tasks.remove(&error.id()) {
                            schedule.answered(party, serial, Err(QueryFailure::NoAnswer), now);
                        }
                    }
                }
            }
            // A place is free again: the next round takes it.
            place = Arc::clone(&service.places).acquire_owned(), if blocked => drop(place),
            () = tokio::time::sleep_until(wake.unwrap_or(now)), if wake.is_some() => {}
        }
    }
    // The queries under way end with the task: dropping the set aborts
    // them, and their sockets close.
}

//! The thread that searches (`docs/architecture/06-server-design.md`
//! section 2).
//!
//! The world begins a search and answers it; what lies between runs here,
//! on one thread with a read-only connection to the database, so that no
//! search delays a sign-in, a message or a ban. [`SearchDesk`] belongs to
//! the world's task: it says whether a member may search now, keeps the
//! queue, and gives the finished searches back.
//!
//! | Bound | When it is reached |
//! |---|---|
//! | [`RATE_SEARCH`] per member, over all their sessions | `RATE_LIMITED` |
//! | [`MAX_SEARCHES_PER_MEMBER`] under way per member | `RATE_LIMITED` |
//! | [`SEARCH_QUEUE`] waiting | `RATE_LIMITED` |
//! | [`SEARCH_TIME`] per search | The page as far as it got, or `LIMIT_EXCEEDED` when nothing was found |

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread::JoinHandle;
use std::time::Instant;

use parties_media::TokenBucket;
use parties_perm::UserId;
use parties_proto::limits::RATE_SEARCH;
use parties_proto::v2;
use tokio::sync::{mpsc, oneshot};

use super::limits::{MAX_SEARCHES_PER_MEMBER, SEARCH_QUEUE, SEARCH_TIME};
use crate::storage::{SearchError, SearchHits, Searcher};
use crate::world::SearchTicket;

/// A search on its way to the thread and back.
pub(crate) struct Search {
    pub user: UserId,
    pub ticket: SearchTicket,
    pub reply: oneshot::Sender<Vec<v2::Response>>,
}

/// A search the thread is done with.
pub(crate) struct Searched {
    pub search: Search,
    pub found: Result<SearchHits, SearchError>,
}

/// What one member has under way, and what they may still start.
struct Member {
    rate: TokenBucket,
    /// When `rate` was last taken from, in microseconds.
    asked_us: i64,
    under_way: usize,
}

/// The limits on searches per member. A member is forgotten once their
/// budget is full again, so this holds the members of the last seconds.
#[derive(Default)]
struct Members {
    members: HashMap<UserId, Member>,
}

impl Members {
    /// Charges a member for a search. `Err` says when to try again, in
    /// milliseconds.
    fn begin(&mut self, user: UserId, now_us: i64) -> Result<(), u32> {
        let refilled = i64::try_from(RATE_SEARCH.interval().as_micros())
            .unwrap_or(i64::MAX)
            .saturating_mul(i64::from(RATE_SEARCH.burst));
        self.members.retain(|_, member| {
            member.under_way > 0 || now_us.saturating_sub(member.asked_us) < refilled
        });
        let member = self.members.entry(user).or_insert_with(|| Member {
            rate: TokenBucket::from_rate_limit(RATE_SEARCH),
            asked_us: now_us,
            under_way: 0,
        });
        if member.under_way >= MAX_SEARCHES_PER_MEMBER || !member.rate.try_take(now_us) {
            return Err(retry_after_ms());
        }
        member.asked_us = now_us;
        member.under_way += 1;
        Ok(())
    }

    fn end(&mut self, user: UserId) {
        if let Some(member) = self.members.get_mut(&user) {
            member.under_way = member.under_way.saturating_sub(1);
        }
    }
}

fn retry_after_ms() -> u32 {
    u32::try_from(RATE_SEARCH.interval().as_millis()).unwrap_or(u32::MAX)
}

struct Thread {
    queue: SyncSender<Search>,
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

/// The world's side of the thread.
pub(crate) struct SearchDesk {
    thread: Option<Thread>,
    done: mpsc::UnboundedReceiver<Searched>,
    members: Members,
}

impl SearchDesk {
    /// Starts the thread. Without a `searcher` (a database in memory) there
    /// is none, and only the limits per member are kept here.
    pub fn start(searcher: Option<Searcher>) -> std::io::Result<Self> {
        // Unbounded, but it holds no more than the queue and the members'
        // limits let in.
        let (done_tx, done) = mpsc::unbounded_channel();
        let thread = match searcher {
            None => None,
            Some(searcher) => {
                let (queue, searches) = sync_channel(SEARCH_QUEUE);
                let stop = Arc::new(AtomicBool::new(false));
                let stopped = Arc::clone(&stop);
                let handle = std::thread::Builder::new()
                    .name("parties-search".to_owned())
                    .spawn(move || run(searcher, &searches, &done_tx, &stopped))?;
                Some(Thread {
                    queue,
                    stop,
                    handle,
                })
            }
        };
        Ok(Self {
            thread,
            done,
            members: Members::default(),
        })
    }

    /// Whether searches run on the thread.
    pub const fn has_thread(&self) -> bool {
        self.thread.is_some()
    }

    /// Charges a member for a search; `Err` says when to try again, in
    /// milliseconds. Every `Ok` is followed by [`SearchDesk::end`].
    pub fn begin(&mut self, user: UserId, now_us: i64) -> Result<(), u32> {
        self.members.begin(user, now_us)
    }

    /// A search of the member is over, or never ran.
    pub fn end(&mut self, user: UserId) {
        self.members.end(user);
    }

    /// Hands a search to the thread; gives it back, with when to try again,
    /// when the queue is full.
    pub fn submit(&self, search: Search) -> Result<(), (Box<Search>, u32)> {
        let Some(thread) = &self.thread else {
            return Err((Box::new(search), retry_after_ms()));
        };
        thread.queue.try_send(search).map_err(|error| match error {
            TrySendError::Full(search) | TrySendError::Disconnected(search) => {
                (Box::new(search), retry_after_ms())
            }
        })
    }

    /// The next finished search.
    pub async fn done(&mut self) -> Option<Searched> {
        self.done.recv().await
    }
}

impl Drop for SearchDesk {
    /// Ends the thread and waits for it: the database file must have no
    /// other reader when the world gives its connection back.
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            thread.stop.store(true, Ordering::Relaxed);
            drop(thread.queue);
            if thread.handle.join().is_err() {
                tracing::error!("the search thread panicked");
            }
        }
    }
}

fn run(
    mut searcher: Searcher,
    searches: &Receiver<Search>,
    done: &mpsc::UnboundedSender<Searched>,
    stop: &Arc<AtomicBool>,
) {
    while let Ok(search) = searches.recv() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        // Whoever asked has gone: there is nobody to search for.
        let found = if search.reply.is_closed() {
            Ok(SearchHits::default())
        } else {
            let stop = Arc::clone(stop);
            let started = Instant::now();
            searcher.search(search.ticket.query(), move || {
                stop.load(Ordering::Relaxed) || started.elapsed() >= SEARCH_TIME
            })
        };
        if done.send(Searched { search, found }).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_has_a_budget_and_a_number_of_searches_under_way() {
        let mut members = Members::default();
        let (ada, bob) = (UserId(1), UserId(2));
        let refused = Err(retry_after_ms());
        for _ in 0..MAX_SEARCHES_PER_MEMBER {
            assert_eq!(members.begin(ada, 0), Ok(()));
        }
        assert_eq!(members.begin(ada, 0), refused);
        assert_eq!(members.begin(bob, 0), Ok(()));
        // The budget is there again, but nothing has ended.
        let later = 60_000_000;
        assert_eq!(members.begin(ada, later), refused);
        members.end(ada);
        assert_eq!(members.begin(ada, later), Ok(()));
        // Ended at once, a search is still charged.
        for _ in 1..RATE_SEARCH.burst {
            members.end(ada);
            assert_eq!(members.begin(ada, later), Ok(()));
        }
        members.end(ada);
        assert_eq!(members.begin(ada, later), refused);
    }

    #[test]
    fn members_who_do_not_search_are_forgotten() {
        let mut members = Members::default();
        for user in 0..1000 {
            assert_eq!(members.begin(UserId(user), 0), Ok(()));
            members.end(UserId(user));
        }
        assert_eq!(members.begin(UserId(5000), 60_000_000), Ok(()));
        assert_eq!(members.members.len(), 1);
    }
}

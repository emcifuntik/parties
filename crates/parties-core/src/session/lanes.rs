//! The requests that wait to be sent, one lane per rate class: the one
//! place where the client keeps to the rate a server allows
//! (`docs/architecture/03-protocol-v2.md` section 9, "Rate classes").
//!
//! A server answers a request over the budget of its class with
//! `RATE_LIMITED` before anything of it is carried out. Such a request is
//! not lost: it goes back into its lane, in the place it had, and is sent
//! again when the server said it may. Sending it again never does a thing
//! twice.
//!
//! The client does not know the budgets: a server of another version has
//! others. It learns them from the refusals. The first one starts a meter
//! that lets one request through per wait the server named, and saves up
//! no more than [`MAX_UNANSWERED_PER_CLASS`] while the lane is quiet; a
//! lane without a meter is only held to as many unanswered requests. So one
//! burst meets at most that many refusals, and what is sent again meets
//! hardly any: they never add up to what a server closes a connection for.
//!
//! Nothing here knows what a request is. Time is an argument.

use core::time::Duration;
use std::collections::BTreeMap;

use parties_proto::limits::RateClass;
use tokio::time::Instant;

use crate::limits::{MAX_UNANSWERED_PER_CLASS, RATE_RETRY_MAX, RATE_RETRY_MIN, RATE_RETRY_UNSAID};

/// A request with its place in its lane.
#[derive(Debug)]
pub(super) struct Entry<T> {
    /// Its place: the order the requests of the session were asked for in,
    /// but for those that went to the front.
    ticket: i64,
    /// When it was asked for.
    pub(super) asked: Instant,
    /// The server refused it before.
    refused: bool,
    pub(super) job: T,
}

/// The rate a server showed: a bucket that gains one request per `pause`.
#[derive(Clone, Copy, Debug)]
struct Meter {
    /// When the bucket is full again.
    full_at: Instant,
    /// What the server said to wait.
    said: Duration,
    /// What is waited: longer after a refusal of what was sent again.
    pause: Duration,
}

/// How many requests a bucket saves up.
const SAVED: u32 = MAX_UNANSWERED_PER_CLASS as u32;

impl Meter {
    /// When the next request may go.
    fn ready_at(&self) -> Instant {
        self.full_at
            .checked_sub(self.pause.saturating_mul(SAVED - 1))
            .unwrap_or(self.full_at)
    }

    fn take(&mut self, now: Instant) {
        self.full_at = self.full_at.max(now) + self.pause;
    }

    /// An empty bucket.
    fn empty(&mut self, now: Instant) {
        self.full_at = now + self.pause.saturating_mul(SAVED);
    }
}

/// The requests of one rate class.
#[derive(Debug)]
struct Lane<T> {
    /// By ticket.
    waiting: BTreeMap<i64, Entry<T>>,
    /// From the first refusal until the bucket is full again.
    meter: Option<Meter>,
}

/// The lanes of one connection. The caller bounds how many requests wait
/// ([`MAX_IN_FLIGHT_REQUESTS`](crate::limits::MAX_IN_FLIGHT_REQUESTS),
/// [`MAX_QUEUED_BULK_REQUESTS`](crate::limits::MAX_QUEUED_BULK_REQUESTS)).
#[derive(Debug)]
pub(super) struct Lanes<T> {
    lanes: [Lane<T>; RateClass::ALL.len()],
    last_ticket: i64,
    /// The place of the last request that went to the front.
    front_ticket: i64,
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

impl<T> Lanes<T> {
    pub(super) fn new() -> Self {
        Self {
            lanes: RateClass::ALL.map(|_| Lane {
                waiting: BTreeMap::new(),
                meter: None,
            }),
            last_ticket: 0,
            front_ticket: 0,
        }
    }

    /// Queues a request behind the ones of its class.
    pub(super) fn add(&mut self, class: RateClass, now: Instant, job: T) {
        self.last_ticket += 1;
        self.insert(class, self.last_ticket, now, job);
    }

    /// Queues a request before the ones of its class.
    pub(super) fn add_first(&mut self, class: RateClass, now: Instant, job: T) {
        self.front_ticket -= 1;
        self.insert(class, self.front_ticket, now, job);
    }

    fn insert(&mut self, class: RateClass, ticket: i64, now: Instant, job: T) {
        let entry = Entry {
            ticket,
            asked: now,
            refused: false,
            job,
        };
        self.lanes[index(class)].waiting.insert(ticket, entry);
    }

    /// The server refused `entry` for its rate, and says to wait
    /// `retry_after` (zero when it does not say): the lane is held back.
    /// With [`Lanes::put_back`] the request is sent again.
    pub(super) fn refused(
        &mut self,
        class: RateClass,
        entry: &Entry<T>,
        retry_after: Duration,
        now: Instant,
    ) {
        let said = if retry_after.is_zero() {
            RATE_RETRY_UNSAID
        } else {
            retry_after.clamp(RATE_RETRY_MIN, RATE_RETRY_MAX)
        };
        let lane = &mut self.lanes[index(class)];
        let before = lane.meter.map_or(Duration::ZERO, |meter| meter.pause);
        let pause = if entry.refused {
            // Somebody else uses the budget up, or it is not one of time.
            before.saturating_mul(2).min(RATE_RETRY_MAX)
        } else {
            before
        };
        let mut meter = Meter {
            full_at: now,
            said,
            pause: pause.max(said),
        };
        meter.empty(now);
        lane.meter = Some(meter);
    }

    /// A refused request goes back to the place it had.
    pub(super) fn put_back(&mut self, class: RateClass, mut entry: Entry<T>) {
        entry.refused = true;
        self.lanes[index(class)].waiting.insert(entry.ticket, entry);
    }

    /// The server carried a request of the class out, or refused it for
    /// another reason: the rate is what it said.
    pub(super) fn passed(&mut self, class: RateClass, now: Instant) {
        if let Some(meter) = &mut self.lanes[index(class)].meter
            && meter.pause > meter.said
        {
            meter.pause = meter.said;
            meter.empty(now);
        }
    }

    /// The next request of the class that may go now: the oldest one
    /// `may_go` says yes to, which is asked in the order of the lane.
    pub(super) fn next(
        &mut self,
        class: RateClass,
        now: Instant,
        mut may_go: impl FnMut(&T) -> bool,
    ) -> Option<Entry<T>> {
        let lane = &mut self.lanes[index(class)];
        if lane.meter.is_some_and(|meter| now >= meter.full_at) {
            lane.meter = None;
        }
        if lane.meter.is_some_and(|meter| now < meter.ready_at()) {
            return None;
        }
        let ticket = lane
            .waiting
            .iter()
            .find_map(|(ticket, entry)| may_go(&entry.job).then_some(*ticket))?;
        if let Some(meter) = &mut lane.meter {
            meter.take(now);
        }
        lane.waiting.remove(&ticket)
    }

    /// Whether a request of the class that is asked for now would wait for
    /// the server's rate.
    pub(super) fn held(&self, class: RateClass, now: Instant) -> bool {
        let lane = &self.lanes[index(class)];
        !lane.waiting.is_empty() || lane.meter.is_some_and(|meter| now < meter.ready_at())
    }

    /// What the lane of a class waits between two requests, while the
    /// server holds it to a rate.
    pub(super) fn pause(&self, class: RateClass) -> Option<Duration> {
        self.lanes[index(class)].meter.map(|meter| meter.pause)
    }

    /// The first request that waits and `wanted` holds for.
    pub(super) fn find_mut(&mut self, wanted: impl Fn(&T) -> bool) -> Option<&mut T> {
        self.lanes
            .iter_mut()
            .flat_map(|lane| lane.waiting.values_mut())
            .map(|entry| &mut entry.job)
            .find(|job| wanted(job))
    }

    /// Takes the first request out that `wanted` holds for.
    pub(super) fn take(&mut self, wanted: impl Fn(&Entry<T>) -> bool) -> Option<Entry<T>> {
        self.lanes.iter_mut().find_map(|lane| {
            let ticket = lane
                .waiting
                .values()
                .find_map(|entry| wanted(entry).then_some(entry.ticket))?;
            lane.waiting.remove(&ticket)
        })
    }

    /// Every request that waits.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Entry<T>> {
        self.lanes.iter().flat_map(|lane| lane.waiting.values())
    }

    /// When the next request that waits for the server's rate may go.
    /// `None` when none does: what waits for an answer or a stream goes
    /// when that comes.
    pub(super) fn due(&self, now: Instant) -> Option<Instant> {
        self.lanes
            .iter()
            .filter(|lane| !lane.waiting.is_empty())
            .filter_map(|lane| lane.meter.map(|meter| meter.ready_at()))
            .filter(|at| *at > now)
            .min()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const JOIN: RateClass = RateClass::Join;
    const SECOND: Duration = Duration::from_secs(1);

    /// A server that lets `burst` requests of a class through at once and
    /// one more per `every`.
    struct Server {
        every: Duration,
        burst: f64,
        tokens: f64,
        at: Instant,
        strikes: Vec<Instant>,
        carried_out: Vec<u32>,
    }

    impl Server {
        fn new(every: Duration, burst: f64, now: Instant) -> Self {
            Self {
                every,
                burst,
                tokens: burst,
                at: now,
                strikes: Vec::new(),
                carried_out: Vec::new(),
            }
        }

        fn answer(&mut self, lanes: &mut Lanes<u32>, entry: Entry<u32>, now: Instant) {
            let gained = (now - self.at).as_secs_f64() / self.every.as_secs_f64();
            self.tokens = (self.tokens + gained).min(self.burst);
            self.at = now;
            if self.tokens >= 1.0 {
                self.tokens -= 1.0;
                self.carried_out.push(entry.job);
                lanes.passed(JOIN, now);
            } else {
                self.strikes.push(now);
                lanes.refused(JOIN, &entry, self.every, now);
                lanes.put_back(JOIN, entry);
            }
        }

        /// The most refusals within ten seconds.
        fn worst(&self) -> usize {
            let after = |from: &Instant| {
                let ten = *from..*from + 10 * SECOND;
                self.strikes.iter().filter(|at| ten.contains(at)).count()
            };
            self.strikes.iter().map(after).max().unwrap_or(0)
        }
    }

    /// Sends what may go every 10 ms for `time`, an answer 40 ms after.
    fn run(lanes: &mut Lanes<u32>, server: &mut Server, now: &mut Instant, time: Duration) {
        let end = *now + time;
        let mut on_the_way: Vec<(Instant, Entry<u32>)> = Vec::new();
        while *now < end || !on_the_way.is_empty() {
            while on_the_way.first().is_some_and(|(at, _)| at <= now) {
                let (_, entry) = on_the_way.remove(0);
                server.answer(lanes, entry, *now);
            }
            while on_the_way.len() < MAX_UNANSWERED_PER_CLASS
                && let Some(entry) = lanes.next(JOIN, *now, |_| true)
            {
                on_the_way.push((*now + Duration::from_millis(40), entry));
            }
            *now += Duration::from_millis(10);
        }
    }

    #[test]
    fn every_request_is_carried_out_once_at_the_rate_of_the_server() {
        let start = Instant::now();
        let mut now = start;
        let mut lanes = Lanes::new();
        let mut server = Server::new(SECOND, 5.0, now);
        for job in 0..30 {
            lanes.add(JOIN, now, job);
        }
        run(&mut lanes, &mut server, &mut now, 28 * SECOND);
        assert_eq!(lanes.iter().count(), 0, "carried out in time");
        let mut done = server.carried_out.clone();
        done.sort_unstable();
        assert_eq!(done, (0..30).collect::<Vec<_>>(), "each of them once");
        assert!(server.strikes.len() < MAX_UNANSWERED_PER_CLASS);
    }

    #[test]
    fn a_session_that_never_stops_asking_stays_far_from_the_strikes() {
        // Asked for more than twice as fast as the server allows, in bursts
        // with quiet times between them, for two minutes.
        let mut now = Instant::now();
        let mut lanes = Lanes::new();
        let every = Duration::from_millis(200);
        let mut server = Server::new(every, 2.0, now);
        for round in 0..24 {
            for job in 0..40 {
                lanes.add(JOIN, now, round * 100 + job);
            }
            run(&mut lanes, &mut server, &mut now, 5 * SECOND);
        }
        // A server closes a connection after 50 within ten seconds.
        assert!(server.worst() <= 20, "{}", server.worst());
    }

    #[test]
    fn a_server_that_never_agrees_is_asked_less_and_less() {
        let mut now = Instant::now();
        let mut lanes = Lanes::new();
        let mut server = Server::new(Duration::from_millis(100), 0.5, now);
        for job in 0..40 {
            lanes.add(JOIN, now, job);
        }
        run(&mut lanes, &mut server, &mut now, 120 * SECOND);
        assert!(server.carried_out.is_empty());
        assert!(server.worst() <= 20, "{}", server.worst());
        assert_eq!(lanes.iter().count(), 40, "none is lost");
    }

    #[test]
    fn a_refused_request_keeps_its_place() {
        let now = Instant::now();
        let mut lanes = Lanes::new();
        for job in 0..3 {
            lanes.add(JOIN, now, job);
        }
        let first = lanes.next(JOIN, now, |_| true).expect("the first");
        assert_eq!(first.job, 0);
        lanes.refused(JOIN, &first, SECOND, now);
        lanes.put_back(JOIN, first);
        assert!(lanes.next(JOIN, now, |_| true).is_none());
        assert!(lanes.held(JOIN, now));
        assert!(!lanes.held(RateClass::Presence, now), "only its own class");
        assert_eq!(lanes.due(now), Some(now + SECOND));

        let later = now + SECOND;
        let again = lanes.next(JOIN, later, |_| true).expect("it may go");
        assert_eq!(again.job, 0);
        assert_eq!(again.asked, now, "it is as old as it is");
        assert!(lanes.next(JOIN, later, |_| true).is_none(), "one at a time");
    }

    #[test]
    fn what_goes_to_the_front_keeps_that_place_too() {
        let now = Instant::now();
        let mut lanes = Lanes::new();
        lanes.add(JOIN, now, 1);
        lanes.add_first(JOIN, now, 0);
        lanes.add(JOIN, now, 2);
        let first = lanes.next(JOIN, now, |_| true).expect("the first");
        assert_eq!(first.job, 0);
        lanes.refused(JOIN, &first, SECOND, now);
        lanes.put_back(JOIN, first);
        let order: Vec<u32> = lanes.iter().map(|entry| entry.job).collect();
        assert_eq!(order, [0, 1, 2]);
    }

    #[test]
    fn a_wait_the_server_does_not_name_is_a_second_and_none_is_endless() {
        let now = Instant::now();
        for (said, waited) in [
            (Duration::ZERO, RATE_RETRY_UNSAID),
            (Duration::from_millis(1), RATE_RETRY_MIN),
            (Duration::from_secs(4_000_000), RATE_RETRY_MAX),
        ] {
            let mut lanes = Lanes::new();
            lanes.add(JOIN, now, 0);
            let entry = lanes.next(JOIN, now, |_| true).expect("it may go");
            lanes.refused(JOIN, &entry, said, now);
            lanes.put_back(JOIN, entry);
            assert_eq!(lanes.due(now), Some(now + waited));
        }
    }

    #[test]
    fn what_may_not_go_yet_lets_the_others_pass() {
        let now = Instant::now();
        let mut lanes = Lanes::new();
        for job in 0..3 {
            lanes.add(JOIN, now, job);
        }
        let entry = lanes.next(JOIN, now, |job| *job != 0).expect("the second");
        assert_eq!(entry.job, 1);
        assert_eq!(lanes.due(now), None, "nothing waits for the rate");
        assert!(lanes.take(|entry| entry.job == 2).is_some());
        assert_eq!(lanes.iter().map(|entry| entry.job).collect::<Vec<_>>(), [0]);
    }
}

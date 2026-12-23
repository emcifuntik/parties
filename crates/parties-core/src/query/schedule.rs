//! When each saved party is asked, and what is held of its answers.
//!
//! Pure: the time is an argument, nothing is sent from here. The service
//! asks it who is due, tells it what came of each query, and publishes
//! what it holds.
//!
//! - A party is asked at most once every [`QueryPolicy::period`], whatever
//!   happens around it.
//! - A party that does not answer is asked after a period, then after
//!   twice as long each time, up to [`QueryPolicy::backoff_max`].
//! - One query a party is under way at a time, and what a query brings
//!   counts only for the entry it was made for: an answer for a party that
//!   was removed, or whose address or pin changed meanwhile, is dropped.
//! - An answer is held for [`QueryPolicy::answer_lifetime`]. A query or
//!   two that got no answer do not take it away before that: datagrams
//!   are lost. After it, a party that is still silent is known as silent,
//!   and one that is not asked any more is not known at all.

use std::collections::BTreeMap;

use parties_identity::PublicKey;
use parties_store::PartyAddress;
use tokio::time::Instant;

use super::{QueryFailure, QueryPolicy, Reach, ServerAnswer};
use crate::limits::MAX_POLLED_PARTIES;

/// Whom a query of a saved party goes to, and the key that has to sign
/// the answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    pub address: PartyAddress,
    pub key: PublicKey,
}

/// What is held of a party, and until when.
struct Held {
    reach: Reach,
    expires: Instant,
}

struct Entry {
    target: Target,
    /// When the party is asked next.
    due: Instant,
    /// When it was last asked.
    asked: Option<Instant>,
    /// How many queries in a row got no answer of the party.
    failures: u32,
    /// The number of the query that is under way.
    in_flight: Option<u64>,
    held: Option<Held>,
}

impl Entry {
    const fn new(target: Target, now: Instant) -> Self {
        Self {
            target,
            due: now,
            asked: None,
            failures: 0,
            in_flight: None,
            held: None,
        }
    }
}

/// A query the service is to send.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Due<K> {
    pub party: K,
    pub target: Target,
    /// The number [`Schedule::answered`] is told the outcome with.
    pub serial: u64,
}

/// The saved parties that are asked, each with its next time and what it
/// last said. `K` is what a party is known by: the id of its record.
pub(crate) struct Schedule<K> {
    policy: QueryPolicy,
    entries: BTreeMap<K, Entry>,
    last_serial: u64,
}

impl<K: Copy + Ord> Schedule<K> {
    pub(crate) const fn new(policy: QueryPolicy) -> Self {
        Self {
            policy,
            entries: BTreeMap::new(),
            last_serial: 0,
        }
    }

    /// Sets the parties that are asked from now on: at most
    /// [`MAX_POLLED_PARTIES`], the first of `roster`. A party that stays,
    /// with the address and the pin it had, keeps its times and what is
    /// held of it; a new one, and one whose address or pin changed, starts
    /// over and is due at once. Returns whether what is held changed.
    pub(crate) fn set_roster(
        &mut self,
        roster: impl IntoIterator<Item = (K, Target)>,
        now: Instant,
    ) -> bool {
        let mut before = core::mem::take(&mut self.entries);
        let mut changed = false;
        for (party, target) in roster.into_iter().take(MAX_POLLED_PARTIES) {
            let entry = match before.remove(&party) {
                Some(entry) if entry.target == target => entry,
                Some(entry) => {
                    changed |= entry.held.is_some();
                    Entry::new(target, now)
                }
                None => Entry::new(target, now),
            };
            self.entries.insert(party, entry);
        }
        // What is left is not asked any more: nothing is held of it.
        changed | before.values().any(|entry| entry.held.is_some())
    }

    /// Somebody looks again: every party is due now, but none sooner than
    /// a period after it was last asked. A party that was asked less and
    /// less often is not kept waiting while the user looks at it.
    pub(crate) fn resume(&mut self, now: Instant) {
        let period = self.policy.period;
        for entry in self.entries.values_mut() {
            let earliest = entry.asked.map_or(now, |asked| (asked + period).max(now));
            entry.due = entry.due.min(earliest);
        }
    }

    /// The party that has been due the longest and has no query under way,
    /// which is under way from now on.
    pub(crate) fn take_due(&mut self, now: Instant) -> Option<Due<K>> {
        let (party, entry) = self
            .entries
            .iter_mut()
            .filter(|(_, entry)| entry.in_flight.is_none() && entry.due <= now)
            .min_by_key(|(party, entry)| (entry.due, **party))?;
        self.last_serial = self.last_serial.wrapping_add(1);
        entry.in_flight = Some(self.last_serial);
        entry.asked = Some(now);
        Some(Due {
            party: *party,
            target: entry.target.clone(),
            serial: self.last_serial,
        })
    }

    /// What came of query `serial` of `party`. Returns whether what is
    /// held changed. An outcome for an entry that is gone, or that is not
    /// waiting for this query, changes nothing.
    pub(crate) fn answered(
        &mut self,
        party: K,
        serial: u64,
        outcome: Result<ServerAnswer, QueryFailure>,
        now: Instant,
    ) -> bool {
        let policy = self.policy;
        let Some(entry) = self.entries.get_mut(&party) else {
            return false;
        };
        if entry.in_flight != Some(serial) {
            return false;
        }
        entry.in_flight = None;
        let asked = entry.asked.unwrap_or(now);
        let reach = match outcome {
            Ok(answer) => {
                entry.failures = 0;
                entry.due = (asked + policy.period).max(now);
                Reach::Online(answer)
            }
            // The engine is ending: nothing was learned.
            Err(QueryFailure::Stopped) => {
                entry.due = now + policy.period;
                return false;
            }
            Err(failure) => {
                entry.failures = entry.failures.saturating_add(1);
                entry.due = now + policy.backoff(entry.failures);
                if failure == QueryFailure::WrongKey {
                    Reach::WrongKey
                } else {
                    // An answer that is still good outlives a query that
                    // got none: a datagram may have been lost.
                    if entry.held.as_ref().is_some_and(|held| {
                        matches!(held.reach, Reach::Online(_)) && held.expires > now
                    }) {
                        return false;
                    }
                    Reach::Silent
                }
            }
        };
        let lifetime = match reach {
            Reach::Online(_) => policy.answer_lifetime,
            Reach::Silent | Reach::WrongKey => policy.silence_lifetime,
        };
        let changed = entry.held.as_ref().map(|held| &held.reach) != Some(&reach);
        entry.held = Some(Held {
            reach,
            expires: now + lifetime,
        });
        changed
    }

    /// Lets go of what has expired. Returns whether what is held changed.
    pub(crate) fn sweep(&mut self, now: Instant) -> bool {
        let silence = self.policy.silence_lifetime;
        let mut changed = false;
        for entry in self.entries.values_mut() {
            let Some(held) = &entry.held else {
                continue;
            };
            if held.expires > now {
                continue;
            }
            changed = true;
            // An answer ran out while the party was silent: it is silent.
            // Otherwise nothing is known any more.
            entry.held =
                (matches!(held.reach, Reach::Online(_)) && entry.failures > 0).then(|| Held {
                    reach: Reach::Silent,
                    expires: now + silence,
                });
        }
        changed
    }

    /// When the next party is due that has no query under way.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter(|entry| entry.in_flight.is_none())
            .map(|entry| entry.due)
            .min()
    }

    /// When the next thing that is held runs out.
    pub(crate) fn next_expiry(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter_map(|entry| entry.held.as_ref())
            .map(|held| held.expires)
            .min()
    }

    /// What is held, by party.
    pub(crate) fn reaches(&self) -> BTreeMap<K, Reach> {
        self.entries
            .iter()
            .filter_map(|(party, entry)| Some((*party, entry.held.as_ref()?.reach.clone())))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use parties_identity::{Host, SigningKey};

    use super::*;

    /// What a party is known by in these tests.
    const fn party(id: u32) -> u32 {
        id
    }

    fn target(port: u16, seed: u8) -> Target {
        Target {
            address: PartyAddress::new(Host::parse("party.example.org").expect("a host"), port)
                .expect("a port"),
            key: SigningKey::from_seed(&[seed; 32]).public_key(),
        }
    }

    fn answer(users: u32) -> ServerAnswer {
        ServerAnswer {
            name: "Night Shift".to_owned(),
            details: Some(super::super::ServerDetails {
                users,
                capacity: 32,
                needs_join_credential: false,
            }),
            round_trip: Duration::from_millis(20),
            verified: true,
            compatible: true,
        }
    }

    const fn secs(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    fn schedule() -> (Schedule<u32>, Instant) {
        let start = Instant::now();
        let mut schedule = Schedule::new(QueryPolicy::DEFAULT);
        schedule.set_roster([(party(1), target(7800, 1))], start);
        (schedule, start)
    }

    #[test]
    fn a_party_that_answers_is_asked_once_a_period() {
        let (mut schedule, start) = schedule();
        let due = schedule
            .take_due(start)
            .expect("a new party is due at once");
        assert_eq!(due.party, party(1));
        // One query at a time.
        assert!(schedule.take_due(start + secs(100)).is_none());
        assert_eq!(schedule.next_due(), None);

        assert!(schedule.answered(party(1), due.serial, Ok(answer(3)), start + secs(1)));
        assert_eq!(
            schedule.reaches().get(&party(1)),
            Some(&Reach::Online(answer(3)))
        );
        // A period after it was asked, not after it answered.
        assert_eq!(schedule.next_due(), Some(start + secs(5)));
        assert!(schedule.take_due(start + secs(4)).is_none());
        let again = schedule.take_due(start + secs(5)).expect("due");
        // The same answer again is no news.
        assert!(!schedule.answered(party(1), again.serial, Ok(answer(3)), start + secs(5)));
        let third = schedule.take_due(start + secs(10)).expect("due");
        assert!(schedule.answered(party(1), third.serial, Ok(answer(4)), start + secs(10)));
    }

    #[test]
    fn a_silent_party_is_asked_less_often_and_is_silent_once_its_answer_ran_out() {
        let (mut schedule, start) = schedule();
        let first = schedule.take_due(start).expect("due");
        schedule.answered(party(1), first.serial, Ok(answer(3)), start);

        // The server stops. A query that gets no answer does not take the
        // answer away while it is good.
        let lost = schedule.take_due(start + secs(5)).expect("due");
        assert!(!schedule.answered(
            party(1),
            lost.serial,
            Err(QueryFailure::NoAnswer),
            start + secs(7)
        ));
        assert!(matches!(
            schedule.reaches().get(&party(1)),
            Some(Reach::Online(_))
        ));
        // The next one a period later, the one after it two periods later.
        assert_eq!(schedule.next_due(), Some(start + secs(12)));
        let second = schedule.take_due(start + secs(12)).expect("due");
        assert!(!schedule.answered(
            party(1),
            second.serial,
            Err(QueryFailure::NoAnswer),
            start + secs(14)
        ));
        assert_eq!(schedule.next_due(), Some(start + secs(24)));

        // The answer runs out fifteen seconds after it came.
        assert_eq!(schedule.next_expiry(), Some(start + secs(15)));
        assert!(!schedule.sweep(start + secs(14)));
        assert!(schedule.sweep(start + secs(15)));
        assert_eq!(schedule.reaches().get(&party(1)), Some(&Reach::Silent));

        // It stays silent while it is asked, less and less often, and
        // never later than the longest wait.
        let mut now = start + secs(24);
        let mut waits = Vec::new();
        for _ in 0..5 {
            let due = schedule.take_due(now).expect("due");
            schedule.answered(party(1), due.serial, Err(QueryFailure::NoAnswer), now);
            let next = schedule.next_due().expect("asked again");
            waits.push((next - now).as_secs());
            assert!(!schedule.sweep(next), "silence is renewed by every query");
            now = next;
        }
        assert_eq!(waits, [20, 40, 60, 60, 60]);

        // It answers again: the waits start over.
        let due = schedule.take_due(now).expect("due");
        assert!(schedule.answered(party(1), due.serial, Ok(answer(1)), now));
        assert_eq!(schedule.next_due(), Some(now + secs(5)));
    }

    #[test]
    fn an_answer_of_another_key_is_not_the_partys_and_takes_its_answer_away() {
        let (mut schedule, start) = schedule();
        let first = schedule.take_due(start).expect("due");
        schedule.answered(party(1), first.serial, Ok(answer(3)), start);
        let forged = schedule.take_due(start + secs(5)).expect("due");
        assert!(schedule.answered(
            party(1),
            forged.serial,
            Err(QueryFailure::WrongKey),
            start + secs(7)
        ));
        let reaches = schedule.reaches();
        assert_eq!(reaches.get(&party(1)), Some(&Reach::WrongKey));
        assert!(reaches[&party(1)].answer().is_none());
    }

    #[test]
    fn what_is_held_runs_out_when_nobody_asks_any_more() {
        let (mut schedule, start) = schedule();
        let first = schedule.take_due(start).expect("due");
        schedule.answered(party(1), first.serial, Ok(answer(3)), start);
        // Nobody looks: nothing is taken, and the answer runs out.
        assert!(schedule.sweep(start + secs(15)));
        assert!(schedule.reaches().is_empty());
        assert_eq!(schedule.next_expiry(), None);

        // The same for silence.
        let due = schedule.take_due(start + secs(20)).expect("due");
        schedule.answered(
            party(1),
            due.serial,
            Err(QueryFailure::NoAnswer),
            start + secs(22),
        );
        assert_eq!(schedule.reaches().get(&party(1)), Some(&Reach::Silent));
        assert!(!schedule.sweep(start + secs(96)));
        assert!(schedule.sweep(start + secs(97)));
        assert!(schedule.reaches().is_empty());
    }

    /// A party that did not answer four queries, and when it was last
    /// asked: it waits 40 s for the next.
    fn backed_off() -> (Schedule<u32>, Instant) {
        let (mut schedule, start) = schedule();
        let mut now = start;
        for _ in 0..4 {
            let due = schedule.take_due(now).expect("due");
            schedule.answered(party(1), due.serial, Err(QueryFailure::NoAnswer), now);
            now = schedule.next_due().expect("asked again");
        }
        (schedule, now - secs(40))
    }

    #[test]
    fn looking_again_asks_at_once_but_never_more_often_than_once_a_period() {
        let (mut schedule, asked) = backed_off();
        assert_eq!(schedule.next_due(), Some(asked + secs(40)));
        // The user looks again two seconds after the last query: the party
        // is due once a period has passed since, not at once.
        schedule.resume(asked + secs(2));
        assert_eq!(schedule.next_due(), Some(asked + secs(5)));
        // Looking again and again changes nothing.
        schedule.resume(asked + secs(3));
        assert_eq!(schedule.next_due(), Some(asked + secs(5)));
        assert!(schedule.take_due(asked + secs(4)).is_none());

        // Long after the last query: at once.
        let (mut late, asked) = backed_off();
        late.resume(asked + secs(30));
        assert_eq!(late.next_due(), Some(asked + secs(30)));

        // A party that is due sooner than that stays due then.
        let (mut fresh, start) = schedule_of_two();
        fresh.resume(start + secs(1));
        assert_eq!(fresh.next_due(), Some(start));
    }

    fn schedule_of_two() -> (Schedule<u32>, Instant) {
        let start = Instant::now();
        let mut schedule = Schedule::new(QueryPolicy::DEFAULT);
        schedule.set_roster(
            [(party(1), target(7800, 1)), (party(2), target(7801, 2))],
            start,
        );
        (schedule, start)
    }

    #[test]
    fn the_party_that_waited_longest_is_asked_first() {
        let (mut schedule, start) = schedule_of_two();
        let first = schedule.take_due(start).expect("due");
        let second = schedule.take_due(start).expect("due");
        assert_eq!((first.party, second.party), (party(1), party(2)));
        assert!(schedule.take_due(start).is_none());
        schedule.answered(party(2), second.serial, Ok(answer(1)), start + secs(1));
        schedule.answered(party(1), first.serial, Ok(answer(1)), start + secs(2));
        // Both were asked at the same moment, so both are due at the same
        // moment whichever answered first: the lower id breaks the tie.
        assert_eq!(
            schedule.take_due(start + secs(9)).map(|due| due.party),
            Some(party(1))
        );
        assert_eq!(
            schedule.take_due(start + secs(9)).map(|due| due.party),
            Some(party(2))
        );
        assert!(schedule.take_due(start + secs(9)).is_none());
    }

    #[test]
    fn an_outcome_for_a_party_that_changed_or_left_is_dropped() {
        let (mut schedule, start) = schedule_of_two();
        let first = schedule.take_due(start).expect("due");
        let second = schedule.take_due(start).expect("due");
        schedule.answered(party(2), second.serial, Ok(answer(2)), start);

        // The first party moves to another address and the second leaves
        // the list while the query of the first is under way.
        assert!(schedule.set_roster([(party(1), target(7900, 1))], start + secs(1)));
        assert!(
            schedule.reaches().is_empty(),
            "nothing is held of a party that left"
        );
        assert!(!schedule.answered(party(1), first.serial, Ok(answer(9)), start + secs(1)));
        assert!(!schedule.answered(party(2), second.serial, Ok(answer(9)), start + secs(1)));
        assert!(schedule.reaches().is_empty());
        // The party at its new address is due at once, with a new number.
        let moved = schedule.take_due(start + secs(1)).expect("due");
        assert_ne!(moved.serial, first.serial);
        assert_eq!(moved.target, target(7900, 1));
        // The same outcome twice counts once.
        assert!(schedule.answered(party(1), moved.serial, Ok(answer(1)), start + secs(2)));
        assert!(!schedule.answered(party(1), moved.serial, Ok(answer(7)), start + secs(2)));
        assert_eq!(
            schedule.reaches().get(&party(1)),
            Some(&Reach::Online(answer(1)))
        );
        // A roster that keeps the party keeps what is held of it.
        assert!(!schedule.set_roster([(party(1), target(7900, 1))], start + secs(3)));
        assert_eq!(schedule.reaches().len(), 1);
    }

    #[test]
    fn no_more_parties_are_asked_than_the_bound() {
        let start = Instant::now();
        let mut schedule = Schedule::new(QueryPolicy::DEFAULT);
        let many = (1..=u32::try_from(MAX_POLLED_PARTIES).expect("small") + 10)
            .map(|id| (party(id), target(7800, 1)));
        schedule.set_roster(many, start);
        let mut taken = 0;
        while schedule.take_due(start).is_some() {
            taken += 1;
        }
        assert_eq!(taken, MAX_POLLED_PARTIES);
    }
}

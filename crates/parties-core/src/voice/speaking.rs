//! Who is speaking, for the indicator next to a member in a voice room.
//!
//! A member speaks while audible voice datagrams of theirs arrive; the
//! user speaks while their own leave. Told as it happens, an indicator
//! would flicker with every pause between two words and with every packet
//! the network delays. So a row turns on with the first audible packet,
//! turns off only after [`SPEAKING_RELEASE`] without one (the C++ client
//! held it for 200 ms, `AppCore::update_speaking_state`), and does not
//! change more often than every [`SPEAKING_MIN_INTERVAL`].
//!
//! Time is an argument: [`Speaking::tick`] is called at an interval
//! ([`SPEAKING_TICK`](crate::limits::SPEAKING_TICK)) and reports what
//! changed, which bounds the rate of changes by construction.

use core::time::Duration;
use std::collections::BTreeMap;

use crate::limits::{MAX_SPEAKING_ROWS, SPEAKING_MIN_INTERVAL, SPEAKING_RELEASE};

#[derive(Clone, Copy, Debug)]
struct Row {
    speaking: bool,
    /// When the last audible packet came or went.
    last_heard: Duration,
    /// When `speaking` last changed.
    changed_at: Option<Duration>,
}

/// The speaking state of the sessions in a voice room, by session id.
#[derive(Clone, Debug, Default)]
pub(crate) struct Speaking {
    /// At most [`MAX_SPEAKING_ROWS`].
    rows: BTreeMap<u64, Row>,
}

impl Speaking {
    /// An audible voice packet of a session arrived, or one of the user's
    /// own left. A session beyond [`MAX_SPEAKING_ROWS`] is not followed:
    /// it never shows as speaking.
    pub(crate) fn heard(&mut self, session_id: u64, now: Duration) {
        if let Some(row) = self.rows.get_mut(&session_id) {
            row.last_heard = now;
        } else if self.rows.len() < MAX_SPEAKING_ROWS {
            self.rows.insert(
                session_id,
                Row {
                    speaking: false,
                    last_heard: now,
                    changed_at: None,
                },
            );
        }
    }

    /// Whether anything is being followed: without it there is nothing to
    /// tick for.
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// Brings every row up to `now` and calls `changed` with each session
    /// that started or stopped speaking.
    pub(crate) fn tick(&mut self, now: Duration, mut changed: impl FnMut(u64, bool)) {
        self.rows.retain(|&session_id, row| {
            let silent_for = now.saturating_sub(row.last_heard);
            let wanted = silent_for < SPEAKING_RELEASE;
            let settled = row
                .changed_at
                .is_none_or(|at| now.saturating_sub(at) >= SPEAKING_MIN_INTERVAL);
            if wanted != row.speaking && settled {
                row.speaking = wanted;
                row.changed_at = Some(now);
                changed(session_id, wanted);
            }
            // A row that is off stays for the minimum interval, so that it
            // cannot come back as a new row and turn on sooner than that.
            row.speaking
                || wanted
                || row
                    .changed_at
                    .is_some_and(|at| now.saturating_sub(at) < SPEAKING_MIN_INTERVAL)
        });
    }

    /// Stops following the sessions `keep` does not hold for: they left
    /// the room. One that was speaking is reported as having stopped.
    pub(crate) fn retain(
        &mut self,
        mut keep: impl FnMut(u64) -> bool,
        mut changed: impl FnMut(u64, bool),
    ) {
        self.rows.retain(|&session_id, row| {
            if keep(session_id) {
                return true;
            }
            if row.speaking {
                changed(session_id, false);
            }
            false
        });
    }

    /// Stops following everyone: the room was left, or the connection is
    /// gone.
    pub(crate) fn clear(&mut self, changed: impl FnMut(u64, bool)) {
        self.retain(|_| false, changed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// Ticks at `now` and returns what changed.
    fn tick(speaking: &mut Speaking, now: u64) -> Vec<(u64, bool)> {
        let mut changes = Vec::new();
        speaking.tick(ms(now), |session, on| changes.push((session, on)));
        changes
    }

    #[test]
    fn the_first_packet_turns_a_row_on_and_silence_turns_it_off() {
        let mut speaking = Speaking::default();
        assert!(tick(&mut speaking, 0).is_empty());
        speaking.heard(7, ms(10));
        assert_eq!(tick(&mut speaking, 50), [(7, true)]);
        // Nothing more arrives. The row holds for the release time.
        assert!(tick(&mut speaking, 100).is_empty());
        assert!(tick(&mut speaking, 250).is_empty());
        assert_eq!(tick(&mut speaking, 260), [(7, false)]);
        assert!(tick(&mut speaking, 300).is_empty());
        assert!(!speaking.is_empty());
        // The row is gone once it has been off for the minimum interval.
        assert!(tick(&mut speaking, 400).is_empty());
        assert!(speaking.is_empty());
    }

    #[test]
    fn pauses_shorter_than_the_release_do_not_flicker() {
        let mut speaking = Speaking::default();
        let mut changes = Vec::new();
        // A packet every 20 ms, with gaps of 200 ms between the words.
        let mut now = 0;
        for _word in 0..5 {
            for _packet in 0..10 {
                speaking.heard(7, ms(now));
                now += 20;
                changes.extend(tick(&mut speaking, now));
            }
            for _ in 0..4 {
                now += 50;
                changes.extend(tick(&mut speaking, now));
            }
        }
        assert_eq!(changes, [(7, true)]);
    }

    #[test]
    fn a_row_does_not_change_more_often_than_the_minimum_interval() {
        let mut speaking = Speaking::default();
        speaking.heard(7, ms(0));
        assert_eq!(tick(&mut speaking, 0), [(7, true)]);
        assert_eq!(tick(&mut speaking, 250), [(7, false)]);
        // Heard again right away: the row stays off until it has been off
        // for the minimum interval.
        speaking.heard(7, ms(260));
        assert!(tick(&mut speaking, 270).is_empty());
        assert!(tick(&mut speaking, 340).is_empty());
        assert_eq!(tick(&mut speaking, 350), [(7, true)]);

        // Counted over a long run of the worst input: the changes of a row
        // stay under one per interval.
        let mut changes = 1;
        let mut now = 350;
        while now < 10_350 {
            now += 10;
            // Audible for one tick in thirty.
            if now % 300 == 0 {
                speaking.heard(7, ms(now));
            }
            changes += tick(&mut speaking, now).len() as u64;
        }
        let limit = 10_000 / SPEAKING_MIN_INTERVAL.as_millis() as u64;
        assert!(changes <= limit, "{changes} changes");
    }

    #[test]
    fn rows_are_followed_apart() {
        let mut speaking = Speaking::default();
        speaking.heard(1, ms(0));
        speaking.heard(2, ms(100));
        assert_eq!(tick(&mut speaking, 100), [(1, true), (2, true)]);
        assert_eq!(tick(&mut speaking, 260), [(1, false)]);
        assert_eq!(tick(&mut speaking, 360), [(2, false)]);
    }

    #[test]
    fn leaving_the_room_turns_a_row_off_at_once() {
        let mut speaking = Speaking::default();
        speaking.heard(1, ms(0));
        speaking.heard(2, ms(0));
        speaking.heard(3, ms(0));
        tick(&mut speaking, 0);
        let mut changes = Vec::new();
        speaking.retain(
            |session| session != 2,
            |session, on| changes.push((session, on)),
        );
        assert_eq!(changes, [(2, false)]);
        changes.clear();
        speaking.clear(|session, on| changes.push((session, on)));
        assert_eq!(changes, [(1, false), (3, false)]);
        assert!(speaking.is_empty());
        // A row that was never on leaves without a word.
        speaking.heard(4, ms(1_000));
        speaking.clear(|session, on| changes.push((session, on)));
        assert_eq!(changes.len(), 2);
    }

    #[test]
    fn the_rows_are_bounded() {
        let mut speaking = Speaking::default();
        for session in 0..(MAX_SPEAKING_ROWS as u64 + 50) {
            speaking.heard(session, ms(0));
        }
        assert_eq!(tick(&mut speaking, 0).len(), MAX_SPEAKING_ROWS);
    }
}

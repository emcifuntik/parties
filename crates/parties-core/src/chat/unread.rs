//! Unread markers (`docs/rust-rewrite/03-protocol-v2.md` section 5.6,
//! "Unread markers").
//!
//! `Ready` carries a marker for every channel; after it a client keeps the
//! markers current by counting. The arithmetic is here, as functions of a
//! marker and what happened, and so is the queue that holds `AckRead` back
//! while the user scrolls. Nothing here does I/O; time is an argument.
//!
//! | What happened | The marker |
//! |---|---|
//! | A message was posted | The newest message moves. A message of someone else that mentions the member counts as a mention |
//! | The member read up to a message | The marker moves forward, never back and never past the newest message. The mentions up to it no longer count |
//! | A message was deleted | A mention it carried no longer counts; when it was the newest message, the newest is the one before it, if the client knows which that is |
//! | The server refused an `AckRead` | The marker is back where the server has it |

use core::time::Duration;
use std::collections::BTreeMap;

use parties_proto::v2::ReadState;
use tokio::time::Instant;

/// A message was posted in the channel of `marker`. Returns whether the
/// marker changed.
pub(crate) fn posted(
    marker: &mut ReadState,
    message_id: u64,
    by_me: bool,
    mentions_me: bool,
) -> bool {
    if message_id <= marker.last_message_id {
        return false;
    }
    marker.last_message_id = message_id;
    if !by_me && mentions_me {
        marker.mention_count = marker.mention_count.saturating_add(1);
    }
    true
}

/// What a client knows about the mentions on the two sides of a marker
/// that moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mentions {
    /// How many messages the marker passes that are known to mention the
    /// member.
    pub passed: u32,
    /// How many messages behind the new marker mention the member, when
    /// the client holds every one of them.
    pub left: Option<u32>,
}

/// The member read the channel up to `upto`. The marker moves forward,
/// never back, and stops at the newest message. Returns whether it
/// changed.
pub(crate) fn read(marker: &mut ReadState, upto: u64, mentions: Mentions) -> bool {
    let target = upto.min(marker.last_message_id);
    if target <= marker.last_read_id {
        return false;
    }
    marker.last_read_id = target;
    marker.mention_count = if target >= marker.last_message_id {
        0
    } else {
        mentions
            .left
            .unwrap_or_else(|| marker.mention_count.saturating_sub(mentions.passed))
    };
    true
}

/// A message was deleted. `mentioned` says that the client held it and it
/// mentioned the member; `newest` is the newest message the channel has
/// now (0 for none), when the client knows. Returns whether the marker
/// changed.
pub(crate) fn deleted(
    marker: &mut ReadState,
    message_id: u64,
    mentioned: bool,
    newest: Option<u64>,
) -> bool {
    let before = *marker;
    if mentioned && message_id > marker.last_read_id {
        marker.mention_count = marker.mention_count.saturating_sub(1);
    }
    if message_id == marker.last_message_id
        && let Some(newest) = newest.filter(|newest| *newest < message_id)
    {
        marker.last_message_id = newest;
        if marker.last_message_id <= marker.last_read_id {
            marker.mention_count = 0;
        }
    }
    *marker != before
}

/// The server refused to move a marker: the row is back where the server
/// has it. `confirmed` is the marker as the server last confirmed it; what
/// arrived since stays counted.
pub(crate) fn refused(marker: &mut ReadState, confirmed: &ReadState) -> bool {
    let before = *marker;
    marker.last_read_id = confirmed.last_read_id;
    marker.mention_count = marker.mention_count.max(confirmed.mention_count);
    *marker != before
}

/// One marker the server has not confirmed yet.
#[derive(Clone, Copy, Debug)]
struct Ack {
    /// The message the member read up to.
    target: u64,
    /// When `AckRead` is sent; `None` while one is under way.
    due: Option<Instant>,
    /// The target of the `AckRead` that is under way.
    in_flight: Option<u64>,
    /// The marker as the server last confirmed it.
    confirmed: ReadState,
}

/// Holds `AckRead` back while the user scrolls: a marker that moves many
/// times within `delay` is one request, with the last position.
#[derive(Clone, Debug)]
pub(crate) struct AckQueue {
    /// By channel.
    rows: BTreeMap<u64, Ack>,
    delay: Duration,
    limit: usize,
}

impl AckQueue {
    /// A queue that sends a marker `delay` after it first moved, and holds
    /// markers of at most `limit` channels.
    pub(crate) fn new(delay: Duration, limit: usize) -> Self {
        Self {
            rows: BTreeMap::new(),
            delay,
            limit: limit.max(1),
        }
    }

    /// The member read `channel_id` up to `target`; `confirmed` is the
    /// marker before the move.
    ///
    /// Returns a target to send at once, without the queue: the queue
    /// holds as many channels as it may, and this one is not among them.
    pub(crate) fn mark(
        &mut self,
        channel_id: u64,
        target: u64,
        confirmed: &ReadState,
        now: Instant,
    ) -> Option<u64> {
        if let Some(ack) = self.rows.get_mut(&channel_id) {
            ack.target = ack.target.max(target);
            if ack.due.is_none() && ack.in_flight.is_none() {
                ack.due = Some(now + self.delay);
            }
            return None;
        }
        if self.rows.len() >= self.limit {
            return Some(target);
        }
        self.rows.insert(
            channel_id,
            Ack {
                target,
                due: Some(now + self.delay),
                in_flight: None,
                confirmed: *confirmed,
            },
        );
        None
    }

    /// When the next `AckRead` is due.
    pub(crate) fn next_due(&self) -> Option<Instant> {
        self.rows.values().filter_map(|ack| ack.due).min()
    }

    /// The markers to send now, as (channel, message). Each counts as
    /// under way until [`AckQueue::answered`].
    pub(crate) fn take_due(&mut self, now: Instant) -> Vec<(u64, u64)> {
        let mut due = Vec::new();
        for (channel_id, ack) in &mut self.rows {
            if ack.due.is_some_and(|at| at <= now) {
                ack.due = None;
                ack.in_flight = Some(ack.target);
                due.push((*channel_id, ack.target));
            }
        }
        due
    }

    /// The server answered the `AckRead` of a channel. After a refusal the
    /// marker the server last confirmed is returned, to put the row back.
    pub(crate) fn answered(
        &mut self,
        channel_id: u64,
        ok: bool,
        now: Instant,
    ) -> Option<ReadState> {
        let ack = self.rows.get_mut(&channel_id)?;
        let sent = ack.in_flight.take()?;
        if !ok {
            return self.rows.remove(&channel_id).map(|ack| ack.confirmed);
        }
        if ack.target > sent {
            // The marker moved on while the request was under way.
            ack.confirmed.last_read_id = sent;
            ack.due = Some(now + self.delay);
        } else {
            self.rows.remove(&channel_id);
        }
        None
    }

    /// The `AckRead` of a channel failed on the way, without an answer of
    /// the server: it is sent again after the delay.
    pub(crate) fn retry(&mut self, channel_id: u64, now: Instant) {
        if let Some(ack) = self.rows.get_mut(&channel_id) {
            ack.in_flight = None;
            ack.due = Some(now + self.delay);
        }
    }

    /// The connection is gone: what was under way is sent again on the
    /// next one. Nothing is due while there is no connection.
    pub(crate) fn disconnected(&mut self) {
        for ack in self.rows.values_mut() {
            ack.in_flight = None;
            ack.due = None;
        }
    }

    /// The markers the server has not confirmed, as (channel, message): a
    /// new snapshot does not know them.
    pub(crate) fn unconfirmed(&self) -> Vec<(u64, u64)> {
        self.rows
            .iter()
            .map(|(channel_id, ack)| (*channel_id, ack.target))
            .collect()
    }

    /// A new connection: the marker of `channel_id` is `confirmed` on the
    /// server, and the member's own is sent again at once.
    pub(crate) fn rebase(&mut self, channel_id: u64, confirmed: &ReadState, now: Instant) {
        if let Some(ack) = self.rows.get_mut(&channel_id) {
            if ack.target <= confirmed.last_read_id {
                self.rows.remove(&channel_id);
            } else {
                ack.confirmed = *confirmed;
                ack.in_flight = None;
                ack.due = Some(now);
            }
        }
    }

    /// Forgets the marker of a channel that is gone.
    pub(crate) fn forget(&mut self, channel_id: u64) {
        self.rows.remove(&channel_id);
    }

    /// How many channels have a marker the server has not confirmed.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DELAY: Duration = Duration::from_millis(500);

    fn marker(read: u64, newest: u64, mentions: u32) -> ReadState {
        ReadState {
            channel_id: 51,
            last_read_id: read,
            last_message_id: newest,
            mention_count: mentions,
        }
    }

    #[test]
    fn a_new_message_moves_the_newest_and_counts_a_mention() {
        let mut row = marker(10, 10, 0);
        assert!(posted(&mut row, 11, false, false));
        assert_eq!(row, marker(10, 11, 0));
        assert!(posted(&mut row, 12, false, true));
        assert_eq!(row, marker(10, 12, 1));
        // The member's own message mentions nobody they need to hear of.
        assert!(posted(&mut row, 13, true, true));
        assert_eq!(row, marker(10, 13, 1));
        // An old message again changes nothing.
        assert!(!posted(&mut row, 12, false, true));
        assert_eq!(row, marker(10, 13, 1));
        // The counter does not wrap.
        let mut full = marker(0, 1, u32::MAX);
        posted(&mut full, 2, false, true);
        assert_eq!(full.mention_count, u32::MAX);
    }

    #[test]
    fn reading_moves_the_marker_forward_only() {
        let mut row = marker(10, 20, 3);
        // Back, and where it is: nothing.
        assert!(!read(&mut row, 5, Mentions::default()));
        assert!(!read(&mut row, 10, Mentions::default()));
        // Forward, with one known mention passed.
        let passed = Mentions {
            passed: 1,
            left: None,
        };
        assert!(read(&mut row, 15, passed));
        assert_eq!(row, marker(15, 20, 2));
        // Forward, with everything behind the marker known.
        let known = Mentions {
            passed: 0,
            left: Some(1),
        };
        assert!(read(&mut row, 18, known));
        assert_eq!(row, marker(18, 20, 1));
        // Past the newest message: the marker stops there, and nothing is
        // left to mention.
        assert!(read(&mut row, 999, Mentions::default()));
        assert_eq!(row, marker(20, 20, 0));
        // More passed than counted does not go below zero.
        let mut odd = marker(1, 9, 1);
        read(
            &mut odd,
            5,
            Mentions {
                passed: 4,
                left: None,
            },
        );
        assert_eq!(odd.mention_count, 0);
    }

    #[test]
    fn a_deleted_message_no_longer_counts() {
        // An unread mention goes.
        let mut row = marker(10, 20, 2);
        assert!(deleted(&mut row, 15, true, None));
        assert_eq!(row, marker(10, 20, 1));
        // A mention that was read already was not counted.
        assert!(!deleted(&mut row, 8, true, None));
        // The newest message goes and the one before it is known.
        assert!(deleted(&mut row, 20, false, Some(19)));
        assert_eq!(row, marker(10, 19, 1));
        // The newest goes and nothing is known: the marker points at a
        // message that is gone until the next one.
        assert!(!deleted(&mut row, 19, false, None));
        // The channel is empty now.
        assert!(deleted(&mut row, 19, false, Some(0)));
        assert_eq!(row, marker(10, 0, 0));
    }

    #[test]
    fn a_refused_marker_goes_back() {
        let confirmed = marker(10, 20, 2);
        let mut row = marker(20, 22, 0);
        assert!(refused(&mut row, &confirmed));
        // The newest message stays where the events put it.
        assert_eq!(row, marker(10, 22, 2));
    }

    #[test]
    fn scrolling_is_one_request() {
        let start = Instant::now();
        let mut queue = AckQueue::new(DELAY, 4);
        let confirmed = marker(10, 20, 0);
        assert_eq!(queue.mark(51, 12, &confirmed, start), None);
        assert_eq!(queue.next_due(), Some(start + DELAY));
        // The marker moves on within the delay: the deadline stays.
        let later = start + Duration::from_millis(200);
        assert_eq!(queue.mark(51, 17, &confirmed, later), None);
        assert_eq!(queue.mark(51, 15, &confirmed, later), None);
        assert_eq!(queue.next_due(), Some(start + DELAY));
        assert!(queue.take_due(later).is_empty());
        // One request, with the last position.
        assert_eq!(queue.take_due(start + DELAY), [(51, 17)]);
        assert_eq!(queue.next_due(), None);
        assert_eq!(queue.answered(51, true, start + DELAY), None);
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn a_marker_that_moves_while_its_request_is_under_way_is_sent_again() {
        let start = Instant::now();
        let mut queue = AckQueue::new(DELAY, 4);
        queue.mark(51, 12, &marker(10, 20, 0), start);
        assert_eq!(queue.take_due(start + DELAY), [(51, 12)]);
        // Under way: a new position waits for the answer.
        queue.mark(51, 18, &marker(12, 20, 0), start + DELAY);
        assert_eq!(queue.next_due(), None);
        let answered = start + DELAY * 2;
        assert_eq!(queue.answered(51, true, answered), None);
        assert_eq!(queue.next_due(), Some(answered + DELAY));
        assert_eq!(queue.take_due(answered + DELAY), [(51, 18)]);
        // A refusal gives back what the server last confirmed: the first
        // request.
        let back = queue.answered(51, false, answered + DELAY).unwrap();
        assert_eq!(back.last_read_id, 12);
        assert_eq!(queue.len(), 0);
        // An answer nobody waits for.
        assert_eq!(queue.answered(51, false, answered), None);

        // A request that failed on the way is sent again.
        queue.mark(52, 4, &marker(1, 9, 0), start);
        assert_eq!(queue.take_due(start + DELAY), [(52, 4)]);
        queue.retry(52, start + DELAY);
        assert_eq!(queue.take_due(start + DELAY * 2), [(52, 4)]);
    }

    #[test]
    fn a_lost_connection_sends_the_markers_again() {
        let start = Instant::now();
        let mut queue = AckQueue::new(DELAY, 4);
        queue.mark(51, 12, &marker(10, 20, 0), start);
        queue.mark(52, 7, &marker(1, 9, 0), start);
        assert_eq!(queue.take_due(start + DELAY).len(), 2);
        queue.disconnected();
        assert_eq!(queue.next_due(), None);
        assert_eq!(queue.unconfirmed(), [(51, 12), (52, 7)]);
        // The new snapshot has one of them already.
        let again = start + Duration::from_secs(9);
        queue.rebase(51, &marker(10, 30, 1), again);
        queue.rebase(52, &marker(7, 9, 0), again);
        assert_eq!(queue.take_due(again), [(51, 12)]);
        assert_eq!(queue.len(), 1);
        queue.forget(51);
        assert_eq!(queue.len(), 0);
    }

    #[test]
    fn a_full_queue_sends_at_once() {
        let start = Instant::now();
        let mut queue = AckQueue::new(DELAY, 2);
        let confirmed = marker(0, 9, 0);
        assert_eq!(queue.mark(1, 5, &confirmed, start), None);
        assert_eq!(queue.mark(2, 5, &confirmed, start), None);
        assert_eq!(queue.mark(3, 5, &confirmed, start), Some(5));
        // A channel that is in the queue moves in it.
        assert_eq!(queue.mark(2, 6, &confirmed, start), None);
        assert_eq!(queue.len(), 2);
    }
}

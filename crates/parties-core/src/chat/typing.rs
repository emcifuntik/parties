//! Who is typing (`docs/rust-rewrite/03-protocol-v2.md` section 5.6,
//! "Typing").
//!
//! `TypingStarted` shows a member as typing for ten seconds, or until a
//! message of that member arrives. The other direction: `Typing` is sent
//! when the user types, and again every five seconds while they keep
//! typing; sending the message ends it. Both are pure: time is an
//! argument.

use core::time::Duration;

use tokio::time::Instant;

/// The members who are typing in one channel.
#[derive(Clone, Debug)]
pub(crate) struct Typists {
    /// A member and when their row ends, in the order they started.
    rows: Vec<(u64, Instant)>,
    expiry: Duration,
    limit: usize,
}

impl Typists {
    /// Rows that last `expiry`, at most `limit` of them.
    pub(crate) fn new(expiry: Duration, limit: usize) -> Self {
        Self {
            rows: Vec::new(),
            expiry,
            limit: limit.max(1),
        }
    }

    /// A member is typing. Returns whether the list of members changed: a
    /// member who is listed already only stays longer. When the list is
    /// full, the member who started first makes room.
    pub(crate) fn started(&mut self, user_id: u64, now: Instant) -> bool {
        let until = now + self.expiry;
        if let Some(row) = self.rows.iter_mut().find(|row| row.0 == user_id) {
            row.1 = until;
            return false;
        }
        if self.rows.len() >= self.limit {
            self.rows.remove(0);
        }
        self.rows.push((user_id, until));
        true
    }

    /// A message of a member arrived: they are not typing any more.
    /// Returns whether the list changed.
    pub(crate) fn stopped(&mut self, user_id: u64) -> bool {
        let before = self.rows.len();
        self.rows.retain(|row| row.0 != user_id);
        self.rows.len() != before
    }

    /// Ends the rows whose time is over. Returns whether the list changed.
    pub(crate) fn expire(&mut self, now: Instant) -> bool {
        let before = self.rows.len();
        self.rows.retain(|row| row.1 > now);
        self.rows.len() != before
    }

    /// Nobody is typing in a chat the session is not connected to.
    /// Returns whether the list changed.
    pub(crate) fn clear(&mut self) -> bool {
        let any = !self.rows.is_empty();
        self.rows.clear();
        any
    }

    /// When the next row ends.
    pub(crate) fn next_expiry(&self) -> Option<Instant> {
        self.rows.iter().map(|row| row.1).min()
    }

    /// The members, in the order they started.
    pub(crate) fn users(&self) -> Vec<u64> {
        self.rows.iter().map(|row| row.0).collect()
    }
}

/// When the user's own typing is told to the server.
#[derive(Clone, Copy, Debug)]
pub(crate) struct TypingNotice {
    last: Option<Instant>,
    interval: Duration,
}

impl TypingNotice {
    /// Notices at most every `interval`.
    pub(crate) const fn new(interval: Duration) -> Self {
        Self {
            last: None,
            interval,
        }
    }

    /// The user typed. Returns whether `Typing` is sent now; it then
    /// counts as sent.
    pub(crate) fn typed(&mut self, now: Instant) -> bool {
        if self
            .last
            .is_some_and(|last| now.saturating_duration_since(last) < self.interval)
        {
            return false;
        }
        self.last = Some(now);
        true
    }

    /// The user sent the message: the others no longer show them as
    /// typing, so the next key they press is told at once.
    pub(crate) const fn sent(&mut self) {
        self.last = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXPIRY: Duration = Duration::from_secs(10);

    #[test]
    fn a_row_lasts_ten_seconds_from_the_last_notice() {
        let start = Instant::now();
        let mut typists = Typists::new(EXPIRY, 8);
        assert!(typists.started(8, start));
        assert!(typists.started(9, start + Duration::from_secs(2)));
        assert_eq!(typists.users(), [8, 9]);
        assert_eq!(typists.next_expiry(), Some(start + EXPIRY));

        // Jonas goes on typing: no change of the list, a later end.
        assert!(!typists.started(8, start + Duration::from_secs(5)));
        assert_eq!(typists.next_expiry(), Some(start + Duration::from_secs(12)));

        // Nothing ends before its time.
        assert!(!typists.expire(start + Duration::from_secs(11)));
        assert!(typists.expire(start + Duration::from_secs(12)));
        assert_eq!(typists.users(), [8]);
        assert!(typists.expire(start + Duration::from_secs(15)));
        assert!(typists.users().is_empty());
        assert_eq!(typists.next_expiry(), None);
    }

    #[test]
    fn a_message_ends_the_row_of_its_author() {
        let start = Instant::now();
        let mut typists = Typists::new(EXPIRY, 8);
        typists.started(8, start);
        typists.started(9, start);
        assert!(typists.stopped(8));
        assert!(!typists.stopped(8));
        assert_eq!(typists.users(), [9]);
        assert!(typists.clear());
        assert!(!typists.clear());
    }

    #[test]
    fn the_list_is_bounded() {
        let start = Instant::now();
        let mut typists = Typists::new(EXPIRY, 3);
        for user in 1..=5 {
            assert!(typists.started(user, start));
        }
        // The two who started first made room.
        assert_eq!(typists.users(), [3, 4, 5]);
    }

    #[test]
    fn the_own_notice_is_sent_every_five_seconds_and_ends_with_the_message() {
        let start = Instant::now();
        let mut notice = TypingNotice::new(Duration::from_secs(5));
        assert!(notice.typed(start));
        assert!(!notice.typed(start + Duration::from_millis(100)));
        assert!(!notice.typed(start + Duration::from_millis(4_999)));
        assert!(notice.typed(start + Duration::from_secs(5)));
        // The message went out: the next key is told at once.
        notice.sent();
        assert!(notice.typed(start + Duration::from_secs(6)));
        assert!(!notice.typed(start + Duration::from_secs(7)));
    }
}

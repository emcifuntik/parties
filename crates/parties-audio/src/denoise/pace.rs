//! Whether the computer keeps up with the network.

use core::time::Duration;

/// The share of the network of the 10 ms a block lasts. The rest is for
/// echo cancellation, the codec and the mixers on the same thread.
pub const BUDGET: Duration = Duration::from_millis(5);

/// What a block lasts: a network that takes longer makes the speakers run
/// dry.
pub const REAL_TIME: Duration = Duration::from_millis(10);

/// So many blocks in a row over [`REAL_TIME`] are too slow. One alone says
/// that something else ran.
pub const OVERRUNS: u32 = 2;

/// How far the network may fall behind its budget with blocks that are only
/// over that: with 6 ms each it is half a second. Every block below the
/// budget makes up for it.
const PATIENCE: Duration = Duration::from_millis(50);

/// Adds up by how much the network overran its [`BUDGET`].
#[derive(Clone, Copy, Debug, Default)]
pub struct Pace {
    behind: Duration,
    overruns: u32,
}

impl Pace {
    /// A pace that is not behind.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            behind: Duration::ZERO,
            overruns: 0,
        }
    }

    /// Takes the time of one block. Returns whether the computer is too
    /// slow.
    pub fn falls_behind(&mut self, took: Duration) -> bool {
        self.overruns = if took > REAL_TIME {
            self.overruns + 1
        } else {
            0
        };
        self.behind = (self.behind + took.min(REAL_TIME)).saturating_sub(BUDGET);
        self.overruns >= OVERRUNS || self.behind > PATIENCE
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks_until_behind(took: Duration) -> Option<usize> {
        let mut pace = Pace::new();
        (1..10_000).find(|_| pace.falls_behind(took))
    }

    #[test]
    fn a_computer_within_the_budget_never_falls_behind() {
        assert_eq!(blocks_until_behind(BUDGET), None);
        assert_eq!(blocks_until_behind(Duration::from_micros(400)), None);
    }

    #[test]
    fn slower_than_the_sound_is_noticed_at_the_second_block() {
        assert_eq!(blocks_until_behind(Duration::from_millis(6)), Some(51));
        assert_eq!(blocks_until_behind(REAL_TIME), Some(11));
        assert_eq!(blocks_until_behind(Duration::from_millis(12)), Some(2));
        assert_eq!(blocks_until_behind(Duration::from_secs(1)), Some(2));
    }

    #[test]
    fn stalls_with_time_between_them_are_forgiven() {
        let mut pace = Pace::new();
        for block in 0..10_000 {
            let stall = block % 10 == 0;
            let took = Duration::from_millis(if stall { 60 } else { 1 });
            assert!(!pace.falls_behind(took), "block {block}");
        }
    }
}

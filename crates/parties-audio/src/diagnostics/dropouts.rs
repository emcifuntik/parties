//! Sound the devices lost, and how often a log speaks of it.

use std::time::{Duration, Instant};

/// Sound a device lost, in gaps.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dropouts {
    /// How many gaps: a worker step that found new loss counts one.
    pub count: u64,
    /// How much was lost, in frames at 48 kHz.
    pub frames: u64,
}

impl Dropouts {
    /// How much was lost, in whole milliseconds.
    #[must_use]
    pub const fn lost_ms(&self) -> u64 {
        self.frames * 1_000 / crate::constants::SAMPLE_RATE as u64
    }

    /// What was lost since `earlier`, a reading of the same counters.
    #[must_use]
    pub const fn since(&self, earlier: &Self) -> Self {
        Self {
            count: self.count.saturating_sub(earlier.count),
            frames: self.frames.saturating_sub(earlier.frames),
        }
    }
}

/// What the devices of the audio worker lost
/// ([`AudioDiagnostics::dropouts`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceDropouts {
    /// The speakers ran dry: they played silence the worker had not
    /// rendered in time. Heard as clicks and crackle.
    pub playback: Dropouts,
    /// The microphone overran its ring: the worker did not read it in
    /// time, and the newest sound was dropped.
    pub capture: Dropouts,
}

/// Gathers the dropouts of a device for a log that says so at most every
/// `interval`: the first at once, then what came meanwhile.
#[derive(Debug)]
pub struct DropoutLog {
    interval: Duration,
    pending: Dropouts,
    reported_at: Option<Instant>,
}

impl DropoutLog {
    /// A log that speaks at most every `interval`.
    #[must_use]
    pub const fn new(interval: Duration) -> Self {
        Self {
            interval,
            pending: Dropouts {
                count: 0,
                frames: 0,
            },
            reported_at: None,
        }
    }

    /// Adds what was lost.
    pub const fn add(&mut self, lost: Dropouts) {
        self.pending.count = self.pending.count.saturating_add(lost.count);
        self.pending.frames = self.pending.frames.saturating_add(lost.frames);
    }

    /// What to report now: everything gathered since the last report, when
    /// there is some and the last report is at least `interval` old.
    pub fn due(&mut self, now: Instant) -> Option<Dropouts> {
        if self.pending.count == 0 {
            return None;
        }
        if self
            .reported_at
            .is_some_and(|at| now.saturating_duration_since(at) < self.interval)
        {
            return None;
        }
        self.reported_at = Some(now);
        Some(core::mem::take(&mut self.pending))
    }

    /// Everything gathered and not yet reported, whatever the time: for
    /// the last word before a device closes.
    pub fn flush(&mut self) -> Option<Dropouts> {
        (self.pending.count > 0).then(|| core::mem::take(&mut self.pending))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dropout_log_speaks_at_once_and_then_at_most_every_interval() {
        let mut log = DropoutLog::new(Duration::from_secs(10));
        let start = Instant::now();
        assert_eq!(log.due(start), None, "nothing to say");
        log.add(Dropouts {
            count: 1,
            frames: 48,
        });
        assert_eq!(
            log.due(start),
            Some(Dropouts {
                count: 1,
                frames: 48
            }),
            "the first dropout is told at once"
        );
        for _ in 0..3 {
            log.add(Dropouts {
                count: 1,
                frames: 96,
            });
        }
        assert_eq!(log.due(start + Duration::from_secs(5)), None, "too soon");
        assert_eq!(
            log.due(start + Duration::from_secs(10)),
            Some(Dropouts {
                count: 3,
                frames: 288
            }),
            "what came meanwhile, together"
        );
        assert_eq!(log.due(start + Duration::from_secs(30)), None);
        log.add(Dropouts {
            count: 2,
            frames: 10,
        });
        assert_eq!(
            log.flush(),
            Some(Dropouts {
                count: 2,
                frames: 10
            })
        );
        assert_eq!(log.flush(), None);
    }
}

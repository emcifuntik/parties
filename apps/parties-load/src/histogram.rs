//! Delays in logarithmic buckets: 32 to every doubling, so a percentile is
//! at most 3 % off, and the memory does not grow with the length of a run.

const STEPS: u64 = 32;
/// Enough for 64 seconds in microseconds.
const BUCKETS: usize = 26 * STEPS as usize;

/// A histogram of durations in microseconds.
#[derive(Clone, Debug, Default)]
pub struct Histogram {
    counts: Vec<u64>,
    len: u64,
    max: u64,
}

fn bucket(micros: u64) -> usize {
    if micros < STEPS {
        return micros as usize;
    }
    let doublings = micros.ilog2() - STEPS.ilog2();
    let index = u64::from(doublings) * STEPS + (micros >> doublings);
    (index as usize).min(BUCKETS - 1)
}

/// The middle of the durations a bucket counts.
fn middle(index: usize) -> u64 {
    let index = index as u64;
    if index < 2 * STEPS {
        return index;
    }
    let doublings = index / STEPS - 1;
    ((index - doublings * STEPS) << doublings) + (1 << doublings) / 2
}

impl Histogram {
    pub fn add(&mut self, micros: u64) {
        if self.counts.is_empty() {
            self.counts = vec![0; BUCKETS];
        }
        self.counts[bucket(micros)] += 1;
        self.len += 1;
        self.max = self.max.max(micros);
    }

    pub fn merge(&mut self, other: &Self) {
        if self.counts.is_empty() {
            self.counts = other.counts.clone();
        } else {
            for (mine, theirs) in self.counts.iter_mut().zip(&other.counts) {
                *mine += theirs;
            }
        }
        self.len += other.len;
        self.max = self.max.max(other.max);
    }

    pub const fn len(&self) -> u64 {
        self.len
    }

    /// The duration that `share` of the values are not above.
    pub fn quantile(&self, share: f64) -> u64 {
        let wanted = ((self.len as f64 * share).ceil() as u64).max(1);
        let mut seen = 0;
        for (index, count) in self.counts.iter().enumerate() {
            seen += count;
            if seen >= wanted {
                return middle(index).min(self.max);
            }
        }
        self.max
    }

    /// "p50 / p95 / p99 / max" in milliseconds.
    pub fn summary(&self) -> String {
        if self.len == 0 {
            return "none".to_owned();
        }
        let ms = |micros: u64| micros as f64 / 1000.0;
        format!(
            "{:.1} / {:.1} / {:.1} / {:.1} ms",
            ms(self.quantile(0.50)),
            ms(self.quantile(0.95)),
            ms(self.quantile(0.99)),
            ms(self.max)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantiles_are_within_three_percent() {
        let mut histogram = Histogram::default();
        for micros in 1..=100_000 {
            histogram.add(micros);
        }
        for (share, exact) in [
            (0.5, 50_000.0),
            (0.95, 95_000.0),
            (0.99, 99_000.0),
            (1.0, 100_000.0),
        ] {
            let found = histogram.quantile(share) as f64;
            assert!((found - exact).abs() / exact < 0.032, "{share}: {found}");
        }
        assert!(
            histogram.summary().ends_with("/ 100.0 ms"),
            "the exact maximum"
        );
    }

    #[test]
    fn a_long_delay_is_counted_in_the_last_bucket() {
        let mut histogram = Histogram::default();
        histogram.add(u64::MAX);
        histogram.add(3);
        assert_eq!(histogram.len(), 2);
        assert_eq!(histogram.quantile(0.5), 3);
    }

    #[test]
    fn merging_adds_the_counts() {
        let (mut first, mut second) = (Histogram::default(), Histogram::default());
        second.add(10);
        first.merge(&second);
        first.merge(&second);
        assert_eq!((first.len(), first.quantile(0.5)), (2, 10));
    }
}

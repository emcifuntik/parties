//! What a viewer saw and heard, as numbers.
//!
//! Pure functions over recorded arrival times. The video numbers are those
//! of `Viewer::report` in `tests/video_network_test.cpp`, computed the same
//! way, so that a result here can be held against a threshold there.

/// How many samples a [`Samples`] keeps. More are counted and dropped: ten
/// minutes of 60 frames a second fit.
pub const MAX_SAMPLES: usize = 36_000;

/// The value at fraction `p` of the sorted `values`: `percentile` of the
/// C++ tests, which takes the element at `p * (n - 1)`, rounded down. 0 for
/// no values.
#[must_use]
pub fn percentile(values: &[i64], p: f64) -> i64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let Some(last) = sorted.len().checked_sub(1) else {
        return 0;
    };
    // Truncation is the C++ conversion; a fraction outside 0..=1 saturates.
    let index = (p * last as f64) as usize;
    sorted.get(index.min(last)).copied().unwrap_or(0)
}

/// A summary of a list of values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Distribution {
    /// How many values there were.
    pub count: usize,
    /// The smallest.
    pub min: i64,
    /// The median.
    pub p50: i64,
    /// The 95th percentile.
    pub p95: i64,
    /// The largest.
    pub max: i64,
}

impl Distribution {
    /// The summary of `values`. All zero for no values.
    #[must_use]
    pub fn of(values: &[i64]) -> Self {
        Self {
            count: values.len(),
            min: values.iter().copied().min().unwrap_or(0),
            p50: percentile(values, 0.50),
            p95: percentile(values, 0.95),
            max: values.iter().copied().max().unwrap_or(0),
        }
    }
}

/// A bounded list of samples: at most [`MAX_SAMPLES`] are kept, the rest
/// are only counted.
#[derive(Clone, Debug)]
pub struct Samples<T> {
    kept: Vec<T>,
    dropped: u64,
}

impl<T> Default for Samples<T> {
    fn default() -> Self {
        Self {
            kept: Vec::new(),
            dropped: 0,
        }
    }
}

impl<T> Samples<T> {
    /// Adds a sample, or counts it when the list is full.
    pub fn push(&mut self, sample: T) {
        if self.kept.len() < MAX_SAMPLES {
            self.kept.push(sample);
        } else {
            self.dropped += 1;
        }
    }

    /// The samples that were kept, in the order they were added.
    #[must_use]
    pub fn kept(&self) -> &[T] {
        &self.kept
    }

    /// How many samples did not fit.
    #[must_use]
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Forgets every sample.
    pub fn clear(&mut self) {
        self.kept.clear();
        self.dropped = 0;
    }
}

/// A frame the decoder model could use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodedFrame {
    /// When it was handed to the decoder, in microseconds.
    pub at_us: i64,
    /// From the publisher's send to the decode, in microseconds.
    pub latency_us: i64,
}

/// What a viewer saw of a video track in an interval (`Viewer::Report`,
/// `tests/video_network_test.cpp`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VideoReport {
    /// Frames the decoder could use per second.
    pub fps: f64,
    /// The longest gap between two decoded frames, in milliseconds; the
    /// edges of the interval count as frames.
    pub freeze_ms: i64,
    /// Decoded frames that came more than 100 ms after the one before.
    pub jank: u32,
    /// Windows of 100 ms that delivered 4 frames more than they should:
    /// frames that clumped behind a stall.
    pub bursts: u32,
    /// The median delay from send to decode, in milliseconds.
    pub p50_ms: i64,
    /// Its 95th percentile, in milliseconds.
    pub p95_ms: i64,
    /// Frames decoded in the interval.
    pub decoded: usize,
}

/// The report of the frames decoded in `from_us..to_us`, for a track of
/// `fps` frames a second. `decoded` is in the order of decoding.
#[must_use]
pub fn video_report(decoded: &[DecodedFrame], from_us: i64, to_us: i64, fps: u32) -> VideoReport {
    let mut report = VideoReport::default();
    let mut latencies = Vec::new();
    let mut times = Vec::new();
    let mut previous = from_us;
    for frame in decoded {
        if frame.at_us < from_us || frame.at_us >= to_us {
            continue;
        }
        times.push(frame.at_us);
        latencies.push(frame.latency_us);
        let gap = frame.at_us - previous;
        report.freeze_ms = report.freeze_ms.max(gap / 1000);
        if gap > 100_000 && previous != from_us {
            report.jank += 1;
        }
        previous = frame.at_us;
    }
    report.freeze_ms = report.freeze_ms.max((to_us - previous) / 1000);
    report.decoded = times.len();
    let seconds = (to_us - from_us) as f64 / 1e6;
    if seconds > 0.0 {
        report.fps = times.len() as f64 / seconds;
    }
    // Six frames in 100 ms is on time at 60 frames a second; ten is a clump.
    let clump = 4 + usize::try_from(fps / 10).unwrap_or(usize::MAX);
    let mut window = from_us;
    while window < to_us {
        let count = times
            .iter()
            .filter(|&&at_us| at_us >= window && at_us < window + 100_000)
            .count();
        if count >= clump {
            report.bursts += 1;
        }
        window += 100_000;
    }
    report.p50_ms = percentile(&latencies, 0.50) / 1000;
    report.p95_ms = percentile(&latencies, 0.95) / 1000;
    report
}

/// When the first frame was decoded at or after `after_us`, if one was.
#[must_use]
pub fn first_decoded_after(decoded: &[DecodedFrame], after_us: i64) -> Option<i64> {
    decoded
        .iter()
        .map(|frame| frame.at_us)
        .find(|&at_us| at_us >= after_us)
}

/// A voice datagram that arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VoicePacket {
    /// When it arrived, in microseconds.
    pub at_us: i64,
    /// From the speaker's send to the arrival, in microseconds.
    pub latency_us: i64,
    /// Its sequence number.
    pub seq: u16,
}

/// What a listener heard of a voice track in an interval.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct VoiceReport {
    /// Datagrams that arrived in the interval.
    pub received: usize,
    /// The delay from send to arrival of those, in microseconds.
    pub latency_us: Distribution,
    /// The longest time without a datagram, in milliseconds; the edges of
    /// the interval count as arrivals.
    pub longest_gap_ms: i64,
}

impl VoiceReport {
    /// The share of `sent` datagrams that did not arrive, in percent. 0
    /// when nothing was sent.
    #[must_use]
    pub fn loss_percent(&self, sent: u64) -> f64 {
        if sent == 0 {
            return 0.0;
        }
        let received = self.received as f64;
        ((sent as f64 - received) / sent as f64 * 100.0).max(0.0)
    }
}

/// The report of the voice datagrams that arrived in `from_us..to_us`.
/// `packets` is in the order of arrival.
#[must_use]
pub fn voice_report(packets: &[VoicePacket], from_us: i64, to_us: i64) -> VoiceReport {
    let mut latencies = Vec::new();
    let mut previous = from_us;
    let mut longest_gap = 0;
    for packet in packets {
        if packet.at_us < from_us || packet.at_us >= to_us {
            continue;
        }
        latencies.push(packet.latency_us);
        longest_gap = longest_gap.max(packet.at_us - previous);
        previous = packet.at_us;
    }
    longest_gap = longest_gap.max(to_us - previous);
    VoiceReport {
        received: latencies.len(),
        latency_us: Distribution::of(&latencies),
        longest_gap_ms: longest_gap / 1000,
    }
}

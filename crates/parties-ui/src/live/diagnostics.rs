//! What the diagnostics show, as the driver samples it: once a second,
//! and only while a diagnostics card or the overlay is on show
//! ([`route::diagnostics_in_view`](super::route::diagnostics_in_view)).
//!
//! A [`Sample`] is everything the engine says at one moment: per session
//! its connection, its voice and its video, the jitter buffers of the
//! audio worker, the input meter, the memory of the process. The
//! [`DiagnosticsBook`] turns the samples into what a view needs besides
//! the newest one: rates between two samples (traffic, loss, pictures
//! drawn a second), and the values of the last minute for the graphs. It
//! is pure: a sample goes in, [`DiagnosticsData`] comes out.
//!
//! The numbers of a card stand still between two samples because they are
//! read from here and not from the engine: a turn that runs for another
//! reason (somebody speaks, a message arrives) projects the same sample
//! again.

use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use parties_core::{
    AudioLevels, Playout, SessionDiagnostics, ShareKind as VideoKind, VideoDiagnostics,
    VoiceDiagnostics,
};
use parties_proto::v2;

use super::video::PictureSource;
use crate::model::GRAPH_SAMPLES;

/// What one session says at the moment of a sample.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionSample {
    /// The session, as the engine numbers it.
    pub key: u32,
    /// Its connection and the counts of the audio tracks it receives.
    pub link: Arc<SessionDiagnostics>,
    /// Its voice on the network.
    pub voice: VoiceDiagnostics,
    /// Its shares and the streams it watches.
    pub video: Arc<VideoDiagnostics>,
    /// The server's view of the connection, when the overlay asked for it
    /// and the server answered.
    pub report: Option<v2::LinkReportResult>,
    /// What the window did with the pictures of each stream on show so
    /// far, by track.
    pub shown: BTreeMap<u32, ShownPictures>,
}

/// The pictures of one stream the window has drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShownPictures {
    /// How many, since the stream came on show.
    pub drawn: u64,
    /// Where they come from; `None` before the toolkit drew the first.
    pub from: Option<PictureSource>,
}

/// Everything the engine says at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    /// When it was taken, on a clock that only goes forward.
    pub at: Duration,
    pub sessions: Vec<SessionSample>,
    /// What the jitter buffers of the audio worker did.
    pub playout: Playout,
    /// The session whose room the audio worker plays, as the engine
    /// numbers it: the one that has the microphone.
    pub played: Option<u32>,
    /// The input meter.
    pub levels: AudioLevels,
    /// The memory of the process in bytes, when the platform says.
    pub memory: Option<u64>,
}

impl Sample {
    /// What a session said.
    pub fn session(&self, key: u32) -> Option<&SessionSample> {
        self.sessions.iter().find(|session| session.key == key)
    }
}

/// What a series of values is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Scope {
    /// The connection of a session.
    Link(u32),
    /// A stream a session watches, by track.
    Watched(u32, u32),
    /// A share of a session.
    Sent(u32, VideoKind),
}

impl Scope {
    const fn session(self) -> u32 {
        match self {
            Self::Link(session) | Self::Watched(session, _) | Self::Sent(session, _) => session,
        }
    }
}

/// One value that is followed over time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Series {
    /// A connection: bits a second received and sent, the round trip in
    /// milliseconds, and the share of the packets sent that were lost.
    Down,
    Up,
    Rtt,
    LossUp,
    /// A watched stream: pictures decoded and pictures drawn a second,
    /// bits a second, the playout delay in milliseconds, the share of its
    /// frames that were missing, and 1 for a second in which it froze.
    Fps,
    Drawn,
    Bitrate,
    Delay,
    FramesLost,
    Frozen,
    /// A share: frames sent a second, bits a second, the queueing delay
    /// in milliseconds, the packet loss, and how often viewers asked for
    /// a whole picture since the sample before.
    SentFps,
    SentBitrate,
    Queue,
    SentLoss,
    SentRequests,
}

/// What the diagnostics are projected from: the newest sample, and the
/// values of the last minute.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiagnosticsData {
    /// How many samples were taken since the diagnostics came on show.
    pub samples: u64,
    /// The newest sample; `None` before the first, and while no
    /// diagnostics are on show.
    pub latest: Option<Arc<Sample>>,
    /// The values of the last minute, oldest first: at most
    /// [`GRAPH_SAMPLES`] of each.
    pub series: BTreeMap<(Scope, Series), Vec<f32>>,
}

impl DiagnosticsData {
    /// The values of the last minute, oldest first; empty when nothing
    /// was sampled for it.
    pub fn history(&self, scope: Scope, series: Series) -> &[f32] {
        self.series.get(&(scope, series)).map_or(&[], Vec::as_slice)
    }

    /// The newest value of a series.
    pub fn now(&self, scope: Scope, series: Series) -> Option<f32> {
        self.history(scope, series).last().copied()
    }
}

/// Turns samples into [`DiagnosticsData`]. See the
/// [module documentation](self).
#[derive(Clone, Debug, Default)]
pub struct DiagnosticsBook {
    previous: Option<Arc<Sample>>,
    series: BTreeMap<(Scope, Series), VecDeque<f32>>,
    samples: u64,
}

/// A count that only grows, between two samples; 0 when it went back (a
/// new connection, a new pipeline).
const fn grown(now: u64, before: u64) -> u64 {
    now.saturating_sub(before)
}

/// A share of a whole; 0 for no whole.
fn share(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64).min(1.0) as f32
    }
}

impl DiagnosticsBook {
    /// A book without a sample.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forgets everything: no diagnostics are on show.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// How many samples the book took since it was last cleared.
    pub const fn samples(&self) -> u64 {
        self.samples
    }

    fn push(&mut self, scope: Scope, series: Series, value: f32) {
        let history = self.series.entry((scope, series)).or_default();
        if history.len() >= GRAPH_SAMPLES {
            history.pop_front();
        }
        history.push_back(if value.is_finite() { value } else { 0.0 });
    }

    /// Takes a sample and says what the diagnostics show now.
    pub fn record(&mut self, sample: Sample) -> DiagnosticsData {
        let sample = Arc::new(sample);
        let previous = self.previous.replace(Arc::clone(&sample));
        self.samples = self.samples.saturating_add(1);
        let seconds = previous
            .as_ref()
            .map(|before| sample.at.saturating_sub(before.at).as_secs_f64())
            .filter(|seconds| *seconds > 0.0);
        // What is no longer there has no history to come back to: a
        // session that ended, a stream that is not watched any more.
        self.series.retain(|(scope, _), _| {
            sample
                .session(scope.session())
                .is_some_and(|session| match *scope {
                    Scope::Link(_) => session.link.link.is_some(),
                    Scope::Watched(_, track) => session.video.watched(track).is_some(),
                    Scope::Sent(_, kind) => session.video.sent(kind).is_some(),
                })
        });
        for session in &sample.sessions {
            let before = previous
                .as_ref()
                .and_then(|before| before.session(session.key));
            if let Some(link) = &session.link.link {
                let scope = Scope::Link(session.key);
                let stats = &link.stats;
                self.push(scope, Series::Rtt, stats.rtt.as_secs_f32() * 1000.0);
                // A rate needs the sample before it, of the same
                // connection: its counts start over with a new one.
                let earlier = before
                    .and_then(|before| before.link.link.as_ref())
                    .filter(|earlier| {
                        earlier.remote == link.remote
                            && earlier.stats.sent_bytes <= stats.sent_bytes
                            && earlier.stats.received_bytes <= stats.received_bytes
                    })
                    .zip(seconds);
                if let Some((earlier, seconds)) = earlier {
                    let earlier = &earlier.stats;
                    let down = grown(stats.received_bytes, earlier.received_bytes);
                    let up = grown(stats.sent_bytes, earlier.sent_bytes);
                    self.push(scope, Series::Down, (down as f64 * 8.0 / seconds) as f32);
                    self.push(scope, Series::Up, (up as f64 * 8.0 / seconds) as f32);
                    self.push(
                        scope,
                        Series::LossUp,
                        share(
                            grown(stats.lost_packets, earlier.lost_packets),
                            grown(stats.sent_packets, earlier.sent_packets),
                        ),
                    );
                }
            }
            for watched in &session.video.watched {
                let scope = Scope::Watched(session.key, watched.track_id);
                let stats = &watched.stats;
                self.push(scope, Series::Fps, stats.fps_decoded as f32);
                self.push(scope, Series::Bitrate, stats.bitrate_received_bps as f32);
                self.push(
                    scope,
                    Series::Delay,
                    stats.router.playout_delay_us as f32 / 1000.0,
                );
                let earlier = before.and_then(|before| {
                    Some((
                        before.video.watched(watched.track_id)?,
                        before.shown.get(&watched.track_id).map(|shown| shown.drawn),
                    ))
                });
                // A pipeline that started over counts from 0 again.
                let earlier = earlier
                    .filter(|(earlier, _)| earlier.stats.frames_received <= stats.frames_received);
                let (lost, received, froze) = earlier.map_or((0, 0, false), |(earlier, _)| {
                    (
                        grown(stats.frames_lost, earlier.stats.frames_lost),
                        grown(stats.frames_received, earlier.stats.frames_received),
                        stats.freeze_log.total() > earlier.stats.freeze_log.total(),
                    )
                });
                self.push(
                    scope,
                    Series::FramesLost,
                    share(lost, lost.saturating_add(received)),
                );
                self.push(
                    scope,
                    Series::Frozen,
                    if froze || stats.frozen { 1.0 } else { 0.0 },
                );
                let drawn = session
                    .shown
                    .get(&watched.track_id)
                    .map(|shown| shown.drawn);
                if let Some(((_, Some(earlier)), (drawn, seconds))) =
                    earlier.zip(drawn.zip(seconds))
                {
                    self.push(
                        scope,
                        Series::Drawn,
                        (grown(drawn, earlier) as f64 / seconds) as f32,
                    );
                }
            }
            for sent in &session.video.sent {
                let scope = Scope::Sent(session.key, sent.kind);
                let stats = &sent.stats;
                self.push(scope, Series::SentFps, stats.fps_sent as f32);
                self.push(scope, Series::SentBitrate, stats.bitrate_sent_bps as f32);
                self.push(scope, Series::Queue, stats.controller.queue_delay_ms as f32);
                self.push(scope, Series::SentLoss, stats.controller.loss_ratio as f32);
                // A pipeline that started over counts from 0 again.
                let asked = before
                    .and_then(|before| before.video.sent(sent.kind))
                    .map_or(0, |earlier| {
                        grown(stats.keyframe_requests, earlier.stats.keyframe_requests)
                    });
                self.push(scope, Series::SentRequests, asked as f32);
            }
        }
        DiagnosticsData {
            samples: self.samples,
            latest: Some(sample),
            series: self
                .series
                .iter()
                .map(|(key, history)| (*key, history.iter().copied().collect()))
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;

    use parties_core::video::ReceiveStats;
    use parties_core::{LinkDiagnostics, WatchedStream};
    use parties_transport::ConnectionStats;

    use super::*;

    const SESSION: u32 = 1;
    const TRACK: u32 = 9;

    fn remote() -> SocketAddr {
        SocketAddr::from(([203, 0, 113, 7], 7800))
    }

    /// A sample at `second` of a session that has received and sent so
    /// many bytes, with one watched stream.
    fn sample(second: u64, received: u64, sent: u64, watched: Option<ReceiveStats>) -> Sample {
        Sample {
            at: Duration::from_secs(second),
            sessions: vec![SessionSample {
                key: SESSION,
                link: Arc::new(SessionDiagnostics {
                    samples: second,
                    link: Some(LinkDiagnostics {
                        remote: remote(),
                        stats: ConnectionStats {
                            rtt: Duration::from_millis(24),
                            received_bytes: received,
                            sent_bytes: sent,
                            sent_packets: second * 100,
                            lost_packets: second * 2,
                            ..ConnectionStats::default()
                        },
                        datagrams_queued: 0,
                        datagram_space: 32_768,
                    }),
                    tracks: Vec::new(),
                }),
                video: Arc::new(VideoDiagnostics {
                    watched: watched
                        .into_iter()
                        .map(|stats| WatchedStream {
                            track_id: TRACK,
                            kind: VideoKind::Screen,
                            user_id: 4,
                            stats,
                        })
                        .collect(),
                    ..VideoDiagnostics::default()
                }),
                shown: BTreeMap::from([(
                    TRACK,
                    ShownPictures {
                        drawn: second * 58,
                        from: None,
                    },
                )]),
                ..SessionSample::default()
            }],
            ..Sample::default()
        }
    }

    #[test]
    fn rates_are_what_changed_between_two_samples() {
        let mut book = DiagnosticsBook::new();
        let first = book.record(sample(1, 1_000_000, 100_000, None));
        let link = Scope::Link(SESSION);
        // One sample is no rate; the round trip is known at once.
        assert_eq!(first.now(link, Series::Down), None);
        assert_eq!(first.now(link, Series::Up), None);
        assert_eq!(first.now(link, Series::Rtt), Some(24.0));
        assert_eq!(first.samples, 1);
        let second = book.record(sample(2, 2_250_000, 125_000, None));
        assert_eq!(second.now(link, Series::Down), Some(10_000_000.0));
        assert_eq!(second.now(link, Series::Up), Some(200_000.0));
        // Two of a hundred packets a second.
        assert_eq!(second.now(link, Series::LossUp), Some(0.02));
        assert_eq!(second.samples, 2);
        assert_eq!(
            second.latest.as_ref().map(|sample| sample.at.as_secs()),
            Some(2)
        );
    }

    #[test]
    fn a_graph_holds_a_minute_and_no_more() {
        let mut book = DiagnosticsBook::new();
        let link = Scope::Link(SESSION);
        let mut data = DiagnosticsData::default();
        for second in 1..=200_u64 {
            data = book.record(sample(second, second * 1_000, second * 500, None));
            assert!(data.history(link, Series::Rtt).len() <= GRAPH_SAMPLES);
            assert!(data.history(link, Series::Down).len() <= GRAPH_SAMPLES);
        }
        assert_eq!(data.history(link, Series::Rtt).len(), GRAPH_SAMPLES);
        assert_eq!(data.history(link, Series::Down).len(), GRAPH_SAMPLES);
        assert_eq!(data.samples, 200);
        assert_eq!(book.samples(), 200);
        // Clearing forgets the minute too.
        book.clear();
        let fresh = book.record(sample(201, 0, 0, None));
        assert_eq!(fresh.history(link, Series::Rtt).len(), 1);
        assert_eq!(fresh.samples, 1);
    }

    #[test]
    fn a_stream_has_its_own_history_which_leaves_with_it() {
        let mut book = DiagnosticsBook::new();
        let stream = Scope::Watched(SESSION, TRACK);
        let stats = |received: u64, lost: u64| ReceiveStats {
            fps_decoded: 59.6,
            bitrate_received_bps: 8_200_000.0,
            frames_received: received,
            frames_lost: lost,
            ..ReceiveStats::default()
        };
        let first = book.record(sample(1, 0, 0, Some(stats(60, 0))));
        assert_eq!(first.now(stream, Series::Fps), Some(59.6));
        assert_eq!(first.now(stream, Series::Bitrate), Some(8_200_000.0));
        // Nothing to compare the first sample with.
        assert_eq!(first.now(stream, Series::FramesLost), Some(0.0));
        assert_eq!(first.now(stream, Series::Drawn), None);
        // Three frames missing next to 57 that came: a twentieth.
        let second = book.record(sample(2, 0, 0, Some(stats(117, 3))));
        assert_eq!(second.now(stream, Series::FramesLost), Some(0.05));
        assert_eq!(second.now(stream, Series::Drawn), Some(58.0));
        assert_eq!(second.now(stream, Series::Frozen), Some(0.0));
        // The stream is not watched any more: nothing of it is kept.
        let gone = book.record(sample(3, 0, 0, None));
        assert!(gone.history(stream, Series::Fps).is_empty());
        assert!(!gone.history(Scope::Link(SESSION), Series::Rtt).is_empty());
    }

    #[test]
    fn a_second_with_a_freeze_is_marked() {
        use parties_core::video::ReceiveStats;
        let mut book = DiagnosticsBook::new();
        let stream = Scope::Watched(SESSION, TRACK);
        let calm = ReceiveStats {
            frames_received: 60,
            ..ReceiveStats::default()
        };
        book.record(sample(1, 0, 0, Some(calm)));
        let frozen = ReceiveStats {
            frames_received: 70,
            frozen: true,
            ..ReceiveStats::default()
        };
        let data = book.record(sample(2, 0, 0, Some(frozen)));
        assert_eq!(data.history(stream, Series::Frozen), [0.0, 1.0]);
    }
}

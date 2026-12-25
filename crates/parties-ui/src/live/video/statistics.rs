//! What the driver remembers of a stream's statistics between two samples:
//! how often it froze lately, and since when nothing here can decode it.

use core::time::Duration;
use std::collections::{BTreeMap, VecDeque};

use parties_core::VideoDiagnostics;
use parties_core::video::Codec;

use super::super::limits::{
    FREEZE_WINDOW, MAX_FREEZE_MARKS, MAX_UNDECODABLE_REMEMBERED, UNDECODABLE_NOTICE_AFTER,
};

/// When the count of freezes of one watched stream moved. The engine counts
/// the freezes of a stream from its start; the window says how many there
/// were lately.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FreezeWindow {
    /// The count at the moments it changed, oldest first: at most
    /// [`MAX_FREEZE_MARKS`], of which at most one is older than the
    /// window.
    marks: VecDeque<(Duration, u64)>,
}

impl FreezeWindow {
    /// Takes a sample: `total` freezes since the stream started, at `at`
    /// on a clock that only goes forward.
    pub fn record(&mut self, at: Duration, total: u64) {
        match self.marks.back() {
            Some((_, last)) if *last == total => {}
            // A count that went back is another pipeline's: it starts over.
            Some((_, last)) if *last > total => {
                self.marks.clear();
                self.marks.push_back((at, total));
            }
            _ => self.marks.push_back((at, total)),
        }
        // Of what is older than the window, the newest mark says what the
        // count was when the window began.
        let start = at.saturating_sub(FREEZE_WINDOW);
        while self.marks.len() >= 2 && self.marks[1].0 <= start {
            self.marks.pop_front();
        }
        while self.marks.len() > MAX_FREEZE_MARKS {
            self.marks.pop_front();
        }
    }

    /// How many freezes there were in the window that ends at `at`.
    pub fn recent(&self, at: Duration) -> u64 {
        let start = at.saturating_sub(FREEZE_WINDOW);
        let Some((_, latest)) = self.marks.back() else {
            return 0;
        };
        // The count when the window began: that of the newest mark at or
        // before it, or of the first sample there was.
        let base = self
            .marks
            .iter()
            .take_while(|(marked, _)| *marked <= start)
            .last()
            .or_else(|| self.marks.front())
            .map_or(0, |(_, total)| *total);
        latest.saturating_sub(base)
    }
}

/// The freezes of every stream the sessions watch, by session and track.
/// It holds a window for a stream only while its session's statistics list
/// it: at most as many as the engine has sessions times the streams one
/// watches.
#[derive(Clone, Debug, Default)]
pub struct FreezeBook {
    windows: BTreeMap<(u32, u32), FreezeWindow>,
}

impl FreezeBook {
    /// Takes the statistics a session published at `at`.
    pub fn sample(&mut self, session: u32, diagnostics: &VideoDiagnostics, at: Duration) {
        self.windows
            .retain(|(of, track), _| *of != session || diagnostics.watched(*track).is_some());
        for stream in &diagnostics.watched {
            self.windows
                .entry((session, stream.track_id))
                .or_default()
                .record(at, stream.stats.freezes);
        }
    }

    /// Forgets the sessions that are gone.
    pub fn keep_sessions(&mut self, alive: impl Fn(u32) -> bool) {
        self.windows.retain(|(session, _), _| alive(*session));
    }

    /// How often each watched stream of a session froze lately, by track.
    pub fn recent(&self, session: u32, at: Duration) -> BTreeMap<u32, u32> {
        self.windows
            .range((session, u32::MIN)..=(session, u32::MAX))
            .map(|((_, track), window)| {
                (*track, u32::try_from(window.recent(at)).unwrap_or(u32::MAX))
            })
            .collect()
    }
}

/// What a sample of a session's statistics changed about the watched
/// streams this device cannot decode.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undecodable {
    /// A stream lost its decoder, got one again, or is of another codec
    /// now: the line in place of its picture is another one. Worth a turn
    /// whether or not the statistics are on show.
    pub changed: bool,
    /// The streams that have been without a decoder for
    /// [`UNDECODABLE_NOTICE_AFTER`] and were not told so yet, by track,
    /// with the codec nothing decodes: each gets one notice.
    pub overdue: Vec<(u32, Codec)>,
}

/// The watched streams no decoder can be made for
/// (`WatchedStream::cannot_be_shown`), by session and track: which codec,
/// and since when. Like [`FreezeBook`] it is fed every sample of the
/// statistics, on show or not, and holds a row only while a session's
/// statistics list the stream as undecodable.
#[derive(Clone, Debug, Default)]
pub struct UndecodableBook {
    /// The codec that cannot be decoded, and when that was first seen.
    since: BTreeMap<(u32, u32), (Codec, Duration)>,
    /// The streams that were given the notice, oldest first: at most
    /// [`MAX_UNDECODABLE_REMEMBERED`].
    told: VecDeque<(u32, u32)>,
}

impl UndecodableBook {
    /// Takes the statistics a session published at `at`, on a clock that
    /// only goes forward.
    pub fn sample(
        &mut self,
        session: u32,
        diagnostics: &VideoDiagnostics,
        at: Duration,
    ) -> Undecodable {
        let mut found = Undecodable::default();
        let before = self.since.len();
        // A stream that decodes again, or is not watched any more, leaves.
        self.since.retain(|(of, track), _| {
            *of != session
                || diagnostics
                    .watched(*track)
                    .is_some_and(|stream| stream.cannot_be_shown().is_some())
        });
        found.changed = self.since.len() != before;
        for stream in &diagnostics.watched {
            let Some(codec) = stream.cannot_be_shown() else {
                continue;
            };
            let key = (session, stream.track_id);
            let since = match self.since.get(&key) {
                Some((known, since)) if *known == codec => *since,
                // New, or another codec than before: the wait starts over.
                _ => {
                    self.since.insert(key, (codec, at));
                    found.changed = true;
                    at
                }
            };
            if at.saturating_sub(since) >= UNDECODABLE_NOTICE_AFTER && !self.told.contains(&key) {
                self.told.push_back(key);
                if self.told.len() > MAX_UNDECODABLE_REMEMBERED {
                    self.told.pop_front();
                }
                found.overdue.push((stream.track_id, codec));
            }
        }
        found
    }

    /// Forgets the sessions that are gone.
    pub fn keep_sessions(&mut self, alive: impl Fn(u32) -> bool) {
        self.since.retain(|(session, _), _| alive(*session));
        self.told.retain(|(session, _)| alive(*session));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn minutes(minutes: u64) -> Duration {
        Duration::from_secs(minutes * 60)
    }

    #[test]
    fn freezes_are_counted_over_the_last_five_minutes() {
        let mut window = FreezeWindow::default();
        assert_eq!(window.recent(minutes(1)), 0);
        // The stream had frozen twice before the window looked.
        window.record(minutes(10), 2);
        assert_eq!(
            window.recent(minutes(10)),
            0,
            "what was before is not lately"
        );
        window.record(minutes(11), 3);
        window.record(minutes(12), 3);
        window.record(minutes(13), 5);
        assert_eq!(window.recent(minutes(13)), 3);
        // Five minutes on, the freeze of minute 11 is not lately any more.
        assert_eq!(window.recent(minutes(16) + Duration::from_secs(1)), 2);
        window.record(minutes(19), 5);
        assert_eq!(window.recent(minutes(19)), 0);
        // What is older than the window is one mark.
        assert!(window.marks.len() <= 2, "{:?}", window.marks);
    }

    #[test]
    fn a_count_that_starts_over_is_another_stream() {
        let mut window = FreezeWindow::default();
        window.record(minutes(1), 9);
        window.record(minutes(2), 1);
        assert_eq!(window.recent(minutes(2)), 0);
        window.record(minutes(3), 2);
        assert_eq!(window.recent(minutes(3)), 1);
    }

    #[test]
    fn the_marks_are_bounded() {
        let mut window = FreezeWindow::default();
        for step in 0..1000_u64 {
            window.record(Duration::from_millis(step * 100), step);
        }
        assert_eq!(window.marks.len(), MAX_FREEZE_MARKS);
        // Fewer than there were: the oldest marks are gone.
        assert_eq!(
            window.recent(Duration::from_secs(100)),
            (MAX_FREEZE_MARKS - 1) as u64
        );
    }

    #[test]
    fn the_book_holds_what_the_statistics_list() {
        use parties_core::video::ReceiveStats;
        use parties_core::{ShareKind, WatchedStream};

        let watched = |track_id: u32, freezes: u64| WatchedStream {
            track_id,
            kind: ShareKind::Screen,
            user_id: 8,
            stats: ReceiveStats {
                freezes,
                ..ReceiveStats::default()
            },
        };
        let sample = |streams: Vec<WatchedStream>| VideoDiagnostics {
            watched: streams,
            ..VideoDiagnostics::default()
        };
        let mut book = FreezeBook::default();
        book.sample(1, &sample(vec![watched(5, 0), watched(6, 4)]), minutes(1));
        book.sample(2, &sample(vec![watched(5, 1)]), minutes(1));
        book.sample(1, &sample(vec![watched(5, 2), watched(6, 4)]), minutes(2));
        assert_eq!(book.recent(1, minutes(2)), BTreeMap::from([(5, 2), (6, 0)]));
        assert_eq!(book.recent(2, minutes(2)), BTreeMap::from([(5, 0)]));
        // A stream that is not watched any more leaves; the other session
        // keeps its own.
        book.sample(1, &sample(vec![watched(6, 4)]), minutes(3));
        assert_eq!(book.recent(1, minutes(3)), BTreeMap::from([(6, 0)]));
        assert_eq!(book.recent(2, minutes(3)).len(), 1);
        book.keep_sessions(|session| session == 1);
        assert!(book.recent(2, minutes(3)).is_empty());
    }

    /// A sample of a session that watches the tracks of `streams`, each
    /// with the codec no decoder can be made for, or none.
    fn decoding(streams: &[(u32, Option<Codec>)]) -> VideoDiagnostics {
        use parties_core::video::ReceiveStats;
        use parties_core::{ShareKind, WatchedStream};

        VideoDiagnostics {
            watched: streams
                .iter()
                .map(|(track_id, undecodable)| WatchedStream {
                    track_id: *track_id,
                    kind: ShareKind::Screen,
                    user_id: 8,
                    stats: ReceiveStats {
                        undecodable: *undecodable,
                        ..ReceiveStats::default()
                    },
                })
                .collect(),
            ..VideoDiagnostics::default()
        }
    }

    const fn seconds(seconds: u64) -> Duration {
        Duration::from_secs(seconds)
    }

    #[test]
    fn a_stream_without_a_decoder_is_a_change_at_once_and_a_notice_only_when_it_lasts() {
        let mut book = UndecodableBook::default();
        let lost = decoding(&[(5, Some(Codec::H265))]);
        let fine = decoding(&[(5, None)]);
        let nothing = Undecodable::default();

        // A stream that decodes is nothing to follow.
        assert_eq!(book.sample(1, &fine, seconds(0)), nothing);
        // The decoder is lost: the line in place of the picture is due,
        // and no notice.
        assert_eq!(
            book.sample(1, &lost, seconds(1)),
            Undecodable {
                changed: true,
                overdue: Vec::new()
            }
        );
        // The samples that follow change nothing while it lasts.
        assert_eq!(book.sample(1, &lost, seconds(2)), nothing);
        // The one who shares switched: the line leaves, and nothing was
        // said.
        assert_eq!(
            book.sample(1, &fine, seconds(3)),
            Undecodable {
                changed: true,
                overdue: Vec::new()
            }
        );

        // Lost again, and this time no switch comes: one notice, when the
        // bound is reached, counted from when it was lost this time.
        assert!(book.sample(1, &lost, seconds(10)).changed);
        let last_before = seconds(10) + UNDECODABLE_NOTICE_AFTER - Duration::from_millis(1);
        assert_eq!(book.sample(1, &lost, last_before), nothing);
        assert_eq!(
            book.sample(1, &lost, seconds(10) + UNDECODABLE_NOTICE_AFTER),
            Undecodable {
                changed: false,
                overdue: vec![(5, Codec::H265)]
            }
        );
        // Once: not with the next sample, and not when it is lost again.
        assert_eq!(book.sample(1, &lost, seconds(60)), nothing);
        assert!(book.sample(1, &fine, seconds(61)).changed);
        assert!(book.sample(1, &lost, seconds(62)).changed);
        assert_eq!(book.sample(1, &lost, seconds(120)), nothing);
    }

    #[test]
    fn the_undecodable_streams_are_kept_by_session_and_track() {
        let mut book = UndecodableBook::default();
        let lost = decoding(&[(5, Some(Codec::H265)), (6, None)]);
        assert!(book.sample(1, &lost, seconds(0)).changed);
        // Another session with the same track is another stream.
        assert!(book.sample(2, &lost, seconds(0)).changed);
        // A sample of one session leaves the rows of the other alone.
        assert!(!book.sample(1, &lost, seconds(1)).changed);
        // A stream that is not watched any more leaves with its row.
        assert!(book.sample(1, &decoding(&[]), seconds(2)).changed);
        assert!(!book.sample(2, &lost, seconds(2)).changed);
        // Another codec than before is a change, and its wait starts over.
        let other = decoding(&[(5, Some(Codec::Av1))]);
        assert!(book.sample(2, &other, seconds(4)).changed);
        assert!(
            book.sample(2, &other, seconds(6)).overdue.is_empty(),
            "two seconds of AV1, not six of something"
        );
        assert_eq!(
            book.sample(2, &other, seconds(4) + UNDECODABLE_NOTICE_AFTER)
                .overdue,
            [(5, Codec::Av1)]
        );
        // A session that is gone is forgotten, with what it was told.
        book.keep_sessions(|session| session == 1);
        assert!(book.sample(2, &other, seconds(100)).changed);
    }

    #[test]
    fn the_streams_that_were_told_are_bounded() {
        let mut book = UndecodableBook::default();
        let count = u32::try_from(MAX_UNDECODABLE_REMEMBERED).expect("a small bound") + 8;
        for track in 0..count {
            let lost = decoding(&[(track, Some(Codec::H265))]);
            book.sample(1, &lost, seconds(0));
            assert_eq!(
                book.sample(1, &lost, UNDECODABLE_NOTICE_AFTER)
                    .overdue
                    .len(),
                1
            );
        }
        assert_eq!(book.told.len(), MAX_UNDECODABLE_REMEMBERED);
        assert_eq!(book.since.len(), 1, "only what the last sample lists");
    }
}

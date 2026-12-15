//! Pictures on the clock of their sound: lip sync for a watched stream
//! (`docs/rust-rewrite/08-client-design.md` section 5.2, "Sound and
//! pictures on one clock").
//!
//! The sound of a shared screen is played by the audio side of the client
//! behind a jitter buffer of its own; its pictures come through this
//! pipeline in a few milliseconds. Shown as they arrive, the pictures are
//! a tenth of a second ahead of what is heard. This module holds them
//! back until the sound captured with them is handed to the output
//! device.
//!
//! **The sound leads.** It cannot be stretched or held without being
//! heard; a picture can wait. So nothing here tells the sound anything:
//! the audio side says which capture moment it plays
//! ([`SoundClock`]), and the pictures are placed by that.
//!
//! ```text
//! reorder buffer ─► frame, in decode order ─► SoundSync::place ─► [held frames] ─► gate ─► decoder ─► slot
//!                    playout clock: its own time ──┘      ▲         at most SOUND_HOLD_MAX_FRAMES,
//!                    SoundClock: the sound's time ────────┘         SOUND_HOLD_MAX_US each
//! ```
//!
//! # Two timings
//!
//! - **Its own**: the time the ported playout clock picks
//!   (`parties_media::VideoPlayoutClock`: capture spacing behind a delay
//!   the size of the jitter). A stream without sound, a muted stream, a
//!   deafened viewer and a client without an output device have no
//!   [`SoundClock`] reading, and their pictures are placed exactly as
//!   before this module existed: a screen share is also used to point at
//!   things, and every millisecond shows in the pointer.
//! - **The sound's**: a picture captured at `c` reaches the picture slot
//!   when the sound captured at `c` is handed to the output device. The
//!   playout clock does not fit here and is not asked: the sound's own
//!   jitter buffer has already picked a delay, the pictures must not add
//!   theirs on top (they would come after the sound, which is noticed
//!   sooner than the other way round), and a clock that is fed by the
//!   audio device is even by itself. The playout clock goes on being fed,
//!   so that it is current when the sound stops.
//!
//! # From one to the other
//!
//! Where a picture is shown is `capture time + lag`. The lag moves
//! towards the timing that applies by at most a quarter of the time that
//! passes in the stream ([`SOUND_SLEW_DIVISOR`]): when sound starts,
//! stops, is muted or unmuted, the pictures take a few hundred
//! milliseconds to get there, running a little slow or fast (pictures a
//! frame apart are shown a frame and a quarter apart, or three quarters
//! of one). A picture is never shown before an older one and nothing
//! freezes. Across a still moment ([`SOUND_STILL_US`] between two
//! pictures) the lag goes where it belongs at once: nobody sees that.
//!
//! A sound is believed once two readings in a row agree on its timing
//! ([`SOUND_STEP_READINGS`](crate::limits::SOUND_STEP_READINGS)): one odd
//! reading must not send the pictures anywhere. A timing that asks for a
//! hold longer than [`SOUND_DOUBTED_HOLD_US`] is doubted on top of that,
//! and believed only once it has lasted for [`SOUND_HOLD_MAX_US`]: it is
//! what a source says that was not played for a while and plays sound it
//! had left from before the pause, for as long as its jitter buffer held
//! any. The audio side of this client throws such sound away
//! (`parties_audio::playback::PlaybackChain::forget_stream_sound`), after
//! a viewer who undeafened had the pictures drift towards the bound for
//! two frames; the rule here is for a clock that does not.
//!
//! The same slew follows the sound when its buffer moves: a frame left
//! out to shorten a queue (20 ms), a buffer that primed again.
//!
//! # Bounds
//!
//! - A frame is held for at most [`SOUND_HOLD_MAX_US`] after it arrived,
//!   and at most [`SOUND_HOLD_MAX_FRAMES`] frames are held. A sound
//!   further behind than that is not waited for: the pictures are shown
//!   at the bound, and counted
//!   ([`SoundSyncStats::hold_limited`](crate::stats::SoundSyncStats),
//!   [`SoundSyncStats::out_of_sync`](crate::stats::SoundSyncStats)).
//! - What is held is the encoded frame. It is handed to the decoder ahead
//!   of its moment by what decoding took lately, and the decode thread
//!   keeps the one decoded picture it is about to show for at most
//!   [`SOUND_PRESENT_WAIT_MAX_US`](crate::limits::SOUND_PRESENT_WAIT_MAX_US):
//!   no pool of a decoder is held up.
//! - A picture that arrives after its sound was played is shown at once.
//!   When its decoder is done more than a frame after that moment and a
//!   newer frame already waits, it is not shown
//!   ([`ReceiveDrop::LateForSound`](crate::stats::ReceiveDrop::LateForSound)).
//!
//! # How close
//!
//! On a steady path a picture reaches the slot within 20 ms of its sound
//! (measured on loopback: `parties-core`, `tests/stream_sound.rs`). What
//! is left is the wobble of a reading with the phase of the audio device
//! (smoothed, [`SOUND_SMOOTHING`]) and what a decode differs from the one
//! before. On an impaired path the sound's buffer moves and the pictures
//! follow at the slew; frames that needed a retransmission arrive after
//! their sound and are late by exactly that. Whatever the device does
//! with a sample after it took it is not known here: see
//! `parties_audio::stream_clock`.

use crate::clock::picture_after_sound_us;
use crate::limits::{
    SOUND_DOUBTED_HOLD_US, SOUND_HOLD_MAX_US, SOUND_LINGER_US, SOUND_SLEW_DIVISOR,
    SOUND_SLEW_MAX_INTERVAL_US, SOUND_SMOOTHING, SOUND_STALE_US, SOUND_STEP_READINGS,
    SOUND_STEP_US, SOUND_STILL_US,
};

/// The sound captured at one moment, and when it is handed to the output
/// device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoundReading {
    /// A moment of the sender's capture clock, the one the capture times
    /// of the pictures are read from, in samples at 48 kHz as the audio
    /// datagrams carry it ([`crate::clock::wire_samples`]); it wraps.
    pub capture_samples: u32,
    /// When the sound captured then is handed to the output device, on
    /// [`crate::clock`].
    pub at_us: i64,
}

/// Says which moment of a stream its sound plays. The audio side of the
/// client implements it for the sound of one watched stream; a receive
/// pipeline asks it for every frame
/// ([`ReceiveConfig::sound`](super::ReceiveConfig)).
pub trait SoundClock: Send + Sync + core::fmt::Debug {
    /// What the sound plays, or `None` while this viewer hears no sound
    /// of the stream: it has none, it is muted or turned down to nothing,
    /// the viewer is deafened, nothing is played at all, or its sender
    /// does not say when it was captured. Called on the router thread for
    /// every frame: it must not wait.
    fn reading(&self) -> Option<SoundReading>;
}

/// Where one frame was placed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    /// When to hand the frame to the decoder.
    pub release_us: i64,
    /// When its picture is meant to reach the picture slot.
    pub present_us: i64,
    /// When the sound captured with it is handed to the output device, as
    /// far as known when the frame arrived. `None`: the frame is placed
    /// by its own timing alone, and nothing is held or dropped for a
    /// sound.
    pub sound_us: Option<i64>,
    /// How long before this frame the one before it was captured, in
    /// microseconds, at most [`SOUND_SLEW_MAX_INTERVAL_US`]: what "a
    /// frame late" means for this picture. 0 for the first.
    pub interval_us: i64,
}

/// The capture clock of the pictures, unwrapped.
#[derive(Clone, Copy, Debug)]
struct CaptureClock {
    /// The capture time of the last frame as it was sent.
    last_ts_ms: u32,
    /// The same moment on a clock that does not wrap, in microseconds.
    last_us: i64,
}

/// A timing of the sound that is not believed yet.
#[derive(Clone, Copy, Debug)]
struct Pending {
    /// The sound captured at `c` would be handed over at `c + offset`.
    offset_us: i64,
    /// How many readings in a row agreed on it.
    agreeing: u32,
    /// When the first of them was read.
    since_us: i64,
}

/// Places the frames of one watched stream in time: by the sound while it
/// is heard, by the stream's own timing otherwise, and smoothly between
/// the two. See the [module documentation](self). A plain value: every
/// time and every reading is an argument.
#[derive(Clone, Debug, Default)]
pub struct SoundSync {
    capture: Option<CaptureClock>,
    /// The sound captured at `c` is handed to the device at `c + offset`,
    /// smoothed. `None`: no sound is heard.
    sound_offset_us: Option<i64>,
    /// A timing the last readings had that is [`SOUND_STEP_US`] off the
    /// estimate, or the first one.
    pending: Option<Pending>,
    /// When the sound was last read.
    heard_us: Option<i64>,
    /// A picture captured at `c` is shown at `c + lag`. `None`: the
    /// pictures are on their own timing.
    lag_us: Option<i64>,
    hold_us: i64,
    hold_limited: u64,
    engaged: u64,
}

impl SoundSync {
    /// A stream that has shown nothing and hears nothing.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            capture: None,
            sound_offset_us: None,
            pending: None,
            heard_us: None,
            lag_us: None,
            hold_us: 0,
            hold_limited: 0,
            engaged: 0,
        }
    }

    /// Whether the pictures are timed by the sound, the way there and
    /// back included.
    #[must_use]
    pub const fn following(&self) -> bool {
        self.lag_us.is_some()
    }

    /// How long the last frame was held after it arrived, in
    /// microseconds.
    #[must_use]
    pub const fn hold_us(&self) -> i64 {
        self.hold_us
    }

    /// Frames whose sound was more than [`SOUND_HOLD_MAX_US`] behind them.
    #[must_use]
    pub const fn hold_limited(&self) -> u64 {
        self.hold_limited
    }

    /// How often the pictures began to follow the sound.
    #[must_use]
    pub const fn engaged(&self) -> u64 {
        self.engaged
    }

    /// Places a frame that left the reorder buffer at `now_us`, in decode
    /// order. `capture_ts_ms` is its capture time as its header carries
    /// it, `own_us` the time its own timing shows it at (the playout
    /// clock's, never before `now_us`), `reading` what the sound plays
    /// right now, and `lead_us` how long a frame takes from its release
    /// to its picture.
    pub fn place(
        &mut self,
        capture_ts_ms: u32,
        own_us: i64,
        now_us: i64,
        reading: Option<SoundReading>,
        lead_us: i64,
    ) -> Placed {
        // The capture time on a clock that does not wrap, and how far the
        // frame before lies back.
        let (capture_us, step_us) = match self.capture {
            None => (i64::from(capture_ts_ms) * 1000, None),
            Some(clock) => {
                let step_us =
                    i64::from(capture_ts_ms.wrapping_sub(clock.last_ts_ms).cast_signed()) * 1000;
                (clock.last_us.saturating_add(step_us), Some(step_us))
            }
        };
        self.capture = Some(CaptureClock {
            last_ts_ms: capture_ts_ms,
            last_us: capture_us,
        });
        let interval_us = step_us.map_or(0, |step| step.clamp(0, SOUND_SLEW_MAX_INTERVAL_US));

        self.hear(capture_ts_ms, capture_us, now_us, reading);

        let own_lag = own_us.saturating_sub(capture_us);
        let arrival_lag = now_us.saturating_sub(capture_us);
        if self.sound_offset_us.is_none() && self.lag_us.is_none() {
            // Its own timing, as if there were no sound in the world.
            self.hold_us = own_us.saturating_sub(now_us);
            return Placed {
                release_us: own_us,
                present_us: own_us,
                sound_us: None,
                interval_us,
            };
        }

        // Where the lag belongs: on the sound, as far as a frame may be
        // held for it, or back on the stream's own timing.
        let target = match self.sound_offset_us {
            Some(offset) => {
                let bound = arrival_lag.saturating_add(SOUND_HOLD_MAX_US);
                if offset > bound {
                    self.hold_limited = self.hold_limited.saturating_add(1);
                }
                offset.clamp(arrival_lag.saturating_sub(SOUND_HOLD_MAX_US), bound)
            }
            None => own_lag,
        };
        let lag = match self.lag_us {
            // The pictures begin to follow the sound from where they are.
            None => {
                self.engaged = self.engaged.saturating_add(1);
                own_lag
            }
            Some(lag) => lag,
        };
        let distance = target.saturating_sub(lag);
        // A picture after a still moment, one without a picture before
        // it, and a lag nothing real explains (the sender's clock jumped)
        // go there at once; everything else moves by a share of the
        // stream's time.
        let at_once = step_us.is_none_or(|step| !(0..SOUND_STILL_US).contains(&step))
            || distance.abs() > SOUND_HOLD_MAX_US;
        let reach = if at_once {
            distance.abs()
        } else {
            interval_us / SOUND_SLEW_DIVISOR
        };
        let arrived = distance.abs() <= reach;
        let lag = lag.saturating_add(distance.clamp(-reach, reach));

        if self.sound_offset_us.is_none() && arrived {
            // Back on its own timing: from here on, as before.
            self.lag_us = None;
            self.hold_us = own_us.saturating_sub(now_us);
            return Placed {
                release_us: own_us,
                present_us: own_us,
                sound_us: None,
                interval_us,
            };
        }
        self.lag_us = Some(lag);
        // Never before it arrived, and never held past the bound.
        let present_us = capture_us
            .saturating_add(lag)
            .clamp(now_us, now_us.saturating_add(SOUND_HOLD_MAX_US));
        self.hold_us = present_us.saturating_sub(now_us);
        Placed {
            release_us: present_us.saturating_sub(lead_us.max(0)).max(now_us),
            present_us,
            sound_us: self
                .sound_offset_us
                .map(|offset| capture_us.saturating_add(offset)),
            interval_us,
        }
    }

    /// Takes what the sound plays into the estimate of its timing.
    fn hear(
        &mut self,
        capture_ts_ms: u32,
        capture_us: i64,
        now_us: i64,
        reading: Option<SoundReading>,
    ) {
        let fresh =
            reading.filter(|reading| now_us.saturating_sub(reading.at_us) <= SOUND_STALE_US);
        let Some(reading) = fresh else {
            // Nothing is heard right now. A buffer that primes again is
            // back in a moment; sound that ended is not.
            if self
                .heard_us
                .is_none_or(|heard| now_us.saturating_sub(heard) > SOUND_LINGER_US)
            {
                self.sound_offset_us = None;
                self.pending = None;
            }
            return;
        };
        self.heard_us = Some(now_us);
        // When the sound captured with this picture is handed over, as
        // this reading has it.
        let sound_us = reading.at_us.saturating_add(picture_after_sound_us(
            capture_ts_ms,
            reading.capture_samples,
        ));
        let raw = sound_us.saturating_sub(capture_us);
        let near = |other: i64| raw.saturating_sub(other).abs() <= SOUND_STEP_US;
        if let Some(offset) = self.sound_offset_us
            && near(offset)
        {
            // The wobble of a reading: smoothed away.
            self.pending = None;
            self.sound_offset_us =
                Some(offset.saturating_add(raw.saturating_sub(offset) / SOUND_SMOOTHING));
            return;
        }
        // Another timing than the estimate, or the first one: the sound's
        // buffer moved or the sound began, unless it is one odd reading.
        // Readings in a row that agree are believed.
        let (agreeing, since_us) = match self.pending {
            Some(pending) if near(pending.offset_us) => (pending.agreeing + 1, pending.since_us),
            _ => (1, now_us),
        };
        // A timing that would hold this picture for longer than
        // [`SOUND_DOUBTED_HOLD_US`] is doubted: it is what a source says
        // that was not played for a while and has sound from before
        // left. The mixes of this client throw such sound away
        // (`PlaybackChain::set_deafened`); whatever does not is over
        // within what a jitter buffer holds. So it is believed only once
        // it has lasted for [`SOUND_HOLD_MAX_US`]: then the sound is that
        // far behind for good, and the pictures go there, or to the
        // bound, where they are counted.
        let hold_us = raw.saturating_sub(now_us.saturating_sub(capture_us));
        let lasted = hold_us <= SOUND_DOUBTED_HOLD_US
            || now_us.saturating_sub(since_us) >= SOUND_HOLD_MAX_US;
        if agreeing >= SOUND_STEP_READINGS && lasted {
            self.pending = None;
            self.sound_offset_us = Some(raw);
        } else {
            self.pending = Some(Pending {
                offset_us: raw,
                agreeing,
                since_us,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clock::wire_samples;
    use crate::limits::SOUND_TOLERANCE_US;

    /// A stream of 50 pictures a second whose sender's capture clock is
    /// `SENDER_AHEAD_US` ahead of the viewer's clock (the two are not the
    /// same clock, and nothing may depend on it), whose pictures take
    /// `transit_us` to arrive and whose sound is handed to the device
    /// `sound_delay_us` after it was captured.
    struct Stream {
        sync: SoundSync,
        /// The viewer's clock at the next picture's capture.
        captured_at: i64,
        transit_us: i64,
        sound_delay_us: Option<i64>,
        /// Where the pictures were shown relative to their capture, on
        /// the viewer's clock.
        shown_after: Vec<i64>,
        placed: Vec<Placed>,
    }

    const SENDER_AHEAD_US: i64 = 7_654_321_000;
    const FRAME_US: i64 = 20_000;

    impl Stream {
        fn new(transit_us: i64, sound_delay_us: Option<i64>) -> Self {
            Self {
                sync: SoundSync::new(),
                captured_at: 1_000_000,
                transit_us,
                sound_delay_us,
                shown_after: Vec::new(),
                placed: Vec::new(),
            }
        }

        /// What the sound plays at `now`: the reading the audio worker
        /// last wrote, up to 10 ms old, for a time 20 ms ahead.
        fn reading(&self, now: i64) -> Option<SoundReading> {
            let delay = self.sound_delay_us?;
            let written = now - now.rem_euclid(10_000);
            let at_us = written + 20_000;
            // What is handed over then was captured `delay` before.
            Some(SoundReading {
                capture_samples: wire_samples(at_us - delay + SENDER_AHEAD_US),
                at_us,
            })
        }

        /// One more picture, placed as the playout clock of a quiet path
        /// would place it: on arrival.
        fn picture(&mut self) -> Placed {
            self.picture_after(FRAME_US)
        }

        fn picture_after(&mut self, interval_us: i64) -> Placed {
            self.captured_at += interval_us;
            let now = self.captured_at + self.transit_us;
            let capture_ts_ms = crate::clock::wire_ms(self.captured_at + SENDER_AHEAD_US);
            let reading = self.reading(now);
            let placed = self.sync.place(capture_ts_ms, now, now, reading, 0);
            assert!(placed.release_us >= now, "nothing is released in the past");
            assert!(placed.present_us >= placed.release_us);
            assert!(
                placed.present_us - now <= SOUND_HOLD_MAX_US,
                "held for {} us",
                placed.present_us - now
            );
            if let Some(last) = self.placed.last() {
                assert!(
                    placed.present_us >= last.present_us,
                    "a picture is not shown before an older one"
                );
            }
            self.shown_after.push(placed.present_us - self.captured_at);
            self.placed.push(placed);
            placed
        }

        fn pictures(&mut self, count: usize) {
            for _ in 0..count {
                self.picture();
            }
        }

        /// A stream whose pictures have got to the timing of its sound,
        /// with nothing recorded yet.
        fn settled(transit_us: i64, sound_delay_us: i64) -> Self {
            let mut stream = Self::new(transit_us, Some(sound_delay_us));
            stream.pictures(2 + ((sound_delay_us - transit_us).abs() * 4 / FRAME_US) as usize);
            stream.shown_after.clear();
            stream.placed.clear();
            stream
        }

        fn last_shown_after(&self) -> i64 {
            *self.shown_after.last().expect("a picture")
        }
    }

    #[test]
    fn without_sound_a_picture_is_placed_by_its_own_timing_alone() {
        let mut stream = Stream::new(4_000, None);
        for _ in 0..200 {
            let placed = stream.picture();
            // Released and shown when its own timing says, to the
            // microsecond, with no sound to wait or be dropped for.
            assert_eq!(placed.sound_us, None);
            assert_eq!(placed.release_us, placed.present_us);
            assert_eq!(stream.last_shown_after(), 4_000);
        }
        assert!(!stream.sync.following());
        assert_eq!(stream.sync.engaged(), 0);
        assert_eq!(stream.sync.hold_us(), 0);
    }

    #[test]
    fn with_sound_a_picture_is_shown_when_its_sound_is_played() {
        // The sound is 96 ms behind its capture, the pictures 4 ms: what
        // the loopback measurement found.
        let mut stream = Stream::settled(4_000, 96_000);
        stream.pictures(250);
        assert!(stream.sync.following());
        assert_eq!(stream.sync.engaged(), 1);
        for (shown_after, placed) in stream.shown_after.iter().zip(&stream.placed) {
            assert!(
                (shown_after - 96_000).abs() <= 1_000,
                "shown {shown_after} us after capture"
            );
            // The frame says when its sound plays: where it is shown.
            let sound_us = placed.sound_us.expect("the sound is heard");
            assert!((placed.present_us - sound_us).abs() <= 1_000);
        }
        // Held for the difference between the two delays.
        assert!((stream.sync.hold_us() - 92_000).abs() <= 1_000);
        assert_eq!(stream.sync.hold_limited(), 0);
    }

    #[test]
    fn a_frame_leaves_for_the_decoder_ahead_of_its_moment() {
        let mut stream = Stream::new(4_000, Some(96_000));
        stream.pictures(10);
        stream.captured_at += FRAME_US;
        let now = stream.captured_at + stream.transit_us;
        let reading = stream.reading(now);
        let ts = crate::clock::wire_ms(stream.captured_at + SENDER_AHEAD_US);
        let placed = stream.sync.place(ts, now, now, reading, 12_000);
        assert_eq!(placed.present_us - placed.release_us, 12_000);
        // A lead longer than the hold releases the frame now, not before.
        stream.captured_at += FRAME_US;
        let now = stream.captured_at + stream.transit_us;
        let reading = stream.reading(now);
        let ts = crate::clock::wire_ms(stream.captured_at + SENDER_AHEAD_US);
        let placed = stream.sync.place(ts, now, now, reading, 500_000);
        assert_eq!(placed.release_us, now);
    }

    #[test]
    fn sound_that_starts_moves_the_pictures_there_without_a_jump() {
        let mut stream = Stream::new(4_000, None);
        stream.pictures(50);
        // The sound starts: it is 96 ms behind, the pictures 4 ms.
        stream.sound_delay_us = Some(96_000);
        let from = stream.shown_after.len();
        stream.pictures(100);
        let moved = &stream.shown_after[from..];
        // One reading is not believed yet; from the second on the
        // pictures move from where they were, a quarter of a frame's time
        // per frame: 92 ms in 19 frames, 380 ms.
        assert_eq!(moved[0], 4_000, "one reading moves nothing");
        assert_eq!(moved[1], 4_000 + FRAME_US / SOUND_SLEW_DIVISOR);
        for pair in moved.windows(2) {
            let step = pair[1] - pair[0];
            assert!(
                (0..=FRAME_US / SOUND_SLEW_DIVISOR).contains(&step),
                "the timing moved by {step} us in one frame"
            );
        }
        let there = moved
            .iter()
            .position(|shown| (shown - 96_000).abs() <= 1_000)
            .expect("it gets there");
        assert!((18..=21).contains(&there), "after {there} frames");
        assert!(
            moved[there..]
                .iter()
                .all(|shown| (shown - 96_000).abs() <= 1_000)
        );
        // No picture waited longer than the delay itself, and the gap
        // between two pictures never grew beyond a frame and a quarter.
        let presents: Vec<i64> = stream.placed[from..]
            .iter()
            .map(|placed| placed.present_us)
            .collect();
        for pair in presents.windows(2) {
            assert!(pair[1] - pair[0] <= FRAME_US + FRAME_US / SOUND_SLEW_DIVISOR);
        }
    }

    #[test]
    fn sound_that_stops_lets_the_pictures_go_back_without_a_jump() {
        let mut stream = Stream::new(4_000, Some(96_000));
        stream.pictures(50);
        // Muted, deafened, ended: nothing is heard any more.
        stream.sound_delay_us = None;
        let from = stream.shown_after.len();
        stream.pictures(100);
        let moved = &stream.shown_after[from..];
        // For a moment nothing changes: a buffer that primes again must
        // not send the pictures away.
        let lingering = (SOUND_LINGER_US / FRAME_US) as usize;
        assert!(
            moved[..lingering - 1]
                .iter()
                .all(|shown| (shown - 96_000).abs() <= 1_000)
        );
        // Then back, a quarter of a frame's time per frame, and never a
        // picture before an older one (the helper checks that).
        for pair in moved.windows(2) {
            let step = pair[0] - pair[1];
            assert!(
                (0..=FRAME_US / SOUND_SLEW_DIVISOR).contains(&step),
                "the timing moved by {step} us in one frame"
            );
        }
        assert_eq!(stream.last_shown_after(), 4_000);
        assert!(!stream.sync.following());
        // Its own timing again, exactly: no sound to wait for.
        let placed = stream.picture();
        assert_eq!(placed.sound_us, None);
        assert_eq!(placed.release_us, placed.present_us);

        // And the sound comes back: the pictures follow it a second time.
        stream.sound_delay_us = Some(96_000);
        stream.pictures(60);
        assert!((stream.last_shown_after() - 96_000).abs() <= 1_000);
        assert_eq!(stream.sync.engaged(), 2);
    }

    #[test]
    fn a_short_gap_in_the_readings_changes_nothing() {
        let mut stream = Stream::settled(4_000, 96_000);
        stream.pictures(50);
        // The jitter buffer primes again: 200 ms without a reading.
        stream.sound_delay_us = None;
        stream.pictures(10);
        stream.sound_delay_us = Some(96_000);
        stream.pictures(50);
        assert!(
            stream
                .shown_after
                .iter()
                .all(|shown| (shown - 96_000).abs() <= 1_000)
        );
        assert_eq!(stream.sync.engaged(), 1);
    }

    #[test]
    fn a_stale_reading_is_no_sound() {
        let mut sync = SoundSync::new();
        // The audio worker stopped a second ago: its last reading stands.
        let reading = SoundReading {
            capture_samples: wire_samples(SENDER_AHEAD_US),
            at_us: 0,
        };
        for index in 0..50_i64 {
            let now = 1_000_000 + index * FRAME_US;
            let ts = crate::clock::wire_ms(now - 4_000 + SENDER_AHEAD_US);
            let placed = sync.place(ts, now, now, Some(reading), 0);
            assert_eq!(placed.sound_us, None);
            assert_eq!(placed.present_us, now);
        }
        assert!(!sync.following());
    }

    #[test]
    fn the_pictures_follow_a_sound_whose_buffer_moves() {
        let mut stream = Stream::new(4_000, Some(96_000));
        stream.pictures(50);
        // The buffer left out a frame: the sound is 20 ms less behind.
        stream.sound_delay_us = Some(76_000);
        let from = stream.shown_after.len();
        stream.pictures(50);
        let moved = &stream.shown_after[from..];
        // One odd reading moves nothing; two in a row are believed, and
        // the pictures get there at the slew: 20 ms in four frames.
        assert!((moved[0] - 96_000).abs() <= 1_000);
        let there = moved
            .iter()
            .position(|shown| (shown - 76_000).abs() <= 1_000)
            .expect("it gets there");
        assert!((4..=6).contains(&there), "after {there} frames");
        assert!(
            moved[there..]
                .iter()
                .all(|shown| (shown - 76_000).abs() <= 1_000)
        );
        // And it primed again, deeper: 60 ms more.
        stream.sound_delay_us = Some(136_000);
        stream.pictures(50);
        assert!((stream.last_shown_after() - 136_000).abs() <= 1_000);
        assert_eq!(stream.sync.engaged(), 1);
    }

    #[test]
    fn a_wobbling_reading_is_smoothed() {
        // The reading is up to 4 ms off, one way and the other.
        let mut stream = Stream::settled(4_000, 96_000);
        for index in 0..200 {
            stream.sound_delay_us = Some(96_000 + [4_000, -3_000, 1_000, -4_000, 2_000][index % 5]);
            stream.picture();
            assert!(
                (stream.last_shown_after() - 96_000).abs() <= 2_000,
                "shown {} us after capture",
                stream.last_shown_after()
            );
        }
    }

    #[test]
    fn a_sound_too_far_behind_is_not_waited_for() {
        // Stamps that say the sound is two seconds behind its pictures.
        let mut stream = Stream::new(4_000, Some(2_000_000));
        stream.pictures(140);
        // Such a timing is doubted: for 400 ms the pictures stay where
        // they are, as if it were sound from before a pause.
        let doubted = (SOUND_HOLD_MAX_US / FRAME_US) as usize;
        assert!(
            stream.shown_after[..doubted]
                .iter()
                .all(|shown| *shown == 4_000)
        );
        assert!(
            stream.placed[..doubted]
                .iter()
                .all(|placed| placed.sound_us.is_none())
        );
        // It lasted: the pictures move towards it as towards any sound,
        // and stop at the bound (the helper holds every picture to it),
        // 400 ms after they arrived, each of them counted.
        assert!(
            stream.shown_after[doubted + 85..]
                .iter()
                .all(|shown| *shown == 4_000 + SOUND_HOLD_MAX_US)
        );
        assert_eq!(stream.sync.hold_limited(), 140 - doubted as u64);
        assert_eq!(stream.sync.engaged(), 1);
        // Each says when its sound plays, so that it is counted as out
        // of sync when it is shown.
        let placed = stream.picture();
        let sound_us = placed.sound_us.expect("the sound is heard");
        assert!(sound_us - placed.present_us > SOUND_TOLERANCE_US);
    }

    #[test]
    fn sound_from_before_a_pause_moves_no_picture() {
        // What was measured when a deafened viewer heard again and the
        // mix still had sound from before: for some 60 ms the readings
        // agreed on a moment four seconds old, then the new sound came.
        let mut stream = Stream::settled(4_000, 96_000);
        stream.sound_delay_us = None;
        stream.pictures(200);
        assert!(!stream.sync.following());
        let from = stream.shown_after.len();
        stream.sound_delay_us = Some(4_096_000);
        stream.pictures(4);
        // Nothing of it is believed: the pictures are where they were,
        // none is held and none is counted.
        assert!(
            stream.shown_after[from..]
                .iter()
                .all(|shown| *shown == 4_000)
        );
        assert!(
            stream.placed[from..]
                .iter()
                .all(|placed| placed.sound_us.is_none() && placed.release_us == placed.present_us)
        );
        assert!(!stream.sync.following());
        assert_eq!(stream.sync.hold_limited(), 0);
        // The sound of now is believed at its second reading, and the
        // pictures go there from where they are.
        stream.sound_delay_us = Some(96_000);
        stream.picture();
        assert_eq!(stream.last_shown_after(), 4_000);
        stream.pictures(40);
        assert!((stream.last_shown_after() - 96_000).abs() <= 1_000);
        assert_eq!(stream.sync.hold_limited(), 0);
        assert_eq!(stream.sync.engaged(), 2);

        // The same while the pictures still follow the sound (a pause too
        // short for it to be forgotten, and a source that kept sound from
        // long before): they stay on the timing they have.
        let mut stream = Stream::settled(4_000, 96_000);
        stream.sound_delay_us = Some(1_096_000);
        stream.pictures(4);
        stream.sound_delay_us = Some(96_000);
        stream.pictures(20);
        assert!(
            stream
                .shown_after
                .iter()
                .all(|shown| (shown - 96_000).abs() <= 1_000)
        );
        assert_eq!(stream.sync.hold_limited(), 0);
    }

    #[test]
    fn a_deep_buffer_is_believed_once_it_has_lasted() {
        // A sound 350 ms behind its pictures: more than is believed at
        // once, less than the bound. A path that bad exists.
        let mut stream = Stream::new(4_000, Some(350_000));
        stream.pictures(120);
        let doubted = (SOUND_HOLD_MAX_US / FRAME_US) as usize;
        assert!(
            stream.shown_after[..doubted]
                .iter()
                .all(|shown| *shown == 4_000)
        );
        assert!((stream.last_shown_after() - 350_000).abs() <= 1_000);
        assert_eq!(stream.sync.hold_limited(), 0);
        // A sound 250 ms behind is believed like any other.
        let mut stream = Stream::new(4_000, Some(250_000));
        stream.pictures(3);
        assert!(stream.sync.following());
    }

    #[test]
    fn a_picture_that_arrives_after_its_sound_is_shown_at_once() {
        // The sound is 60 ms behind; the pictures take 100 ms.
        let mut stream = Stream::new(100_000, Some(60_000));
        stream.pictures(100);
        for (index, (shown_after, placed)) in
            stream.shown_after.iter().zip(&stream.placed).enumerate()
        {
            assert_eq!(*shown_after, 100_000, "on arrival");
            assert_eq!(placed.release_us, placed.present_us);
            // The first knows of no sound yet.
            if index == 0 {
                continue;
            }
            // 40 ms late, and it says so.
            let sound_us = placed.sound_us.expect("the sound is heard");
            assert!((placed.present_us - sound_us - 40_000).abs() <= 1_000);
        }
        // The path gets faster than the sound (frames still arrive in
        // their order): on the sound's time again.
        for _ in 0..6 {
            stream.transit_us -= 15_000;
            stream.picture();
        }
        assert_eq!(stream.transit_us, 10_000);
        stream.pictures(50);
        assert!((stream.last_shown_after() - 60_000).abs() <= 1_000);
    }

    #[test]
    fn a_still_moment_lets_the_timing_go_where_it_belongs_at_once() {
        let mut stream = Stream::new(4_000, None);
        stream.pictures(50);
        stream.sound_delay_us = Some(96_000);
        stream.picture();
        assert_eq!(stream.last_shown_after(), 4_000);
        // Nothing moved on the screen for half a second: the next picture
        // is on the sound's time.
        stream.picture_after(500_000);
        assert!((stream.last_shown_after() - 96_000).abs() <= 1_000);
    }

    #[test]
    fn the_capture_clocks_may_wrap() {
        // The millisecond clock of the pictures wraps after 49 days, the
        // sample clock of the sound after a day.
        for start in [
            i64::from(u32::MAX) * 1000 - 1_000_000,
            (i64::from(u32::MAX) + 1) * 1000 / 48 - 1_000_000,
        ] {
            let mut stream = Stream::new(4_000, Some(96_000));
            stream.captured_at = start - SENDER_AHEAD_US;
            stream.pictures(150);
            // Once they have got to the sound, across both wraps.
            assert!(
                stream.shown_after[30..]
                    .iter()
                    .all(|shown| (shown - 96_000).abs() <= 1_000),
                "{:?}",
                &stream.shown_after[40..60]
            );
        }
    }

    #[test]
    fn a_capture_clock_that_jumps_does_not_hold_the_pictures() {
        let mut stream = Stream::new(4_000, Some(96_000));
        stream.pictures(50);
        // The sender's clock starts over an hour back (its pictures and
        // its sound alike).
        stream.captured_at -= 3_600_000_000;
        let now_shift = 3_600_000_000;
        for index in 0..5 {
            stream.captured_at += FRAME_US;
            let now = stream.captured_at + now_shift + stream.transit_us;
            let ts = crate::clock::wire_ms(stream.captured_at + SENDER_AHEAD_US);
            let delay = 96_000;
            let reading = SoundReading {
                capture_samples: wire_samples(now + 20_000 - delay - now_shift + SENDER_AHEAD_US),
                at_us: now + 20_000,
            };
            let placed = stream.sync.place(ts, now, now, Some(reading), 0);
            // The first picture after the jump is shown as it arrives:
            // one reading that says something else is not believed. From
            // the second on the pictures are where the sound is, not held
            // at the bound and not on a slow way back from it.
            let held = placed.present_us - now;
            if index == 0 {
                assert_eq!(held, 0);
            } else {
                assert!((held - 92_000).abs() <= 1_000, "held for {held} us");
            }
        }
    }
}

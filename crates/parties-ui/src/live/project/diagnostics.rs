//! The diagnostics: from what the driver sampled
//! ([`DiagnosticsData`]) to the card of the watched stream, the card of a
//! share of the user and the overlay.
//!
//! Only what is on show is projected
//! ([`diagnostics_in_view`](super::super::route::diagnostics_in_view)), and
//! everything is read from the sample, not from the engine's newest
//! state: the numbers change once a second, with the sample. A value the
//! sample does not hold is a dash ([`UNKNOWN`]), never a zero: before the
//! first sample every reading of a card is one.

use parties_core::audio::Dropouts;
use parties_core::video::{FreezeCause, ReceiveDrop, ReceiveStats, SendDrop};
use parties_core::{ConnectionState, SentStream, ShareKind as VideoKind, ShareSound, VideoStream};

use super::super::diagnostics::{DiagnosticsData, Scope, Series, SessionSample};
use super::super::route::diagnostics_in_view;
use super::super::source::{PartyData, SessionSource, Sources};
use super::super::text;
use super::super::video::PictureSource;
use super::super::view::ViewState;
use super::share_limit::{self, ASKED_WINDOW, Facts};
use super::video::stream_source;
use crate::l10n::decimal;
use crate::model::{
    Diagnostics, FreezeKind, FreezeLine, GRAPH_FULL, Graph, Health, Overlay, Reading, ReadingGroup,
    ShareCard, SpeakerRow, StreamCard, StreamLine, UNKNOWN, UserId,
};
use crate::msg;

/// How far back the freezes of a card and of the overlay go: a minute, as
/// the graphs do.
const FREEZE_WINDOW_US: i64 = 60_000_000;

/// The least the full height of each kind of graph stands for.
const MIN_FPS: f32 = 30.0;
const MIN_BITS: f32 = 1_000_000.0;
const MIN_MILLIS: f32 = 50.0;
const MIN_SHARE: f32 = 0.05;

/// What the diagnostics show now: only what is on show.
pub(super) fn diagnostics(sources: &Sources, view: &ViewState) -> Diagnostics {
    let wish = diagnostics_in_view(view, sources);
    if !wish.any() {
        return Diagnostics::default();
    }
    let data = &sources.diagnostics;
    let front = view.front.and_then(|party| sources.session_of(party));
    let stream = front
        .filter(|_| wish.stream)
        .zip(view.stream)
        .and_then(|(session, shown)| {
            let stream = session.data.stream(shown.owner, shown.kind)?;
            Some(if stream.own {
                share_card(data, session, stream.kind)
            } else {
                watched_card(data, session, stream)
            })
        });
    let share = front
        .filter(|_| wish.share)
        .zip(view.share_diagnostics)
        .map(|(session, kind)| ShareCard {
            source: stream_source(kind),
            card: share_card(data, session, kind),
        });
    Diagnostics {
        stream,
        share,
        overlay: wish.overlay.then(|| overlay(data, sources, view)),
    }
}

// ---------------------------------------------------------------------
// Words and numbers
// ---------------------------------------------------------------------

fn count(value: u64) -> String {
    value.to_string()
}

fn known<T>(
    key: &'static str,
    label: &'static str,
    value: Option<T>,
    say: impl Fn(T) -> String,
) -> Reading {
    Reading::maybe(key, label, value.map(say))
}

fn size(width: u32, height: u32) -> Option<String> {
    (width > 0 && height > 0).then(|| format!("{width} \u{d7} {height}"))
}

fn on_off(on: bool) -> String {
    if on {
        msg::reading_on()
    } else {
        msg::reading_off()
    }
    .to_owned()
}

/// Bytes in whole kilobytes: "148 KB".
fn kilobytes(bytes: u64) -> String {
    msg::common_kilobytes(bytes.div_ceil(1024))
}

/// Bytes in whole megabytes: "182 MB".
fn megabytes(bytes: u64) -> String {
    msg::common_megabytes((bytes + 512 * 1024) / (1024 * 1024))
}

/// How a codec is named with where it runs: "NVDEC, hardware",
/// "OpenH264, software". The software AV1 decoder has no name of its own
/// and is "software".
fn codec_words(backend: &str, hardware: bool) -> String {
    if backend.eq_ignore_ascii_case("software") {
        msg::reading_software().to_owned()
    } else if hardware {
        msg::encoder_hardware(backend)
    } else {
        msg::encoder_software(backend)
    }
}

/// A backend in a line of the overlay: its name, or "software" for the
/// one that has none.
fn backend_word(backend: &'static str) -> &'static str {
    if backend.eq_ignore_ascii_case("software") {
        msg::reading_software()
    } else {
        backend
    }
}

/// A round number at or above `value` for the full height of a graph:
/// one, two or five times a power of ten, and at least `minimum`.
pub(in crate::live) fn round_top(value: f32, minimum: f32) -> f32 {
    let value = if value.is_finite() {
        value.max(minimum)
    } else {
        minimum
    };
    let value = f64::from(value).max(1e-6);
    let step = 10_f64.powf(value.log10().floor());
    // A value that is such a number already has it as its top: what the
    // arithmetic of the powers leaves over is not a reason for the next.
    let reached = value * (1.0 - 1e-6);
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|factor| step * factor)
        .find(|top| *top >= reached)
        .unwrap_or(step * 10.0) as f32
}

/// The full height of a graph of a frame rate: the next of the rates a
/// stream runs at, so that sixty frames a second fill the graph. A rate
/// that is a twentieth over one of them still has it as its top.
pub(in crate::live) fn frame_rate_top(value: f32) -> f32 {
    const RATES: [f32; 7] = [15.0, 30.0, 60.0, 120.0, 240.0, 480.0, 960.0];
    let value = if value.is_finite() { value } else { 0.0 };
    RATES
        .into_iter()
        .find(|rate| *rate >= MIN_FPS && *rate * 1.05 >= value)
        .unwrap_or(960.0)
}

/// What a graph counts in.
#[derive(Clone, Copy)]
enum Unit {
    /// Frames a second.
    Fps,
    /// Bits a second.
    Bits,
    Millis,
    /// A share of a whole, shown in percent.
    Share,
}

impl Unit {
    const fn minimum(self) -> f32 {
        match self {
            Self::Fps => MIN_FPS,
            Self::Bits => MIN_BITS,
            Self::Millis => MIN_MILLIS,
            Self::Share => MIN_SHARE,
        }
    }

    fn now(self, value: f32) -> String {
        match self {
            Self::Fps => format!("{}", value.round().max(0.0) as u32),
            Self::Bits => text::bitrate(f64::from(value)),
            Self::Millis => msg::common_milliseconds(value.round().max(0.0) as u32),
            Self::Share => text::percent(f64::from(value)),
        }
    }

    fn top(self, value: f32) -> String {
        match self {
            Self::Fps => msg::common_fps(value.round() as u32),
            Self::Bits => text::bitrate(f64::from(value)),
            Self::Millis => msg::common_milliseconds(value.round() as u32),
            Self::Share => msg::common_percent_spaced((value * 100.0).round() as u32),
        }
    }
}

/// A graph of `history`, with its full height at a round number at or
/// above `ceiling`, which is at least the largest of its values. `marks`
/// are the seconds to mark, where a value is not 0.
fn graph(
    key: &'static str,
    label: &'static str,
    unit: Unit,
    history: &[f32],
    ceiling: f32,
    marks: &[f32],
) -> Graph {
    let largest = history.iter().copied().fold(ceiling, f32::max);
    let top = match unit {
        Unit::Fps => frame_rate_top(largest),
        _ => round_top(largest, unit.minimum()),
    };
    Graph {
        key,
        label,
        now: history
            .last()
            .map_or_else(|| UNKNOWN.to_owned(), |value| unit.now(*value)),
        top: unit.top(top),
        samples: history
            .iter()
            .map(|value| {
                let share = (value / top).clamp(0.0, 1.0);
                (share * f32::from(GRAPH_FULL)).round() as u16
            })
            .collect(),
        // A mark for each sample, from the newest back: the two series
        // are as long as each other but for the first seconds.
        marks: if marks.is_empty() {
            Vec::new()
        } else {
            let missing = history.len().saturating_sub(marks.len());
            let skipped = marks.len().saturating_sub(history.len());
            core::iter::repeat_n(false, missing)
                .chain(marks.iter().skip(skipped).map(|mark| *mark > 0.0))
                .collect()
        },
    }
}

const fn freeze_kind(cause: FreezeCause) -> FreezeKind {
    match cause {
        FreezeCause::Sender => FreezeKind::Sender,
        FreezeCause::Network => FreezeKind::Network,
        FreezeCause::Lost => FreezeKind::Lost,
        FreezeCause::Decode => FreezeKind::Decode,
    }
}

/// Why the receive pipeline dropped a frame or a picture, in the window's
/// words, with the key of its reading.
fn receive_drop(reason: ReceiveDrop) -> (&'static str, &'static str) {
    match reason {
        ReceiveDrop::EventQueueFull => ("drop-event-queue-full", msg::drop_event_queue_full()),
        ReceiveDrop::AwaitingKeyframe => ("drop-awaiting-keyframe", msg::drop_awaiting_keyframe()),
        ReceiveDrop::Discontinuity => ("drop-discontinuity", msg::drop_discontinuity()),
        ReceiveDrop::BacklogTrimmed => ("drop-backlog-trimmed", msg::drop_backlog_trimmed()),
        ReceiveDrop::BacklogFlushed => ("drop-backlog-flushed", msg::drop_backlog_flushed()),
        ReceiveDrop::DecodeQueueFull => ("drop-decode-queue-full", msg::drop_decode_queue_full()),
        ReceiveDrop::DecodeFailed => ("drop-decode-failed", msg::drop_decode_failed()),
        ReceiveDrop::NoDecoder => ("drop-no-decoder", msg::drop_no_decoder()),
        ReceiveDrop::UnknownCodec => ("drop-unknown-codec", msg::drop_unknown_codec()),
        ReceiveDrop::PictureSuperseded => {
            ("drop-picture-superseded", msg::drop_picture_superseded())
        }
        ReceiveDrop::PictureQueueFull => {
            ("drop-picture-queue-full", msg::drop_picture_queue_full())
        }
        ReceiveDrop::LateForSound => ("drop-late-for-sound", msg::drop_late_for_sound()),
    }
}

/// Why the send pipeline dropped a frame, in the window's words, with the
/// key of its reading.
fn send_drop(reason: SendDrop) -> (&'static str, &'static str) {
    match reason {
        SendDrop::Pacing => ("drop-pacing", msg::drop_pacing()),
        SendDrop::TooSmall => ("drop-too-small", msg::drop_too_small()),
        SendDrop::Superseded => ("drop-superseded", msg::drop_superseded()),
        SendDrop::Admission => ("drop-admission", msg::drop_admission()),
        SendDrop::NoEncoder => ("drop-no-encoder", msg::drop_no_encoder()),
        SendDrop::Convert => ("drop-convert", msg::drop_convert()),
        SendDrop::EncodeFailed => ("drop-encode-failed", msg::drop_encode_failed()),
        SendDrop::EncoderSkipped => ("drop-encoder-skipped", msg::drop_encoder_skipped()),
        SendDrop::TooLarge => ("drop-too-large", msg::drop_too_large()),
        SendDrop::SendFailed => ("drop-send-failed", msg::drop_send_failed()),
        SendDrop::Refused => ("drop-refused", msg::drop_refused()),
        SendDrop::LimitHold => ("drop-limit-hold", msg::drop_limit_hold()),
    }
}

/// "12 s ago · 840 ms · network", with `whose` between the two when it is
/// said, and how many frames were missing for a freeze of lost frames.
fn freeze_text(
    age_us: i64,
    whose: Option<&str>,
    duration_us: i64,
    cause: FreezeCause,
    lost: u32,
) -> String {
    let mut line = msg::freeze_ago(age_us.max(0) / 1_000_000);
    if let Some(whose) = whose {
        line.push_str(" \u{b7} ");
        line.push_str(whose);
    }
    let what = if cause == FreezeCause::Lost && lost > 0 {
        msg::freeze_lost_frames(lost)
    } else {
        freeze_kind(cause).label().to_owned()
    };
    line.push_str(&format!(
        " \u{b7} {} \u{b7} {what}",
        text::whole_millis(duration_us)
    ));
    line
}

/// The session's sample, when there is one.
fn sampled<'a>(data: &'a DiagnosticsData, session: &SessionSource) -> Option<&'a SessionSample> {
    data.latest.as_deref()?.session(session.key.0)
}

/// The round trip of the session's connection in the sample.
fn round_trip(sample: Option<&SessionSample>) -> Option<String> {
    let link = sample?.link.link.as_ref()?;
    Some(text::whole_millis(
        i64::try_from(link.stats.rtt.as_micros()).unwrap_or(i64::MAX),
    ))
}

// ---------------------------------------------------------------------
// The card of a watched stream
// ---------------------------------------------------------------------

/// The sound of a stream: what became of its packets on the way, and what
/// its jitter buffer did with them.
fn sound_group(data: &DiagnosticsData, session: &SessionSource, track: u32) -> ReadingGroup {
    let sample = sampled(data, session);
    let counted = sample.and_then(|sample| sample.link.track(track));
    // The jitter buffers are those of the session that is played.
    let played = data
        .latest
        .as_deref()
        .filter(|sample| sample.played == Some(session.key.0))
        .and_then(|sample| sample.playout.source(track))
        .map(|source| source.stats);
    ReadingGroup::new("sound", msg::readings_sound())
        .with(known("packets", msg::reading_packets(), counted, |track| {
            count(track.received)
        }))
        .with(known("lost", msg::reading_lost(), counted, |track| {
            count(track.lost)
        }))
        .with(known(
            "concealed",
            msg::reading_concealed(),
            played,
            |stats| count(stats.concealed),
        ))
        .with(known("late", msg::reading_late(), played, |stats| {
            count(stats.late)
        }))
        .with(known("buffer", msg::reading_buffer(), played, |stats| {
            msg::common_milliseconds(stats.buffered_ms())
        }))
}

/// The freezes of the last minute of a stream: how many, the longest, and
/// the lines of the newest of them.
fn recent_freezes(
    stats: &ReceiveStats,
    whose: Option<&str>,
) -> (usize, i64, Vec<(i64, FreezeLine)>) {
    let recent: Vec<_> = stats
        .freeze_log
        .within(stats.at_us, FREEZE_WINDOW_US)
        .collect();
    let longest = recent
        .iter()
        .map(|freeze| freeze.duration_us)
        .max()
        .unwrap_or(0);
    let lines = recent
        .iter()
        .rev()
        .map(|freeze| {
            let age = stats.at_us.saturating_sub(freeze.at_us);
            (
                age,
                FreezeLine {
                    text: freeze_text(
                        age,
                        whose,
                        freeze.duration_us,
                        freeze.cause,
                        freeze.frames_lost,
                    ),
                    kind: freeze_kind(freeze.cause),
                },
            )
        })
        .collect();
    (recent.len(), longest, lines)
}

/// "No freezes in the last minute", or how many and the longest, and how
/// long the stream has been frozen when it is.
fn freeze_summary(stats: &ReceiveStats, recent: usize, longest_us: i64) -> (Health, String) {
    let mut summary = msg::freezes_last_minute(recent, &text::whole_millis(longest_us));
    if stats.frozen_for_us > 0 {
        summary.push_str(&format!(
            " \u{b7} {}",
            msg::freeze_now(decimal(stats.frozen_for_us as f64 / 1e6, 1))
        ));
        return (Health::Bad, summary);
    }
    (
        if recent == 0 {
            Health::Good
        } else {
            Health::Fair
        },
        summary,
    )
}

/// The card of a stream the user watches.
fn watched_card(
    data: &DiagnosticsData,
    session: &SessionSource,
    stream: &VideoStream,
) -> StreamCard {
    let sample = sampled(data, session);
    let watched = sample.and_then(|sample| sample.video.watched(stream.track_id));
    let stats = watched.map(|watched| watched.stats);
    let decoder = stats.and_then(|stats| stats.decoder);
    let hardware = watched.is_some_and(parties_core::WatchedStream::hardware);
    // What the window drew is counted at the moment of the sample, what
    // the decoder made when the pipeline last said so, up to half a second
    // before: no more pictures are shown than were made.
    let shown = sample.and_then(|sample| sample.shown.get(&stream.track_id));
    let drawn = shown
        .zip(stats)
        .map(|(shown, stats)| shown.drawn.min(stats.pictures_decoded));

    let mut picture = ReadingGroup::new("picture", msg::readings_picture())
        .with(Reading::maybe(
            "size",
            msg::reading_size(),
            stats
                .and_then(|stats| size(stats.width, stats.height))
                .or_else(|| size(stream.width, stream.height)),
        ))
        .with(known(
            "codec",
            msg::reading_codec(),
            decoder.map(|decoder| decoder.codec).or(stream.codec),
            |codec| text::codec_name(codec).to_owned(),
        ))
        .with(Reading::maybe(
            "decoder",
            msg::reading_decoder(),
            match (decoder, stats.and_then(|stats| stats.undecodable)) {
                (Some(decoder), _) => Some(codec_words(decoder.backend.name(), hardware)),
                (None, Some(_)) => Some(msg::reading_no_decoder().to_owned()),
                (None, None) => None,
            },
        ))
        .with(known(
            "source",
            msg::reading_shown_from(),
            shown.and_then(|shown| shown.from),
            |from| {
                match from {
                    PictureSource::GraphicsCard => msg::reading_graphics_card(),
                    PictureSource::Memory => msg::reading_from_memory(),
                }
                .to_owned()
            },
        ))
        // The two threads of the pipeline publish their numbers each on
        // its own, up to a quarter of a second apart: a picture that was
        // made is of a frame that arrived, whatever the older number says.
        .with(known("received", msg::reading_received(), stats, |stats| {
            count(stats.frames_received.max(stats.pictures_decoded))
        }))
        .with(known("decoded", msg::reading_decoded(), stats, |stats| {
            count(stats.pictures_decoded)
        }))
        .with(known("shown", msg::reading_shown(), drawn, count))
        .with(known("lost", msg::reading_lost(), stats, |stats| {
            count(stats.frames_lost)
        }))
        .with(known("dropped", msg::reading_dropped(), stats, |stats| {
            count(stats.drops.total())
        }));
    if let Some(stats) = &stats {
        for reason in ReceiveDrop::ALL {
            let dropped = stats.drops.get(reason);
            if dropped > 0 {
                let (key, label) = receive_drop(reason);
                picture = picture.with(Reading::new(key, label, count(dropped)));
            }
        }
    }
    let picture = picture
        .with(known(
            "keyframes",
            msg::reading_keyframes(),
            stats,
            |stats| count(stats.keyframes_received),
        ))
        .with(known(
            "requests",
            msg::reading_keyframe_requests(),
            stats,
            |stats| match stats.router.requests_paced {
                0 => msg::requests_sent(stats.router.requests_sent),
                paced => msg::requests_sent_held(stats.router.requests_sent, paced),
            },
        ));

    let timing = ReadingGroup::new("timing", msg::readings_timing())
        .with(known("jitter", msg::reading_jitter(), stats, |stats| {
            text::whole_millis(stats.router.jitter_us)
        }))
        .with(known(
            "delay",
            msg::reading_playout_delay(),
            stats,
            |stats| text::whole_millis(stats.router.playout_delay_us),
        ))
        .with(known("decode", msg::reading_decode(), stats, |stats| {
            msg::reading_mean_longest(
                &text::fine_millis(stats.decode_mean_us),
                &text::fine_millis(stats.decode_max_us),
            )
        }))
        // Only while the pictures are timed by the sound: how long after
        // it they come ("+"), or before it ("-").
        .with(known(
            "sync",
            msg::reading_sync(),
            stats.filter(|stats| stats.sound.following),
            |stats| text::signed_millis(stats.sound.offset_us),
        ));

    let network = ReadingGroup::new("network", msg::readings_network())
        .with(known("bitrate", msg::reading_bitrate(), stats, |stats| {
            text::bitrate(stats.bitrate_received_bps)
        }))
        // Of the frames of this stream since it was opened, the share
        // that was missing.
        .with(known("loss", msg::reading_loss(), stats, |stats| {
            let all = stats.frames_received.saturating_add(stats.frames_lost);
            text::percent(if all == 0 {
                0.0
            } else {
                stats.frames_lost as f64 / all as f64
            })
        }))
        .with(Reading::maybe(
            "rtt",
            msg::reading_rtt(),
            round_trip(sample),
        ));

    let mut groups = vec![picture];
    if let Some(track) = stream.audio_track {
        groups.push(sound_group(data, session, track));
    }
    groups.push(timing);
    groups.push(network);

    let scope = Scope::Watched(session.key.0, stream.track_id);
    let (health, summary, freezes) = match &stats {
        Some(stats) => {
            let (recent, longest, lines) = recent_freezes(stats, None);
            let (health, summary) = freeze_summary(stats, recent, longest);
            (
                health,
                summary,
                lines
                    .into_iter()
                    .take(StreamCard::MAX_FREEZES)
                    .map(|(_, line)| line)
                    .collect(),
            )
        }
        None => (Health::Good, msg::reading_none_yet().to_owned(), Vec::new()),
    };
    StreamCard {
        own: false,
        graphs: vec![
            graph(
                "fps",
                msg::reading_fps(),
                Unit::Fps,
                data.history(scope, Series::Fps),
                0.0,
                data.history(scope, Series::Frozen),
            ),
            graph(
                "bitrate",
                msg::reading_bitrate(),
                Unit::Bits,
                data.history(scope, Series::Bitrate),
                0.0,
                &[],
            ),
            graph(
                "delay",
                msg::reading_playout_delay(),
                Unit::Millis,
                data.history(scope, Series::Delay),
                0.0,
                &[],
            ),
            graph(
                "loss",
                msg::reading_frames_lost(),
                Unit::Share,
                data.history(scope, Series::FramesLost),
                0.0,
                &[],
            ),
        ],
        groups,
        health,
        summary,
        freezes,
    }
}

// ---------------------------------------------------------------------
// The card of a share of the user
// ---------------------------------------------------------------------

/// How the encoder of a share is named: "NVENC, hardware", and that it is
/// the software one after the hardware failed.
fn encoder_name(sent: &SentStream) -> Option<String> {
    let encoder = sent.stats.encoder?;
    Some(if sent.stats.software_fallback {
        msg::encoder_fell_back(encoder.backend.name())
    } else {
        codec_words(encoder.backend.name(), sent.hardware())
    })
}

/// How the picture of a share gets from the captured size to the encoded
/// one.
fn scaling(sent: &SentStream) -> Option<String> {
    let stats = &sent.stats;
    let captured = sent.captured?;
    if stats.width == 0 {
        return None;
    }
    Some(
        if stats.scaler_given_up {
            msg::scaling_given_up()
        } else if captured == (stats.width, stats.height) {
            msg::scaling_none()
        } else if stats.gpu_frames_scaled > 0 {
            msg::scaling_graphics_card()
        } else {
            msg::scaling_memory()
        }
        .to_owned(),
    )
}

/// The card of a share of the user: what is captured, encoded and sent.
fn share_card(data: &DiagnosticsData, session: &SessionSource, kind: VideoKind) -> StreamCard {
    let party = &session.data;
    let sample = sampled(data, session);
    let sent = sample.and_then(|sample| sample.video.sent(kind)).copied();
    let stats = sent.map(|sent| sent.stats);
    let share = party.shares.get(kind);
    let ceiling = sample
        .and_then(|sample| sample.video.ceiling(kind))
        .copied();
    let counters = sample.map(|sample| sample.video.counters);
    let rate =
        |fps: u32, bitrate_bps: u32| msg::reading_rate(fps, &text::bitrate(f64::from(bitrate_bps)));

    let encoder = ReadingGroup::new("encoder", msg::readings_encoder())
        .with(Reading::maybe(
            "size",
            msg::reading_size(),
            stats.and_then(|stats| size(stats.width, stats.height)),
        ))
        .with(Reading::maybe(
            "captured",
            msg::reading_captured(),
            sent.and_then(|sent| sent.captured)
                .and_then(|(width, height)| size(width, height)),
        ))
        .with(known(
            "codec",
            msg::reading_codec(),
            sent.and_then(|sent| sent.codec()),
            |codec| text::codec_name(codec).to_owned(),
        ))
        .with(Reading::maybe(
            "encoder",
            msg::reading_encoder(),
            sent.as_ref().and_then(encoder_name),
        ))
        // What the user set, what the roles leave of it, what the
        // refusals of the server leave of that, and what the encoder is
        // set to now: the connection may hold it below the ceiling. What
        // is sent is the bitrate of the network group.
        .with(known("target", msg::reading_asked(), share, |share| {
            rate(share.settings.fps, share.settings.bitrate_bps)
        }))
        // What the roles allow where the user shares, each value that
        // is a limit: without one the reading says "no limit", never the
        // largest number a limit can hold.
        .with(known("limit", msg::reading_role_limit(), share, |_| {
            share_limit::role_limits_words(&party.video_limits)
        }))
        .with(known(
            "ceiling",
            msg::reading_ceiling(),
            ceiling,
            |ceiling| rate(ceiling.fps, ceiling.bitrate_bps),
        ))
        .with(known(
            "encoder-rate",
            msg::reading_encoder_set_to(),
            stats,
            |stats| text::bitrate(f64::from(stats.controller.bitrate_bps)),
        ))
        .with(Reading::maybe(
            "scaling",
            msg::reading_scaling(),
            sent.as_ref().and_then(scaling),
        ));

    let mut frames = ReadingGroup::new("frames", msg::readings_frames())
        // The rate of the source before the pacer, beside the rate asked
        // for: a source below it is what holds the share back.
        .with(known(
            "source",
            msg::reading_from_the_source(),
            stats,
            |stats| msg::reading_fps_of(decimal(stats.fps_delivered, 0), stats.target_fps),
        ))
        // What the source delivered: what the pacer let through, less the
        // pictures sent again, and what it turned away.
        .with(known("captured", msg::reading_captured(), stats, |stats| {
            count(
                stats
                    .frames_paced
                    .saturating_sub(stats.frames_repeated)
                    .saturating_add(stats.drops.get(SendDrop::Pacing))
                    .saturating_add(stats.drops.get(SendDrop::TooSmall)),
            )
        }))
        .with(known("paced", msg::reading_paced_out(), stats, |stats| {
            count(stats.drops.get(SendDrop::Pacing))
        }))
        // The rhythm of the source, which says why it gives what it
        // gives: how much of the last second it moved and what the share
        // made of that time, how far apart its pictures come, how many
        // came right behind another one, how long they waited for the
        // capture, and how many changed next to nothing (a pointer, a
        // caret). A source that does not tell leaves a dash.
        .with(known("moving", msg::reading_moving(), stats, |stats| {
            msg::reading_moving_part(
                decimal(stats.moving_share.clamp(0.0, 1.0) * 100.0, 0),
                decimal(stats.fps_moving, 0),
            )
        }))
        .with(Reading::maybe(
            "rhythm",
            msg::reading_between_pictures(),
            stats
                .filter(|stats| stats.delivery.interval_p50_us > 0)
                .map(|stats| {
                    msg::reading_most_within(
                        &text::fine_millis(stats.delivery.interval_p50_us),
                        &text::fine_millis(stats.delivery.interval_p95_us),
                    )
                }),
        ))
        .with(known("close", msg::reading_within_4_ms(), stats, |stats| {
            count(stats.delivery.close)
        }))
        .with(Reading::maybe(
            "lag",
            msg::reading_picked_up_after(),
            stats.and_then(|stats| {
                let delivery = stats.delivery;
                Some(msg::reading_most_within(
                    &text::fine_millis(delivery.lag_p50_us?),
                    &text::fine_millis(delivery.lag_p95_us?),
                ))
            }),
        ))
        .with(Reading::maybe(
            "small",
            msg::reading_small_changes(),
            stats.and_then(|stats| stats.delivery.small).map(count),
        ))
        .with(known(
            "held",
            msg::reading_sent_at_the_deadline(),
            stats,
            |stats| count(stats.frames_held),
        ))
        .with(known(
            "submitted",
            msg::reading_to_the_encoder(),
            stats,
            |stats| count(stats.frames_submitted),
        ))
        .with(known("encoded", msg::reading_encoded(), stats, |stats| {
            count(stats.frames_encoded)
        }))
        .with(known("sent", msg::reading_sent(), stats, |stats| {
            count(stats.frames_sent)
        }))
        .with(known("dropped", msg::reading_dropped(), stats, |stats| {
            count(stats.drops.total())
        }));
    if let Some(stats) = &stats {
        for reason in SendDrop::ALL {
            let dropped = stats.drops.get(reason);
            if dropped > 0 {
                let (key, label) = send_drop(reason);
                frames = frames.with(Reading::new(key, label, count(dropped)));
            }
        }
    }
    let frames = frames
        .with(known(
            "keyframes",
            msg::reading_keyframes(),
            stats,
            |stats| count(stats.keyframes_sent),
        ))
        .with(known(
            "requests",
            msg::reading_keyframe_requests(),
            stats,
            |stats| match stats.keyframe_requests_coalesced {
                0 => count(stats.keyframe_requests),
                held => msg::requests_held(stats.keyframe_requests, held),
            },
        ))
        .with(known("encode", msg::reading_encode(), stats, |stats| {
            msg::reading_mean_longest(
                &text::fine_millis(stats.encode_mean_us),
                &text::fine_millis(stats.encode_max_us),
            )
        }));

    let network = ReadingGroup::new("network", msg::readings_network())
        .with(known("bitrate", msg::reading_bitrate(), stats, |stats| {
            text::bitrate(stats.bitrate_sent_bps)
        }))
        .with(known(
            "goodput",
            msg::reading_acknowledged(),
            stats,
            |stats| text::bitrate(f64::from(stats.controller.goodput_bps)),
        ))
        .with(known("queue", msg::reading_queue(), stats, |stats| {
            msg::common_milliseconds(stats.controller.queue_delay_ms)
        }))
        .with(known("flight", msg::reading_in_flight(), stats, |stats| {
            msg::reading_peak(
                &kilobytes(stats.controller.outstanding_bytes.max(0).unsigned_abs()),
                &kilobytes(stats.peak_outstanding_bytes.max(0).unsigned_abs()),
            )
        }))
        .with(known("loss", msg::reading_loss(), stats, |stats| {
            text::percent(stats.controller.loss_ratio)
        }))
        .with(Reading::maybe(
            "rtt",
            msg::reading_rtt(),
            stats
                .filter(|stats| stats.controller.rtt_us > 0)
                .map(|stats| text::whole_millis(i64::from(stats.controller.rtt_us)))
                .or_else(|| round_trip(sample)),
        ))
        .with(known(
            "decreases",
            msg::reading_decreases(),
            stats,
            |stats| count(u64::from(stats.controller.decreases)),
        ))
        // The party tells the one who shares how many watch.
        .with(known(
            "watching",
            msg::reading_watching(),
            party
                .stream(party.user_id, kind)
                .and_then(|stream| stream.viewers),
            |viewers| count(u64::from(viewers)),
        ));

    let mut groups = vec![encoder, frames, network];
    // A camera has no sound.
    if kind == VideoKind::Screen {
        groups.push(
            ReadingGroup::new("sound", msg::readings_sound())
                .with(known("state", msg::reading_state(), share, |share| {
                    match share.sound {
                        ShareSound::Off => msg::reading_off(),
                        ShareSound::Starting => msg::reading_starting(),
                        ShareSound::On => msg::reading_on(),
                        ShareSound::Unavailable(_) => msg::reading_unavailable(),
                    }
                    .to_owned()
                }))
                .with(known(
                    "packets",
                    msg::reading_packets_sent(),
                    counters,
                    |counters| count(counters.sound_packets_sent),
                ))
                .with(known(
                    "unsent",
                    msg::reading_not_sent(),
                    counters,
                    |counters| count(counters.sound_packets_unsent),
                )),
        );
    }

    let scope = Scope::Sent(session.key.0, kind);
    // The first thing that holds the share, from its source to its
    // viewers.
    let asked = data.history(scope, Series::SentRequests);
    let asked_lately = asked[asked.len().saturating_sub(ASKED_WINDOW)..]
        .iter()
        .sum::<f32>()
        .round() as u32;
    let (health, summary) = share_limit::what_limits(&Facts {
        kind,
        stats: stats.as_ref(),
        share: share.map(|share| &**share),
        ceiling: ceiling.as_ref(),
        limits: &party.video_limits,
        // The height that is captured, when the roles are why less of
        // it is sent.
        height_held: share
            .zip(sent.as_ref())
            .filter(|(share, sent)| share.height_held_by_roles(sent).is_some())
            .and_then(|(_, sent)| sent.captured)
            .map(|(_, height)| height),
        asked_lately,
    });
    StreamCard {
        own: true,
        graphs: vec![
            graph(
                "fps",
                msg::reading_fps(),
                Unit::Fps,
                data.history(scope, Series::SentFps),
                share.map_or(0.0, |share| share.applied.fps as f32),
                &[],
            ),
            graph(
                "bitrate",
                msg::reading_bitrate(),
                Unit::Bits,
                data.history(scope, Series::SentBitrate),
                0.0,
                &[],
            ),
            graph(
                "queue",
                msg::reading_queue(),
                Unit::Millis,
                data.history(scope, Series::Queue),
                0.0,
                &[],
            ),
            graph(
                "loss",
                msg::reading_loss(),
                Unit::Share,
                data.history(scope, Series::SentLoss),
                0.0,
                &[],
            ),
        ],
        groups,
        health,
        summary,
        freezes: Vec::new(),
    }
}

// ---------------------------------------------------------------------
// The overlay
// ---------------------------------------------------------------------

/// The session the overlay is about: the one whose room is played, else
/// the party in front, else the first there is.
fn overlay_session<'a>(
    data: &DiagnosticsData,
    sources: &'a Sources,
    view: &ViewState,
) -> Option<&'a SessionSource> {
    let played = data
        .latest
        .as_deref()
        .and_then(|sample| sample.played)
        .and_then(|key| sources.sessions.iter().find(|session| session.key.0 == key));
    played
        .or_else(|| view.front.and_then(|party| sources.session_of(party)))
        .or_else(|| sources.sessions.first())
}

/// "ivan · screen": whose stream, and what it is.
fn stream_name(party: &PartyData, user_id: u64, kind: VideoKind, own: bool) -> String {
    let who = if own {
        msg::diagnostics_you()
    } else {
        match party.member_name(user_id) {
            "" => msg::diagnostics_somebody(),
            name => name,
        }
    };
    let what = match kind {
        VideoKind::Screen => msg::diagnostics_screen(),
        VideoKind::Camera => msg::diagnostics_camera(),
    };
    format!("{who} \u{b7} {what}")
}

/// The format of a stream in a few words: "1440p AV1, NVDEC".
fn format_words(
    height: u32,
    codec: Option<parties_core::video::Codec>,
    backend: Option<&str>,
) -> String {
    let mut words = if height > 0 {
        format!("{height}p")
    } else {
        UNKNOWN.to_owned()
    };
    if let Some(codec) = codec {
        words.push(' ');
        words.push_str(text::codec_name(codec));
    }
    if let Some(backend) = backend {
        words.push_str(", ");
        words.push_str(backend);
    }
    words
}

fn overlay(data: &DiagnosticsData, sources: &Sources, view: &ViewState) -> Overlay {
    let session = overlay_session(data, sources, view);
    let party = session.map(|session| &session.data);
    let sample = session.and_then(|session| sampled(data, session));
    let link = sample.and_then(|sample| sample.link.link);
    let stats = link.map(|link| link.stats);
    let report = sample.and_then(|sample| sample.report.as_ref());
    let scope = Scope::Link(session.map_or(0, |session| session.key.0));
    let rate = |series| {
        data.now(scope, series)
            .map(|bits| text::bitrate(f64::from(bits)))
    };

    let connection = ReadingGroup::new("connection", msg::readings_connection())
        .with(Reading::maybe(
            "party",
            msg::reading_party(),
            session
                .and_then(|session| session.party)
                .map(|party| sources.party_name(party))
                .filter(|name| !name.is_empty()),
        ))
        .with(Reading::new(
            "state",
            msg::reading_state(),
            match party.map(|party| &party.connection) {
                Some(ConnectionState::Connected) => msg::reading_connected(),
                Some(ConnectionState::Reconnecting { .. }) => msg::reading_reconnecting(),
                Some(ConnectionState::Disconnected(_)) | None => msg::reading_not_connected(),
            },
        ))
        .with(known("address", msg::reading_address(), link, |link| {
            if link.remote.is_ipv6() {
                "IPv6"
            } else {
                "IPv4"
            }
            .to_owned()
        }))
        .with(known("rtt", msg::reading_rtt(), stats, |stats| {
            msg::reading_least(
                &text::whole_millis(i64::try_from(stats.rtt.as_micros()).unwrap_or(i64::MAX)),
                &text::whole_millis(i64::try_from(stats.min_rtt.as_micros()).unwrap_or(i64::MAX)),
            )
        }))
        .with(Reading::maybe(
            "down",
            msg::reading_down(),
            rate(Series::Down),
        ))
        .with(Reading::maybe("up", msg::reading_up(), rate(Series::Up)))
        .with(known(
            "loss-up",
            msg::reading_loss_up(),
            data.now(scope, Series::LossUp),
            |lost| text::percent(f64::from(lost)),
        ))
        .with(known(
            "loss-down",
            msg::reading_loss_down(),
            report,
            |report| text::percent(f64::from(report.loss_permille) / 1000.0),
        ))
        .with(known("window", msg::reading_window(), stats, |stats| {
            kilobytes(stats.congestion_window)
        }))
        .with(known(
            "bandwidth",
            msg::reading_bandwidth(),
            stats.and_then(|stats| stats.bandwidth_estimate),
            |bytes| text::bitrate(bytes as f64 * 8.0),
        ))
        .with(known("queued", msg::reading_queued(), link, |link| {
            msg::reading_datagrams(link.datagrams_queued)
        }))
        .with(known("mtu", msg::reading_datagram_size(), stats, |stats| {
            msg::reading_bytes(stats.current_mtu)
        }));

    let server = ReadingGroup::new("server", msg::readings_server_s_view())
        .with(known("rtt", msg::reading_rtt(), report, |report| {
            text::whole_millis(i64::from(report.srtt_us))
        }))
        .with(known(
            "queued",
            msg::reading_video_queued(),
            report,
            |report| {
                msg::reading_amount_of(
                    &kilobytes(report.video_outstanding_bytes),
                    &kilobytes(report.video_threshold_bytes),
                )
            },
        ))
        .with(known(
            "dropped",
            msg::reading_frames_dropped(),
            report,
            |report| count(report.video_frames_dropped),
        ))
        .with(known(
            "reset",
            msg::reading_streams_reset(),
            report,
            |report| count(report.video_streams_reset),
        ));

    // The microphone is one for all sessions; it runs while the user is
    // in a voice room.
    let in_room = party.is_some_and(PartyData::in_room);
    let voice = sample.filter(|_| in_room).map(|sample| sample.voice);
    let levels = data
        .latest
        .as_deref()
        .filter(|_| in_room)
        .map(|sample| sample.levels);
    let packets = |count: u64| msg::reading_packet_count(count);
    // What the devices lost: heard as crackle on the speakers, missing
    // from what the microphone sends.
    let dropouts = data
        .latest
        .as_deref()
        .filter(|_| in_room)
        .map(|sample| sample.playout.dropouts);
    let lost = |lost: Dropouts| match lost.count {
        0 => "0".to_owned(),
        times => msg::reading_dropouts(times, lost.lost_ms()),
    };
    let microphone = ReadingGroup::new("microphone", msg::readings_microphone())
        // A position between -60 dB and 0 dB, as the meter of the Voice
        // and audio page has it.
        .with(known("level", msg::reading_level(), levels, |levels| {
            msg::common_decibels(decimal(
                f64::from(-60.0 + 60.0 * levels.input.clamp(0.0, 1.0)),
                0,
            ))
        }))
        .with(known("gate", msg::reading_gate(), levels, |levels| {
            if levels.gate_open {
                msg::reading_gate_open()
            } else {
                msg::reading_gate_closed()
            }
            .to_owned()
        }))
        .with(known("sent", msg::reading_sent(), voice, |voice| {
            packets(voice.sent)
        }))
        .with(known(
            "overruns",
            msg::reading_overruns(),
            dropouts,
            |dropouts| lost(dropouts.capture),
        ))
        .with(known("unsent", msg::reading_not_sent(), voice, |voice| {
            packets(
                voice
                    .gate_dropped
                    .saturating_add(voice.evicted)
                    .saturating_add(voice.send_failed)
                    .saturating_add(voice.stale)
                    .saturating_add(voice.withheld),
            )
        }))
        .with(Reading::new(
            "echo",
            msg::reading_echo_cancellation(),
            on_off(sources.audio.settings.echo_cancellation),
        ))
        .with(Reading::new(
            "denoise",
            msg::reading_noise_suppression(),
            on_off(sources.audio.settings.noise_suppression),
        ));
    let voice_group = ReadingGroup::new("voice", msg::readings_voice_received())
        .with(known("received", msg::reading_received(), voice, |voice| {
            packets(voice.received)
        }))
        .with(known("lost", msg::reading_lost(), voice, |voice| {
            count(voice.lost)
        }))
        .with(known("late", msg::reading_late(), voice, |voice| {
            count(voice.late)
        }))
        .with(known(
            "dropped",
            msg::reading_not_played(),
            voice,
            |voice| {
                count(
                    voice
                        .muted
                        .saturating_add(voice.unplayed)
                        .saturating_add(voice.overflowed)
                        .saturating_add(voice.rate_limited)
                        .saturating_add(voice.unknown_sender)
                        .saturating_add(voice.malformed),
                )
            },
        ))
        .with(known(
            "dropouts",
            msg::reading_speaker_dropouts(),
            dropouts,
            |dropouts| lost(dropouts.playback),
        ));

    // Who is heard: the voices of the room, by name.
    let playout = data
        .latest
        .as_deref()
        .filter(|sample| {
            sample.played.is_some() && sample.played == session.map(|session| session.key.0)
        })
        .map(|sample| &sample.playout);
    let mut speakers: Vec<SpeakerRow> = sample
        .zip(party)
        .map(|(sample, party)| {
            sample
                .link
                .tracks
                .iter()
                .filter(|track| !track.stream)
                .map(|track| {
                    let played = playout
                        .and_then(|playout| playout.source(track.track_id))
                        .map(|source| source.stats);
                    let or_dash =
                        |value: Option<String>| value.unwrap_or_else(|| UNKNOWN.to_owned());
                    SpeakerRow {
                        user: UserId(track.user_id),
                        name: match party.member_name(track.user_id) {
                            "" => msg::diagnostics_somebody().to_owned(),
                            name => name.to_owned(),
                        },
                        packets: count(track.received),
                        lost: count(track.lost),
                        concealed: or_dash(played.map(|stats| count(stats.concealed))),
                        late: or_dash(played.map(|stats| count(stats.late))),
                        buffer: or_dash(
                            played.map(|stats| msg::common_milliseconds(stats.buffered_ms())),
                        ),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    speakers.sort_by(|a, b| a.name.cmp(&b.name).then(a.user.cmp(&b.user)));

    // Every stream sent and received, one line each, and their freezes.
    let mut streams = Vec::new();
    let mut freezes: Vec<(i64, FreezeLine)> = Vec::new();
    if let Some((sample, party)) = sample.zip(party) {
        for sent in &sample.video.sent {
            let stats = &sent.stats;
            let backend = stats
                .encoder
                .map(|encoder| backend_word(encoder.backend.name()));
            streams.push(StreamLine {
                name: stream_name(party, party.user_id, sent.kind, true),
                own: true,
                format: format_words(stats.height, sent.codec(), backend),
                text: format!(
                    "{} \u{b7} {} \u{b7} {} \u{b7} {}",
                    msg::common_fps(stats.fps_sent.round().max(0.0) as u32),
                    text::bitrate(stats.bitrate_sent_bps),
                    msg::stream_line_queue(stats.controller.queue_delay_ms),
                    msg::stream_line_dropped(stats.drops.total()),
                ),
                frozen: false,
            });
        }
        for watched in &sample.video.watched {
            let stats = &watched.stats;
            let name = stream_name(party, watched.user_id, watched.kind, false);
            let whose = party.member_name(watched.user_id);
            let (recent, _, lines) = recent_freezes(
                stats,
                Some(if whose.is_empty() {
                    msg::diagnostics_somebody()
                } else {
                    whose
                }),
            );
            freezes.extend(lines);
            let backend = stats
                .decoder
                .map(|decoder| backend_word(decoder.backend.name()));
            streams.push(StreamLine {
                name,
                own: false,
                format: format_words(stats.height, watched.codec(), backend),
                text: format!(
                    "{} \u{b7} {} \u{b7} {} \u{b7} {} \u{b7} {}",
                    msg::common_fps(stats.fps_decoded.round().max(0.0) as u32),
                    text::bitrate(stats.bitrate_received_bps),
                    msg::stream_line_delay(&text::whole_millis(stats.router.playout_delay_us)),
                    msg::stream_line_lost(stats.frames_lost),
                    msg::stream_line_freezes(recent),
                ),
                frozen: stats.frozen,
            });
        }
    }
    // The newest first, over all streams.
    freezes.sort_by_key(|(age, _)| *age);

    let down = data.history(scope, Series::Down);
    let up = data.history(scope, Series::Up);
    // The two directions share one height, so that they compare.
    let traffic = down.iter().chain(up).copied().fold(0.0, f32::max);
    Overlay {
        connection,
        server,
        graphs: vec![
            graph("down", msg::reading_down(), Unit::Bits, down, traffic, &[]),
            graph("up", msg::reading_up(), Unit::Bits, up, traffic, &[]),
            graph(
                "rtt",
                msg::reading_rtt(),
                Unit::Millis,
                data.history(scope, Series::Rtt),
                0.0,
                &[],
            ),
            graph(
                "loss",
                msg::reading_loss_up(),
                Unit::Share,
                data.history(scope, Series::LossUp),
                0.0,
                &[],
            ),
        ],
        microphone,
        voice: voice_group,
        speakers,
        streams,
        freezes: freezes
            .into_iter()
            .take(Overlay::MAX_FREEZES)
            .map(|(_, line)| line)
            .collect(),
        process: ReadingGroup::new("process", msg::readings_process()).with(known(
            "memory",
            msg::reading_memory(),
            data.latest.as_deref().and_then(|sample| sample.memory),
            megabytes,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_top_of_a_graph_is_a_round_number_at_or_above_its_values() {
        assert!((round_top(0.0, 30.0) - 50.0).abs() < 1e-3);
        assert!((round_top(59.7, 30.0) - 100.0).abs() < 1e-3);
        assert!((round_top(60.0, 60.0) - 100.0).abs() < 1e-3);
        assert!((round_top(8_200_000.0, 1_000_000.0) - 10_000_000.0).abs() < 1.0);
        assert!((round_top(0.012, 0.05) - 0.05).abs() < 1e-6);
        assert!((round_top(0.31, 0.05) - 0.5).abs() < 1e-6);
        assert!((round_top(f32::NAN, 50.0) - 50.0).abs() < 1e-3);
    }

    #[test]
    fn a_graph_scales_its_values_to_its_top_and_marks_from_the_newest_back() {
        let shown = graph(
            "fps",
            "fps",
            Unit::Fps,
            &[0.0, 25.0, 50.0, 61.0],
            0.0,
            &[0.0, 1.0],
        );
        assert_eq!(shown.top, "60 fps");
        assert_eq!(shown.now, "61");
        assert_eq!(shown.samples, [0, 417, 833, 1000]);
        // A rate well over sixty has the next one as its top.
        let fast = graph("fps", "fps", Unit::Fps, &[72.0], 0.0, &[]);
        assert_eq!(fast.top, "120 fps");
        assert_eq!(fast.samples, [600]);
        let slow = graph("fps", "fps", Unit::Fps, &[], 0.0, &[]);
        assert_eq!(slow.top, "30 fps");
        assert_eq!(shown.marks, [false, false, false, true]);
        // Without a value there is nothing to read.
        let empty = graph("loss", "loss", Unit::Share, &[], 0.0, &[]);
        assert_eq!(empty.now, UNKNOWN);
        assert_eq!(empty.top, "5 %");
        assert!(empty.samples.is_empty());
        assert!(empty.marks.is_empty());
    }

    #[test]
    fn a_freeze_is_a_line_with_what_it_was() {
        assert_eq!(
            freeze_text(12_400_000, None, 840_200, FreezeCause::Network, 0),
            "12 s ago \u{b7} 840 ms \u{b7} network"
        );
        assert_eq!(
            freeze_text(3_000_000, Some("ivan"), 250_000, FreezeCause::Lost, 12),
            "3 s ago \u{b7} ivan \u{b7} 250 ms \u{b7} lost frames (12)"
        );
        assert_eq!(
            freeze_text(0, None, 400_000, FreezeCause::Sender, 0),
            "0 s ago \u{b7} 400 ms \u{b7} sender"
        );
    }

    #[test]
    fn every_drop_has_its_own_words() {
        let mut keys: Vec<&str> = ReceiveDrop::ALL
            .into_iter()
            .map(|reason| receive_drop(reason).0)
            .chain(SendDrop::ALL.into_iter().map(|reason| send_drop(reason).0))
            .collect();
        let all = keys.len();
        keys.sort_unstable();
        keys.dedup();
        // "drop-…" keys of the two cards may be the same word; within a
        // card they are not.
        assert!(keys.len() >= all - 1, "{keys:?}");
        for reason in ReceiveDrop::ALL {
            assert!(receive_drop(reason).1.starts_with('\u{b7}'));
        }
        for reason in SendDrop::ALL {
            assert!(send_drop(reason).1.starts_with('\u{b7}'));
        }
    }
}

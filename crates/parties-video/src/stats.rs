//! The statistics of a stream, as plain data: what the stream's card of the
//! diagnostics overlay shows. A pipeline publishes them at most every
//! [`STATS_INTERVAL_US`](crate::limits::STATS_INTERVAL_US); reading them
//! never waits for the pipeline's threads beyond copying the last snapshot.

use parties_encdec::{Codec, DecoderInfo, EncoderInfo};
use parties_media::{VideoReceiveStats, VideoSendStats};

use crate::delivery::{DeliveryStats, moving_rate};
use crate::freeze::FreezeLog;
use crate::handover::HandoverStats;

/// Why the send pipeline dropped a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SendDrop {
    /// Captured earlier than the frame rate allows, and replaced by a
    /// newer capture before its deadline came (the pacer).
    Pacing,
    /// Smaller than [`MIN_ENCODE_DIMENSION`](crate::limits::MIN_ENCODE_DIMENSION).
    TooSmall,
    /// Replaced by a newer capture before the encoder took it.
    Superseded,
    /// Skipped by the send controller's admission: too much is outstanding.
    Admission,
    /// No encoder could be made.
    NoEncoder,
    /// The frame could not be scaled or converted for the encoder.
    Convert,
    /// The encoder failed on it.
    EncodeFailed,
    /// The encoder took it and gave nothing back: its rate control skipped
    /// it, or it is still inside. One that comes out late is no longer
    /// counted.
    EncoderSkipped,
    /// The encoded frame is longer than a frame stream may be.
    TooLarge,
    /// The transport could not send it (reported when it says so).
    SendFailed,
    /// The server refused it for a limit of the publisher's roles
    /// (reported when the transport says so).
    Refused,
    /// Skipped before the encoder, or come out of it late, while the
    /// pipeline holds after such a refusal ([`crate::refusal`]).
    LimitHold,
}

impl SendDrop {
    /// Every reason, in the order of [`SendDrops`].
    pub const ALL: [Self; 12] = [
        Self::Pacing,
        Self::TooSmall,
        Self::Superseded,
        Self::Admission,
        Self::NoEncoder,
        Self::Convert,
        Self::EncodeFailed,
        Self::EncoderSkipped,
        Self::TooLarge,
        Self::SendFailed,
        Self::Refused,
        Self::LimitHold,
    ];

    const fn index(self) -> usize {
        self as usize
    }
}

/// Frames dropped by the send pipeline, by reason, since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SendDrops([u64; SendDrop::ALL.len()]);

impl SendDrops {
    /// The count of one reason.
    #[must_use]
    pub const fn get(&self, reason: SendDrop) -> u64 {
        self.0[reason.index()]
    }

    /// Counts one more.
    pub const fn add(&mut self, reason: SendDrop) {
        self.0[reason.index()] = self.0[reason.index()].saturating_add(1);
    }

    /// Counts `count` more.
    pub const fn add_n(&mut self, reason: SendDrop, count: u64) {
        self.0[reason.index()] = self.0[reason.index()].saturating_add(count);
    }

    /// Counts one less: the frame was not dropped after all.
    pub const fn take_back(&mut self, reason: SendDrop) {
        self.0[reason.index()] = self.0[reason.index()].saturating_sub(1);
    }

    /// All reasons together.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.0.iter().fold(0_u64, |sum, n| sum.saturating_add(*n))
    }
}

/// Why the receive pipeline dropped a frame or a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ReceiveDrop {
    /// The router thread's event queue was full.
    EventQueueFull,
    /// A delta frame arrived while the decoder waited for a keyframe.
    AwaitingKeyframe,
    /// Queued frames thrown away at a discontinuity of the sequence.
    Discontinuity,
    /// Queued frames before the newest keyframe, dropped by the backlog
    /// rule.
    BacklogTrimmed,
    /// Queued frames thrown away because the backlog was too long or too
    /// old with no keyframe to jump to.
    BacklogFlushed,
    /// Queued frames thrown away because the decode queue reached
    /// [`DECODE_QUEUE_MAX_FRAMES`](crate::limits::DECODE_QUEUE_MAX_FRAMES).
    DecodeQueueFull,
    /// The decoder refused a frame (and the frames queued behind it).
    DecodeFailed,
    /// No decoder could be made.
    NoDecoder,
    /// A frame of a codec this library does not know.
    UnknownCodec,
    /// A picture replaced in the latest picture slot before anyone read it.
    PictureSuperseded,
    /// A picture pushed out of a full picture queue.
    PictureQueueFull,
    /// A picture of a stream that keeps time with its sound, decoded more
    /// than a frame after its sound was played while a newer frame
    /// waited: not shown ([`crate::receive::sound_sync`]).
    LateForSound,
}

impl ReceiveDrop {
    /// Every reason, in the order of [`ReceiveDrops`].
    pub const ALL: [Self; 12] = [
        Self::EventQueueFull,
        Self::AwaitingKeyframe,
        Self::Discontinuity,
        Self::BacklogTrimmed,
        Self::BacklogFlushed,
        Self::DecodeQueueFull,
        Self::DecodeFailed,
        Self::NoDecoder,
        Self::UnknownCodec,
        Self::PictureSuperseded,
        Self::PictureQueueFull,
        Self::LateForSound,
    ];

    const fn index(self) -> usize {
        self as usize
    }
}

/// How the pictures of a watched stream keep time with its sound
/// ([`crate::receive::sound_sync`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SoundSyncStats {
    /// Whether the pictures are timed by the sound right now, the time
    /// they take to move to its timing and back included. `false` for a
    /// stream without sound this viewer hears: its pictures are shown as
    /// soon as they can be.
    pub following: bool,
    /// How long the newest picture was held after it arrived, so that its
    /// sound could catch up, in microseconds.
    pub hold_us: i64,
    /// How long after its sound was handed to the output device a picture
    /// reached the picture slot, in microseconds, smoothed over the last
    /// pictures; negative when the pictures are first. 0 while the
    /// pictures follow no sound.
    pub offset_us: i64,
    /// Pictures that reached the slot more than
    /// [`SOUND_TOLERANCE_US`](crate::limits::SOUND_TOLERANCE_US) from
    /// their sound, since the start: the stream was out of sync for them.
    /// The pictures shown while the timing moves count, and those that
    /// were not held for a sound further away than the bound.
    pub out_of_sync: u64,
    /// Pictures whose sound was more than
    /// [`SOUND_HOLD_MAX_US`](crate::limits::SOUND_HOLD_MAX_US) behind
    /// them: they were held for that long and no longer.
    pub hold_limited: u64,
    /// How often the pictures began to follow the sound: once when it
    /// starts, and again after every time it stopped being heard.
    pub engaged: u64,
}

/// Frames and pictures dropped by the receive pipeline, by reason, since it
/// started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ReceiveDrops([u64; ReceiveDrop::ALL.len()]);

impl ReceiveDrops {
    /// The count of one reason.
    #[must_use]
    pub const fn get(&self, reason: ReceiveDrop) -> u64 {
        self.0[reason.index()]
    }

    /// Counts one more.
    pub const fn add(&mut self, reason: ReceiveDrop) {
        self.add_n(reason, 1);
    }

    /// Counts `count` more.
    pub const fn add_n(&mut self, reason: ReceiveDrop, count: u64) {
        self.0[reason.index()] = self.0[reason.index()].saturating_add(count);
    }

    /// All reasons together.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.0.iter().fold(0_u64, |sum, n| sum.saturating_add(*n))
    }

    /// Adds every count of `other`.
    pub fn merge(&mut self, other: &Self) {
        for (mine, theirs) in self.0.iter_mut().zip(other.0) {
            *mine = mine.saturating_add(theirs);
        }
    }
}

/// The statistics of a send pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SendStats {
    /// When the snapshot was taken ([`crate::clock::now_us`]).
    pub at_us: i64,
    /// The size frames are encoded at, 0 by 0 before the first.
    pub width: u32,
    /// See [`width`](Self::width).
    pub height: u32,
    /// The frame rate asked for: the ceiling of the frame rate.
    pub target_fps: u32,
    /// The bitrate asked for, in bits per second: the ceiling the send
    /// controller adapts below
    /// ([`SendHandle::set_target_bitrate`](crate::SendHandle::set_target_bitrate)).
    pub target_bitrate_bps: u32,
    /// Frames per second the source delivered, before the pacer: what a
    /// screen composed and the capture handed over. Below the frame rate
    /// asked for, the source is what holds the share back (a picture that
    /// changes less often, or a capture that delivers too few).
    pub fps_delivered: f64,
    /// Frames per second the pacer let through toward the encoder: never
    /// more than the frame rate asked for.
    pub fps_captured: f64,
    /// Frames per second the pacer let through, counted over the part of
    /// the last window in which the source moved
    /// ([`moving_share`](Self::moving_share)): what the share makes of a
    /// source while it gives pictures. At the frame rate asked for while
    /// [`fps_captured`](Self::fps_captured) is below it, the share is as
    /// fast as its source: the rest of the time there was nothing new to
    /// send. 0 when the source moved for less than a tenth of the window
    /// ([`MIN_MOVING_SHARE`](crate::delivery::MIN_MOVING_SHARE)).
    pub fps_moving: f64,
    /// The part of the last window in which the source moved, from 0 to
    /// 1: all of it less the gaps longer than
    /// [`STILL_GAP_US`](crate::delivery::STILL_GAP_US) between two frames
    /// of the source.
    pub moving_share: f64,
    /// The rhythm of the source's deliveries ([`crate::delivery`]).
    pub delivery: DeliveryStats,
    /// Frames per second handed to the transport.
    pub fps_sent: f64,
    /// Bits per second handed to the transport, stream headers included.
    pub bitrate_sent_bps: f64,
    /// The encoder in use, if there is one.
    pub encoder: Option<EncoderInfo>,
    /// Whether the encoder came from the software codecs after the
    /// hardware failed.
    pub software_fallback: bool,
    /// Encoders made since the start (the first included).
    pub encoders_created: u64,
    /// Frames the source delivered since the start, before the pacer.
    pub frames_delivered: u64,
    /// Frames the pacer let through to the encoder: what the source
    /// delivered, less what came faster than the frame rate allows
    /// ([`SendDrop::Pacing`]) or too small ([`SendDrop::TooSmall`]) and
    /// the one it holds for its deadline, plus the pictures sent again
    /// while the source stood still
    /// ([`frames_repeated`](Self::frames_repeated)).
    pub frames_paced: u64,
    /// Of those, the pictures of a source that stood still, sent again so
    /// that a viewer who joins gets one.
    pub frames_repeated: u64,
    /// Frames that came before their time, were held, and went on at the
    /// deadline because nothing newer had come ([`crate::pacing`]). They
    /// are among [`frames_paced`](Self::frames_paced).
    pub frames_held: u64,
    /// How often the pacer re-anchored its deadline: the source gave
    /// nothing for more than two frame intervals, and the frames of that
    /// hole are not made up for.
    pub pacer_stalls: u64,
    /// Frames handed to the encoder: what the pacer let through, less
    /// what was dropped before it (superseded by a newer frame, turned
    /// away by admission, on hold, not scaled, without an encoder).
    pub frames_submitted: u64,
    /// Frames the encoder produced.
    pub frames_encoded: u64,
    /// Frames handed to the transport.
    pub frames_sent: u64,
    /// Keyframes among them.
    pub keyframes_sent: u64,
    /// Keyframe requests of viewers that arrived.
    pub keyframe_requests: u64,
    /// Those that were dropped by the cooldown.
    pub keyframe_requests_coalesced: u64,
    /// How often the pipeline began to hold because the server refused its
    /// frames for a limit ([`crate::refusal`]): one per run of refused
    /// frames, each answered with one keyframe.
    pub refusal_episodes: u64,
    /// Whether the pipeline holds now: nothing is sent until the hold is
    /// over.
    pub holding: bool,
    /// Frames dropped, by reason.
    pub drops: SendDrops,
    /// The mean encode time of the last window, in microseconds.
    pub encode_mean_us: i64,
    /// The longest encode of the last window, in microseconds.
    pub encode_max_us: i64,
    /// How long the frames took from their capture to the transport, less
    /// what they waited for the source ([`crate::handover`]). With the drops this says what holds a share:
    /// long times and [`SendDrop::Superseded`] are a computer that is too
    /// busy for it, [`SendDrop::Admission`] is the connection,
    /// [`SendDrop::Refused`] and [`SendDrop::LimitHold`] the server.
    pub handover: HandoverStats,
    /// The send controller's own view: adapted bitrate, outstanding bytes,
    /// round-trip time, queueing delay, goodput, loss.
    pub controller: VideoSendStats,
    /// The most bytes that were outstanding at once since the start.
    pub peak_outstanding_bytes: i64,
    /// Frames scaled on the GPU by the source's scaler
    /// ([`crate::scale`]).
    pub gpu_frames_scaled: u64,
    /// The GPU memory the scaler's targets hold now, in bytes.
    pub scaler_memory_bytes: u64,
    /// Whether a scaler was given and given up (it could not be made, or
    /// failed too often): frames on the GPU go at their captured size.
    pub scaler_given_up: bool,
}

impl SendStats {
    /// Over the time since `before`, an earlier snapshot of the same
    /// share: the part of it in which the source moved, from 0 to 1, and
    /// the frames per second the pacer let through over that part alone
    /// ([`moving_rate`]). What [`moving_share`](Self::moving_share) and
    /// [`fps_moving`](Self::fps_moving) are of the last window, for a
    /// longer time: the ten seconds between two lines of a log.
    #[must_use]
    pub fn moving_since(&self, before: &Self) -> (f64, f64) {
        moving_rate(
            self.at_us.saturating_sub(before.at_us),
            self.delivery
                .still_us
                .saturating_sub(before.delivery.still_us),
            self.frames_paced.saturating_sub(before.frames_paced),
        )
    }
}

/// The statistics of a receive pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReceiveStats {
    /// When the snapshot was taken ([`crate::clock::now_us`]).
    pub at_us: i64,
    /// The size of the last picture, 0 by 0 before the first.
    pub width: u32,
    /// See [`width`](Self::width).
    pub height: u32,
    /// Complete frames per second that arrived.
    pub fps_received: f64,
    /// Pictures per second the decoder produced.
    pub fps_decoded: f64,
    /// Bits per second of the frames that arrived (payloads).
    pub bitrate_received_bps: f64,
    /// The decoder in use, if there is one.
    pub decoder: Option<DecoderInfo>,
    /// Whether the vendor GPU decoders are off for this stream after a lost
    /// device.
    pub hardware_disabled: bool,
    /// Decoders made since the start.
    pub decoders_created: u64,
    /// Complete frames that arrived.
    pub frames_received: u64,
    /// Keyframes among them.
    pub keyframes_received: u64,
    /// Pictures decoded.
    pub pictures_decoded: u64,
    /// Frames whose payload had to be copied into the decoder's buffer
    /// (`parties-encdec` takes an owned `Vec`; see
    /// [`crate::receive`]).
    pub payload_copies: u64,
    /// Pictures a hardware decoder handed out in system memory: each was
    /// copied off the graphics card once
    /// (`docs/architecture/02-target-architecture.md` section 10). The rest
    /// of a hardware decoder's pictures stayed on the card.
    pub host_copies: u64,
    /// Decode errors since the start, a lost device not counted (that one
    /// shows as [`hardware_disabled`](Self::hardware_disabled)).
    pub decode_failures: u64,
    /// Backends left out for this stream because they could not be made
    /// or kept failing ([`crate::receive`]).
    pub decoders_excluded: u64,
    /// The codec of the stream when no decoder of it can be made on this
    /// machine: the last selection for it made nothing (every backend
    /// failed, or was left out after failing). The stream cannot be shown
    /// until its publisher switches to another codec, or a decoder can be
    /// made again at a later keyframe ([`crate::receive`]). `None` while
    /// it decodes, and before its first keyframe.
    pub undecodable: Option<Codec>,
    /// Frames and pictures dropped, by reason.
    pub drops: ReceiveDrops,
    /// The router's counters: frames delivered, keyframe requests sent and
    /// paced, the playout delay.
    pub router: VideoReceiveStats,
    /// The mean decode time of the last window, in microseconds.
    pub decode_mean_us: i64,
    /// The longest decode of the last window, in microseconds.
    pub decode_max_us: i64,
    /// The mean time from capture to picture of the last window, in
    /// microseconds, on the sender's clock as the header carries it. Only
    /// meaningful when sender and receiver share a clock (tests) or after
    /// the engine corrects for the offset.
    pub latency_mean_us: i64,
    /// Freezes (gaps of at least [`FREEZE_US`](crate::limits::FREEZE_US)
    /// between pictures) that ended.
    pub freezes: u64,
    /// The longest of them, in microseconds.
    pub longest_freeze_us: i64,
    /// Whether the stream is frozen now.
    pub frozen: bool,
    /// How long the stream has shown nothing new, in microseconds, while
    /// it is frozen; 0 otherwise.
    pub frozen_for_us: i64,
    /// Frames that were missing from the sequence since the start: the
    /// gaps in the numbers of the frames that reached the decoder. The
    /// server dropped them for this viewer, or their streams were reset.
    pub frames_lost: u64,
    /// The last freezes with what each was: the sender, the network, lost
    /// frames or the decoder ([`crate::freeze`]). A pause of a picture
    /// that stands still is in [`freezes`](Self::freezes) and not here
    /// while it is shorter than
    /// [`SENDER_FREEZE_US`](crate::limits::SENDER_FREEZE_US).
    pub freeze_log: FreezeLog,
    /// How the pictures keep time with the sound of the stream.
    pub sound: SoundSyncStats,
}

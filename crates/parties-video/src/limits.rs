//! Every queue, pool, buffer and rate of the crate, with what happens when
//! it is reached (`docs/architecture/02-target-architecture.md` section 10,
//! "Every buffer has an owner and a bound").
//!
//! The bounds of the flow control live with it in `parties-media`
//! (the reorder buffer: [`parties_media::REORDER_MAX_HELD_FRAMES`] frames and
//! [`parties_media::REORDER_MAX_BYTES`]; the playout queue:
//! [`parties_media::MAX_PENDING_FRAMES`]) and those of the codecs in
//! `parties-encdec` ([`parties_encdec::limits`]). The ones here are the
//! pipelines' own.
//!
//! | Bound | Value | When it is reached |
//! |---|---|---|
//! | [`CAPTURE_SLOT_FRAMES`] | 1 | The newer captured frame replaces the older one, which is counted as [`SendDrop::Superseded`](crate::stats::SendDrop::Superseded) |
//! | [`MIN_FPS`], [`MAX_FPS`] | 1, 120 | A requested frame rate outside is clamped |
//! | [`MIN_ENCODE_DIMENSION`] | 64 | A smaller encode size is raised to it; a captured frame smaller than it is dropped as [`SendDrop::TooSmall`](crate::stats::SendDrop::TooSmall) |
//! | [`ENCODE_TICK`] | 10 ms | The encode thread wakes at least this often to tick the send controller |
//! | [`ENCODER_REINIT_MIN_INTERVAL_US`] | 2 s | An encoder that asks to be made anew for a bitrate change waits until then |
//! | [`ENCODER_RETRY_INTERVAL_US`] | 1 s | After a failed encoder creation, frames are dropped ([`SendDrop::NoEncoder`](crate::stats::SendDrop::NoEncoder)) until then |
//! | [`MAX_CONSECUTIVE_ENCODE_FAILURES`] | 10 | The encoder is dropped and made anew from the software codecs |
//! | [`SCALE_POOL_TARGETS`](crate::scale::SCALE_POOL_TARGETS), [`MAX_CONSECUTIVE_SCALE_FAILURES`](crate::scale::MAX_CONSECUTIVE_SCALE_FAILURES) | 4, 10 | The GPU scaler writes its oldest target again; the scaler is given up and frames on the GPU go at their captured size ([`crate::scale`]) |
//! | [`PREVIEW_MAX_WIDTH`](crate::preview::PREVIEW_MAX_WIDTH) x [`PREVIEW_MAX_HEIGHT`](crate::preview::PREVIEW_MAX_HEIGHT), [`PREVIEW_MAX_FPS`](crate::preview::PREVIEW_MAX_FPS) | 1280 x 720, 120 | The user's own preview of a capture on the GPU is read back no larger, and at the frame rate of its share, which is never more ([`crate::preview`]) |
//! | [`PREVIEW_READBACK_SLOTS`](crate::preview::PREVIEW_READBACK_SLOTS), [`PREVIEW_POOL_BUFFERS`](crate::preview::PREVIEW_POOL_BUFFERS) | 4, 3 | A frame is not submitted while every staging buffer waits for the GPU; a read-back picture is dropped while every buffer of the pool is out; both counted ([`PreviewStats`](crate::preview::PreviewStats)) |
//! | [`REFUSAL_HOLD_US`](crate::refusal::REFUSAL_HOLD_US), [`REFUSAL_HOLD_MAX_US`](crate::refusal::REFUSAL_HOLD_MAX_US), [`REFUSAL_PROBE_US`](crate::refusal::REFUSAL_PROBE_US) | 1 s, 4 s, 2 s | After the server refused a frame for a limit nothing is sent for the hold ([`SendDrop::LimitHold`](crate::stats::SendDrop::LimitHold)), then one keyframe; a refusal within the probe time after it doubles the next hold, up to the longest |
//! | [`RECEIVE_EVENT_QUEUE`] | 512 | A transport event beyond it is dropped and counted ([`ReceiveDrop::EventQueueFull`](crate::stats::ReceiveDrop::EventQueueFull)); the reorder buffer then sees a gap |
//! | [`ROUTER_TICK_US`] | 5 ms | How often the router expires gaps and retries keyframe requests |
//! | [`ROUTER_POLL_STEP`] | 1 ms | The longest the router thread sleeps while a deadline is near |
//! | [`DECODE_BACKLOG_WARNING_FRAMES`], [`DECODE_BACKLOG_HARD_LIMIT_FRAMES`], [`DECODE_BACKLOG_MAX_AGE_US`] | 10, 60, 500 ms | The decode backlog rules ([`decode_backlog`](crate::receive::decode_backlog)) |
//! | [`DECODE_QUEUE_MAX_FRAMES`] | 120 | The queue is flushed and a keyframe is requested ([`ReceiveDrop::DecodeQueueFull`](crate::stats::ReceiveDrop::DecodeQueueFull)) |
//! | [`SOUND_HOLD_MAX_US`], [`SOUND_HOLD_MAX_FRAMES`] | 400 ms, 64 | A frame waits no longer for its sound, and no more frames wait at once: beyond either the oldest goes to the decoder, and its picture counts as out of sync ([`SoundSyncStats`](crate::stats::SoundSyncStats)). What waits is the encoded frame; no decoded picture is held but the one being shown |
//! | [`SOUND_PRESENT_WAIT_MAX_US`] | 20 ms | The longest a decoded picture (one at a time) is kept back for the moment its sound plays; a decoder that was that much faster than expected shows the picture early |
//! | [`SOUND_LEAD_MAX_US`] | 50 ms | The most a frame is handed to the decoder ahead of its sound; a decoder slower than that shows its pictures late |
//! | [`SOUND_TOLERANCE_US`] | 40 ms | A picture further from its sound than this is counted as out of sync |
//! | [`SOUND_DOUBTED_HOLD_US`] | 300 ms | A timing of the sound that asks for a longer hold is believed only after it lasted for [`SOUND_HOLD_MAX_US`]: it is sound from before a pause until then |
//! | [`SOUND_STALE_US`], [`SOUND_LINGER_US`] | 100 ms, 300 ms | A reading of the sound's clock older than the first says nothing; after the second without a reading the pictures return to their own timing |
//! | [`SOUND_SLEW_DIVISOR`], [`SOUND_STILL_US`] | 4, 250 ms | The timing of the pictures moves by at most a quarter of the stream's time: 25 ms in 100 ms; across a picture that stood for the second it moves at once |
//! | [`MAX_PICTURE_QUEUE`] | 1024 | A larger capacity asked for is clamped; a full queue drops its oldest picture ([`ReceiveDrop::PictureQueueFull`](crate::stats::ReceiveDrop::PictureQueueFull)) |
//! | [`STATS_INTERVAL_US`] | 250 ms | Statistics are published at most this often |
//! | [`HANDOVER_STALL_US`] | 2 s | A frame that took longer from its capture to the transport, less its wait for the source, is counted as a stall ([`crate::handover`]) |
//! | [`ENCODER_HELD_FRAMES`] | 8 | A frame inside the encoder waits for the source until this many followed it, and for the computer afterwards |
//! | [`MAX_ENCODED_KEPT`] | 256 | The oldest frame inside the encoder is forgotten; if it comes out after all, its wait for the source counts too |
//! | [`RATE_WINDOW_US`] | 1 s | Rates (frames and bits per second) are counted over this window |
//! | [`FREEZE_US`] | 100 ms | A gap between two pictures this long is a freeze |
//! | [`SENDER_FREEZE_US`] | 200 ms | A gap in which the one who shares produced no frames is a freeze only from this length ([`crate::freeze`]) |
//! | [`FREEZE_LOG_LEN`] | 32 | The statistics of a watched stream carry its last freezes with what each was; an older one leaves the log and stays counted |
//! | [`MAX_SOURCE_WAIT`] | 100 ms | The longest a capture thread waits on its source before it looks at its stop flag |
//! | [`MAX_SHARE_TARGETS`] | 256 | Enumeration lists at most this many screens, windows or cameras of each kind |
//! | [`MAX_CAMERA_MODES`] | 512 | The modes a camera reports beyond it are not read |

use core::time::Duration;

/// How many captured frames wait for the encoder: one. The capture side
/// never waits; a newer frame replaces the one the encoder has not taken
/// yet ("latest frame wins", `02-target-architecture.md` section 6).
pub const CAPTURE_SLOT_FRAMES: usize = 1;

/// The lowest frame rate a pipeline is asked for.
pub const MIN_FPS: u32 = 1;

/// The highest frame rate a pipeline is asked for.
pub const MAX_FPS: u32 = 120;

/// The smallest side of an encoded picture, in pixels: 64. Captured frames
/// below it are not sent.
pub const MIN_ENCODE_DIMENSION: u32 = 64;

/// The longest the encode thread waits for a frame before it ticks the send
/// controller anyway.
pub const ENCODE_TICK: Duration = Duration::from_millis(10);

/// An encoder that asks to be made anew for a bitrate change
/// ([`VideoEncoder::needs_reinit`](parties_encdec::VideoEncoder::needs_reinit))
/// is made anew at most this often, in microseconds: 2 s, so that a swinging
/// controller cannot thrash it.
pub const ENCODER_REINIT_MIN_INTERVAL_US: i64 = 2_000_000;

/// After an encoder could not be made, the next attempt waits this long, in
/// microseconds: 1 s. Frames in between are dropped.
pub const ENCODER_RETRY_INTERVAL_US: i64 = 1_000_000;

/// Encode errors in a row (other than a lost device) after which the encoder
/// is dropped and made anew from the software codecs.
pub const MAX_CONSECUTIVE_ENCODE_FAILURES: u32 = 10;

/// How many transport events (frame started, complete, aborted) wait for a
/// receive pipeline's router thread.
pub const RECEIVE_EVENT_QUEUE: usize = 512;

/// How often the router expires the gaps of its reorder buffer and retries
/// keyframe requests, in microseconds: 5 ms.
pub const ROUTER_TICK_US: i64 = 5_000;

/// The longest the router thread sleeps between two looks at its events
/// while a deadline is near. Condition-variable timeouts on Windows follow
/// the 15.6 ms system timer; a sleep follows the high-resolution timer.
pub const ROUTER_POLL_STEP: Duration = Duration::from_millis(1);

/// A decode queue longer than this is trimmed to its newest keyframe.
pub const DECODE_BACKLOG_WARNING_FRAMES: usize = 10;

/// A contiguous delta chain longer than this (one second at 60 fps) is a
/// sustained overload: flush and resynchronise at a keyframe.
pub const DECODE_BACKLOG_HARD_LIMIT_FRAMES: usize = 60;

/// Once the oldest queued frame has waited this long, in microseconds, the
/// picture is visibly behind.
pub const DECODE_BACKLOG_MAX_AGE_US: i64 = 500_000;

/// The decode queue never holds more frames than this. The rules above keep
/// it far shorter while the decoder makes progress; this bound holds when
/// it does not (a decoder stuck in its first keyframe).
pub const DECODE_QUEUE_MAX_FRAMES: usize = 2 * DECODE_BACKLOG_HARD_LIMIT_FRAMES;

/// The longest a frame is held for its sound after it arrived, in
/// microseconds: 400 ms. The sound of a stream is behind its capture by
/// its jitter buffer (at most 320 ms,
/// `parties_audio::jitter::STREAM_MAX_JITTER_PACKETS`), the frame that is
/// being played (20 ms), what the audio worker keeps ahead of the device
/// (20 ms) and the framing of the sender (20 ms), less what the pictures
/// themselves take: 400 ms covers all a working sound path can ask for. A
/// sound further behind is a broken one (a sender whose stamps are wrong,
/// a buffer that does not drain), and the pictures do not wait for it.
pub const SOUND_HOLD_MAX_US: i64 = 400_000;

/// The most frames that wait for their time at once, for their sound or for
/// the playout clock: 64, the bound of the router's playout queue
/// ([`parties_media::MAX_PENDING_FRAMES`]), which is the frames of 400 ms at
/// 120 frames a second and a third more. Beyond it the oldest goes to the
/// decoder at once. What waits is the encoded frame (a few kilobytes to a few
/// hundred), never a decoded picture.
pub const SOUND_HOLD_MAX_FRAMES: usize = parties_media::MAX_PENDING_FRAMES;

/// The longest the decode thread keeps a decoded picture back until the
/// moment its sound plays, in microseconds: 20 ms. A frame is handed to
/// the decoder ahead of that moment by what decoding took lately, so the
/// wait is the difference between that guess and this frame; one picture
/// at a time waits, the one that is shown next. A picture decoded more
/// than this ahead of its moment is shown early by the rest.
pub const SOUND_PRESENT_WAIT_MAX_US: i64 = 20_000;

/// The most a frame is handed to the decoder ahead of the moment its
/// sound plays, in microseconds: 50 ms. The lead follows the slowest
/// decode of the last frames; a decoder slower than this bound shows its
/// pictures late by the rest, and counts them when that is too much.
pub const SOUND_LEAD_MAX_US: i64 = 50_000;

/// What is added to the decode time of the last frames when a frame is
/// handed to the decoder ahead of its sound, in microseconds: 2 ms, for
/// the wake-up of two threads.
pub const SOUND_DECODE_MARGIN_US: i64 = 2_000;

/// A picture that reaches the picture slot more than this before or after
/// its sound is handed to the output device, in microseconds, is counted
/// as out of sync: 40 ms. The aim on a steady path is 20 ms either way;
/// sound that comes 45 ms before its picture is where viewers begin to
/// notice (ITU-R BT.1359), so the count starts just below that.
pub const SOUND_TOLERANCE_US: i64 = 40_000;

/// A reading of the sound's clock whose time lies this far back, in
/// microseconds, says nothing any more: 100 ms. The audio worker renews
/// a reading with every 10 ms it renders, for a time about 20 ms ahead;
/// one that is this old comes from a worker that stopped rendering.
pub const SOUND_STALE_US: i64 = 100_000;

/// How long the pictures stay on the timing of the sound after its last
/// reading, in microseconds: 300 ms. A jitter buffer that primes again
/// plays nothing for 60 ms and more, and the pictures must not leave and
/// come back for that; sound that was muted, deafened or has ended is
/// left after this.
pub const SOUND_LINGER_US: i64 = 300_000;

/// A timing of the sound that would hold a picture for longer than this
/// after it arrived, in microseconds, is doubted: 300 ms, the time after
/// which a sound that stopped is forgotten ([`SOUND_LINGER_US`]). A
/// source that was not played for longer than that and plays what it had
/// left from before asks for at least such a hold; a sound that works
/// asks for less (its jitter buffer is seldom that deep). A doubted timing
/// is believed once it has lasted for [`SOUND_HOLD_MAX_US`], which is
/// longer than any jitter buffer holds sound from before: until then the
/// pictures stay where they are.
pub const SOUND_DOUBTED_HOLD_US: i64 = SOUND_LINGER_US;

/// How fast the estimate of the sound's timing follows its readings: an
/// eighth of the distance per picture. The readings wobble by a few
/// milliseconds with the phase of the device; at 30 pictures a second
/// that is smoothed over a quarter of a second.
pub const SOUND_SMOOTHING: i64 = 8;

/// A reading this far from the estimate, in microseconds, is not wobble:
/// 15 ms. The jitter buffer left out a frame (20 ms) or primed again.
/// After [`SOUND_STEP_READINGS`] such readings in a row that agree with
/// each other the estimate goes there at once.
pub const SOUND_STEP_US: i64 = 15_000;

/// How many readings in a row have to agree on a timing that is
/// [`SOUND_STEP_US`] off the estimate, or on the first timing of a sound
/// that begins, before it is believed: two, so that one odd reading moves
/// nothing. There is one whenever a mix is played again after a pause:
/// it begins with what it had left from before.
pub const SOUND_STEP_READINGS: u32 = 2;

/// The timing of the pictures moves towards the sound's, or back to its
/// own, by at most this share of the time that passes in the stream: a
/// quarter. The 90 ms between the two timings on a quiet path take under
/// 400 ms, during which motion runs at four fifths or four thirds of its
/// speed; no picture is shown before an older one, and nothing freezes.
pub const SOUND_SLEW_DIVISOR: i64 = 4;

/// The longest step between two pictures the timing moves for, in
/// microseconds: 100 ms. Between pictures that are further apart and not
/// yet [`SOUND_STILL_US`] apart, the timing moves as for this step.
pub const SOUND_SLEW_MAX_INTERVAL_US: i64 = 100_000;

/// Two pictures captured this far apart, in microseconds, have a still
/// moment between them: 250 ms. The picture before stood on the screen
/// for that long, so nobody sees whether the next one comes a tenth of a
/// second sooner or later: the timing goes where it belongs at once.
pub const SOUND_STILL_US: i64 = 250_000;

/// The largest picture queue a receive pipeline keeps for a consumer that
/// wants every picture (tests, recording). The display reads the latest
/// picture slot instead.
pub const MAX_PICTURE_QUEUE: usize = 1024;

/// Statistics are published at most this often, in microseconds.
pub const STATS_INTERVAL_US: i64 = 250_000;

/// Rates are counted over windows of this length, in microseconds.
pub const RATE_WINDOW_US: i64 = 1_000_000;

/// A frame that takes longer than this from its capture to its hand-over
/// to the transport, in microseconds, is a stall: 2 s. The time a frame
/// waits inside the encoder for the next one of the source is not in it
/// ([`crate::handover`]): what is left is this computer, and viewers look
/// at a picture that stands for as long.
pub const HANDOVER_STALL_US: i64 = 2_000_000;

/// How many frames may follow one into the encoder before it comes out,
/// without the encoder being late: as many as the queue behind a hardware
/// encoder holds
/// ([`MAX_QUEUED_OUTPUTS`](parties_encdec::limits::MAX_QUEUED_OUTPUTS)).
///
/// One hitch fills that queue, and from then on each call takes a frame
/// and gives the oldest unit, however idle the encoder is. When the unit
/// of a frame joins seven others within its own call (AMF), it comes out
/// with the seventh frame after it. When the call gives a unit that was
/// ready and leaves the frame in the driver (Media Foundation), it comes
/// out with the eighth: seven are for those in the queue, one for the
/// driver. The other encoders give the unit of a frame with the frame.
pub const ENCODER_HELD_FRAMES: usize = parties_encdec::limits::MAX_QUEUED_OUTPUTS;

/// The most frames inside the encoder whose times are kept: over four
/// seconds at 60 a second, far more than any encoder holds.
pub const MAX_ENCODED_KEPT: usize = 256;

/// A gap between two pictures of a stream this long, in microseconds, is a
/// freeze: 100 ms.
pub const FREEZE_US: i64 = 100_000;

/// A gap in which the one who shares produced no frames is a freeze only from
/// this length, in microseconds: 200 ms. A screen that does not change makes
/// its capture deliver nothing, and a short pause in a picture that stands
/// still is not seen.
pub const SENDER_FREEZE_US: i64 = 200_000;

/// How many freezes the statistics of a watched stream carry with what each
/// was ([`FreezeLog`](crate::freeze::FreezeLog)): 32.
pub const FREEZE_LOG_LEN: usize = 32;

/// The longest a capture thread waits on its source before it looks at its
/// stop flag again.
pub const MAX_SOURCE_WAIT: Duration = Duration::from_millis(100);

/// Enumeration lists at most this many targets of each kind.
pub const MAX_SHARE_TARGETS: usize = 256;

/// The most modes of one camera that are listed
/// ([`CameraDevice::modes`](crate::source::targets::CameraDevice::modes)):
/// a webcam offers some dozens, one mode for each size, rate and pixel
/// format it has. What a camera reports beyond that is not read.
pub const MAX_CAMERA_MODES: usize = 512;

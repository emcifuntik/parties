//! The decisions of a share, as pure logic: where a share stands
//! ([`ShareMachine`]), what the limits of the member's roles leave of the
//! settings ([`apply_limits`]), and which codecs the room can decode
//! ([`room_codecs`]). Nothing here knows a connection, a device or a
//! clock.
//!
//! # A share and its generations
//!
//! Starting a share takes two steps that both take time and that the user
//! can overtake: the server gives the track (`PublishTrack`), then the
//! source and the pipeline start on a thread of their own (a capture may
//! take seconds to open). Every start has a generation, and what comes
//! back from a step names the generation it belongs to. A result of a
//! generation that is over (the user stopped, the room changed, the
//! connection ended) is stale: its track is withdrawn, its pipeline
//! dropped. This is the start job of the C++ client
//! (`ScreenShareStartJob`, `client/src/windows/app.cpp`), which compares
//! the capture and the channel a result belongs to with the current ones.
//!
//! ```text
//!            begin            track given            pipeline runs
//!   Idle ───────────▶ Publishing ───────▶ Starting ───────────────▶ Live
//!    ▲                    │ stop              │ stop, failed, ended    │ stop, ended
//!    │◀── answer ── Withdrawing               │                        │
//!    └────────────────────────────────────────┴────────────────────────┘
//! ```

use parties_encdec::{Codec, CodecSet};
use parties_media::{VIDEO_MAX_BITRATE, VIDEO_MIN_BITRATE};
use parties_perm::{LimitKind, RoleLimits};
use parties_proto::v2::{VideoCodec, VoiceState};
use parties_video::limits::{MAX_FPS, MIN_ENCODE_DIMENSION, MIN_FPS};
use parties_video::sizing::encode_size;

use super::{AppliedSettings, ShareSettings};

/// The widest and the highest picture a frame header can announce: the
/// largest even number that fits its 16 bits
/// (`docs/rust-rewrite/03-protocol-v2.md` section 6.3).
pub(crate) const MAX_ANNOUNCED_SIDE: u32 = (u16::MAX - 1) as u32;

/// Where a share stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Nothing is shared.
    Idle,
    /// `PublishTrack` is under way.
    Publishing,
    /// The user stopped while `PublishTrack` was under way: the track its
    /// answer brings is withdrawn. No new share starts until then, so that
    /// the server never counts two tracks for one share.
    Withdrawing,
    /// The server gave the track; the source and the pipeline are being
    /// started.
    Starting {
        /// The track.
        track: u32,
    },
    /// Frames flow.
    Live {
        /// The track.
        track: u32,
    },
}

/// What the answer to `PublishTrack` means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Published {
    /// The share goes on: start the source and the pipeline for this
    /// track.
    Start {
        /// The track.
        track: u32,
    },
    /// The server refused; the share is over.
    Refused,
    /// The answer belongs to a share that is over. The track it brought,
    /// if any, is to be unpublished.
    Withdrawn(Option<u32>),
}

/// What the end of a start job means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Started {
    /// The share is live on this track.
    Live {
        /// The track.
        track: u32,
    },
    /// The source or the pipeline did not start: the track is to be
    /// unpublished.
    Failed {
        /// The track.
        track: u32,
    },
    /// The job belongs to a share that is over: what it started is
    /// dropped.
    Stale,
}

/// What stopping a share takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Nothing was shared.
    Nothing,
    /// `PublishTrack` is under way: its answer is waited for.
    Withdrawing,
    /// The track is to be unpublished, and what runs for it stopped.
    Unpublish {
        /// The track.
        track: u32,
    },
}

/// A new share cannot start: one runs, or is on its way in or out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Busy;

/// The state machine of one share. See the module documentation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ShareMachine {
    generation: u64,
    phase: Phase,
}

impl Default for ShareMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl ShareMachine {
    pub(crate) const fn new() -> Self {
        Self {
            generation: 0,
            phase: Phase::Idle,
        }
    }

    pub(crate) const fn phase(&self) -> Phase {
        self.phase
    }

    /// The generation of the share that is under way, or of the last one.
    pub(crate) const fn generation(&self) -> u64 {
        self.generation
    }

    /// The track of the share, once the server gave one.
    pub(crate) const fn track(&self) -> Option<u32> {
        match self.phase {
            Phase::Starting { track } | Phase::Live { track } => Some(track),
            Phase::Idle | Phase::Publishing | Phase::Withdrawing => None,
        }
    }

    /// Whether a share is under way or live: everything but idle and on
    /// its way out.
    pub(crate) const fn is_active(&self) -> bool {
        !matches!(self.phase, Phase::Idle | Phase::Withdrawing)
    }

    /// A share starts: `PublishTrack` is sent next. Returns its
    /// generation.
    pub(crate) fn begin(&mut self) -> Result<u64, Busy> {
        if self.phase != Phase::Idle {
            return Err(Busy);
        }
        self.generation = self.generation.wrapping_add(1);
        self.phase = Phase::Publishing;
        Ok(self.generation)
    }

    /// The server answered the `PublishTrack` of `generation`: with a
    /// track, or with a refusal.
    pub(crate) fn published(&mut self, generation: u64, track: Option<u32>) -> Published {
        match self.phase {
            Phase::Publishing if generation == self.generation => match track {
                Some(track) => {
                    self.phase = Phase::Starting { track };
                    Published::Start { track }
                }
                None => {
                    self.phase = Phase::Idle;
                    Published::Refused
                }
            },
            Phase::Withdrawing if generation == self.generation => {
                self.phase = Phase::Idle;
                Published::Withdrawn(track)
            }
            // The room changed or the share was reset since: whatever the
            // answer brought is nobody's.
            _ => Published::Withdrawn(track),
        }
    }

    /// The start job of `generation` ended.
    pub(crate) fn started(&mut self, generation: u64, running: bool) -> Started {
        match self.phase {
            Phase::Starting { track } if generation == self.generation => {
                if running {
                    self.phase = Phase::Live { track };
                    Started::Live { track }
                } else {
                    self.leave();
                    Started::Failed { track }
                }
            }
            _ => Started::Stale,
        }
    }

    /// The user stops the share.
    pub(crate) fn stop(&mut self) -> Stopped {
        match self.phase {
            Phase::Idle | Phase::Withdrawing => Stopped::Nothing,
            Phase::Publishing => {
                self.phase = Phase::Withdrawing;
                Stopped::Withdrawing
            }
            Phase::Starting { track } | Phase::Live { track } => {
                self.leave();
                Stopped::Unpublish { track }
            }
        }
    }

    /// The server ended `track`. Returns whether it was this share's: the
    /// share is over then, and there is nothing to unpublish.
    pub(crate) fn ended(&mut self, track: u32) -> bool {
        if self.track() != Some(track) {
            return false;
        }
        self.leave();
        true
    }

    /// The room or the connection is gone, and every track with it.
    /// Returns whether a share was under way.
    pub(crate) fn reset(&mut self) -> bool {
        let active = self.is_active();
        if self.phase != Phase::Idle {
            self.leave();
        }
        active
    }

    /// Back to idle; whatever is still on its way for the share is stale
    /// from here on.
    fn leave(&mut self) {
        self.phase = Phase::Idle;
        self.generation = self.generation.wrapping_add(1);
    }
}

/// What the limits of the member's roles leave of the settings of a share
/// (`docs/rust-rewrite/05-permissions-and-roles.md` section 6).
///
/// The server checks the height a track announces and how many video
/// tracks a member publishes, and refuses with `LIMIT_EXCEEDED`. It also
/// holds the frames themselves to the bitrate, the frame rate and the
/// height, and stops what is over. So the client clamps first: the frame
/// rate and the bitrate to the limit, the picture to the height. What a
/// share does when its frames are refused all the same is
/// [`backoff`](super::backoff).
///
/// # Errors
///
/// The limit that leaves nothing to share: a height below the smallest
/// picture an encoder takes, a bitrate below the lowest the pipeline
/// encodes at, a frame rate of zero.
pub(crate) fn apply_limits(
    settings: &ShareSettings,
    limits: &RoleLimits,
) -> Result<AppliedSettings, LimitKind> {
    if limits.max_video_height < MIN_ENCODE_DIMENSION {
        return Err(LimitKind::MaxVideoHeight);
    }
    if limits.max_video_fps < MIN_FPS {
        return Err(LimitKind::MaxVideoFps);
    }
    // The limit is in kbit/s.
    let bitrate_limit = limits.max_video_bitrate.saturating_mul(1000);
    if bitrate_limit < VIDEO_MIN_BITRATE {
        return Err(LimitKind::MaxVideoBitrate);
    }
    let wanted_height = settings.max_height.unwrap_or(u32::MAX);
    Ok(AppliedSettings {
        fps: settings
            .fps
            .clamp(MIN_FPS, MAX_FPS)
            .min(limits.max_video_fps),
        bitrate_bps: settings
            .bitrate_bps
            .clamp(VIDEO_MIN_BITRATE, VIDEO_MAX_BITRATE)
            .min(bitrate_limit),
        max_height: wanted_height
            .max(MIN_ENCODE_DIMENSION)
            .min(limits.max_video_height)
            .min(MAX_ANNOUNCED_SIDE),
    })
}

/// The box a share is encoded within: any width a frame header can
/// announce, and the height the limits leave.
pub(crate) const fn encode_box(applied: &AppliedSettings) -> (u32, u32) {
    (MAX_ANNOUNCED_SIDE, applied.max_height)
}

/// The height a share goes out at, when the height of the member's roles
/// is why that is less than its settings ask for; `None` when it is not.
///
/// `captured` is the size of the pictures the source delivers, and
/// `sent_height` the height they are encoded at (0 before the encoder
/// exists). The settings alone would send the capture at its scale, under
/// the height the user chose if they chose one ([`encode_size`]); the
/// roles hold it when the height they leave ([`AppliedSettings`]) is
/// below that, and the share is scaled down to it.
///
/// A source that is asked for pictures within the roles' height in the
/// first place (a camera picks such a format) delivers nothing larger,
/// so nothing is scaled and nothing is said for it: what it would have
/// delivered without the limit is not known here.
pub(crate) fn height_held_by_roles(
    settings: &ShareSettings,
    applied: &AppliedSettings,
    captured: (u32, u32),
    sent_height: u32,
) -> Option<u32> {
    // Nothing is sent yet, or what is sent is not under the roles' height
    // (a picture on the GPU without a scaler: the server refuses it).
    if sent_height == 0 || sent_height > applied.max_height {
        return None;
    }
    let own_box = settings
        .max_height
        .map(|height| (MAX_ANNOUNCED_SIDE, height.max(MIN_ENCODE_DIMENSION)));
    let (_, wanted) = encode_size(captured.0, captured.1, settings.scale, own_box);
    (applied.max_height < wanted && sent_height < wanted).then_some(sent_height)
}

/// The codec of the wire's number, if it names one.
pub(crate) fn codec_of_wire(codec: i32) -> Option<Codec> {
    u8::try_from(codec).ok().and_then(Codec::from_wire)
}

/// The wire's number of a codec.
pub(crate) const fn codec_to_wire(codec: Codec) -> VideoCodec {
    match codec {
        Codec::Av1 => VideoCodec::Av1,
        Codec::H265 => VideoCodec::H265,
        Codec::H264 => VideoCodec::H264,
    }
}

/// The codecs a set holds, as `JoinVoice` lists them: best first.
pub(crate) fn codecs_to_wire(codecs: CodecSet) -> Vec<VideoCodec> {
    codecs.iter().map(codec_to_wire).collect()
}

/// The codecs every other session of a room can decode
/// (`docs/rust-rewrite/03-protocol-v2.md` section 6.3: "a publisher picks
/// a codec every current participant can decode, falling back to H.264").
/// H.264 is always in the set: it is what a room falls back to when its
/// members have nothing else in common, and what a member who lists
/// nothing gets.
pub(crate) fn room_codecs<'a>(
    states: impl IntoIterator<Item = &'a VoiceState>,
    channel: u64,
    own_session: u64,
) -> CodecSet {
    let mut common = CodecSet::ALL;
    for state in states {
        if state.channel_id != channel || state.session_id == own_session {
            continue;
        }
        let mut decodes = CodecSet::EMPTY;
        for codec in &state.decode_codecs {
            if let Some(codec) = codec_of_wire(*codec) {
                decodes = decodes.with(codec);
            }
        }
        common = common.intersection(decodes);
    }
    common.with(Codec::H264)
}

/// The codec to ask the encoders for first: the one the user prefers when
/// the room can decode it, otherwise the best the room can.
pub(crate) fn preferred_codec(wanted: Codec, allowed: CodecSet) -> Codec {
    if allowed.contains(wanted) {
        return wanted;
    }
    allowed.iter().next().unwrap_or(Codec::H264)
}

#[cfg(test)]
mod tests {
    use parties_video::sizing::Scale;

    use super::*;

    fn settings() -> ShareSettings {
        ShareSettings {
            scale: Scale::Full,
            max_height: None,
            fps: 60,
            bitrate_bps: 12_000_000,
            codec: Codec::Av1,
            audio: false,
        }
    }

    #[test]
    fn a_share_goes_from_publishing_to_live() {
        let mut share = ShareMachine::new();
        assert!(!share.is_active());
        let generation = share.begin().expect("idle");
        assert_eq!(share.phase(), Phase::Publishing);
        assert_eq!(share.begin(), Err(Busy), "one share of a kind at a time");
        assert_eq!(
            share.published(generation, Some(9)),
            Published::Start { track: 9 }
        );
        assert_eq!(share.track(), Some(9));
        assert_eq!(share.begin(), Err(Busy));
        assert_eq!(share.started(generation, true), Started::Live { track: 9 });
        assert_eq!(share.phase(), Phase::Live { track: 9 });
        assert_eq!(share.stop(), Stopped::Unpublish { track: 9 });
        assert_eq!(share.phase(), Phase::Idle);
        assert_eq!(share.stop(), Stopped::Nothing);
        // The next share is a new generation.
        assert!(share.begin().expect("idle again") > generation);
    }

    #[test]
    fn a_refusal_ends_the_share() {
        let mut share = ShareMachine::new();
        let generation = share.begin().expect("idle");
        assert_eq!(share.published(generation, None), Published::Refused);
        assert_eq!(share.phase(), Phase::Idle);
        assert!(share.begin().is_ok());
    }

    #[test]
    fn stopping_while_the_track_is_asked_for_withdraws_it() {
        let mut share = ShareMachine::new();
        let generation = share.begin().expect("idle");
        assert_eq!(share.stop(), Stopped::Withdrawing);
        assert!(!share.is_active());
        // No second share while the first one's track is on its way.
        assert_eq!(share.begin(), Err(Busy));
        assert_eq!(
            share.published(generation, Some(4)),
            Published::Withdrawn(Some(4))
        );
        assert_eq!(share.phase(), Phase::Idle);
        assert!(share.begin().is_ok());

        // A refusal of a withdrawn share leaves nothing to unpublish.
        let mut share = ShareMachine::new();
        let generation = share.begin().expect("idle");
        share.stop();
        assert_eq!(
            share.published(generation, None),
            Published::Withdrawn(None)
        );
    }

    #[test]
    fn a_start_job_that_was_overtaken_is_stale() {
        let mut share = ShareMachine::new();
        let first = share.begin().expect("idle");
        share.published(first, Some(4));
        // The user stops while the capture opens, and starts again.
        assert_eq!(share.stop(), Stopped::Unpublish { track: 4 });
        let second = share.begin().expect("idle");
        share.published(second, Some(5));
        // The first job comes back: it is nobody's, whatever it says.
        assert_eq!(share.started(first, true), Started::Stale);
        assert_eq!(share.started(first, false), Started::Stale);
        assert_eq!(share.phase(), Phase::Starting { track: 5 });
        assert_eq!(share.started(second, true), Started::Live { track: 5 });
        // And so is a second result of the same job.
        assert_eq!(share.started(second, true), Started::Stale);
    }

    #[test]
    fn a_start_job_that_failed_gives_the_track_back() {
        let mut share = ShareMachine::new();
        let generation = share.begin().expect("idle");
        share.published(generation, Some(7));
        assert_eq!(
            share.started(generation, false),
            Started::Failed { track: 7 }
        );
        assert_eq!(share.phase(), Phase::Idle);
    }

    #[test]
    fn the_server_ends_a_track_and_a_reset_ends_everything() {
        let mut share = ShareMachine::new();
        let generation = share.begin().expect("idle");
        share.published(generation, Some(7));
        share.started(generation, true);
        assert!(!share.ended(8), "another track");
        assert!(share.ended(7));
        assert_eq!(share.phase(), Phase::Idle);
        assert!(!share.ended(7));

        // The room changes while the track is asked for: the answer that
        // still comes is withdrawn, also when a new share has begun.
        let first = share.begin().expect("idle");
        assert!(share.reset());
        assert!(!share.reset());
        let second = share.begin().expect("idle after a reset");
        assert_eq!(
            share.published(first, Some(11)),
            Published::Withdrawn(Some(11))
        );
        assert_eq!(share.phase(), Phase::Publishing);
        assert_eq!(
            share.published(second, Some(12)),
            Published::Start { track: 12 }
        );
        // A reset while the job runs makes the job stale.
        assert!(share.reset());
        assert_eq!(share.started(second, true), Started::Stale);
        // A reset of a share on its way out is no share that ended.
        let third = share.begin().expect("idle");
        share.stop();
        assert!(!share.reset());
        assert_eq!(
            share.published(third, Some(13)),
            Published::Withdrawn(Some(13))
        );
    }

    #[test]
    fn a_share_scaled_under_the_height_of_the_roles_says_so() {
        // Roles that allow 1080 pixels.
        let limits = RoleLimits {
            max_video_height: 1080,
            ..RoleLimits::EVERYONE_DEFAULT
        };
        let applied = apply_limits(&settings(), &limits).expect("something is left");
        assert_eq!(applied.max_height, 1080);
        let held = height_held_by_roles;

        // A screen of 2160 lines goes out at 1080: the roles.
        assert_eq!(held(&settings(), &applied, (3840, 2160), 1080), Some(1080));
        // A screen of 1080 lines goes out as it is: nothing holds it.
        assert_eq!(held(&settings(), &applied, (1920, 1080), 1080), None);
        // Before the encoder exists there is nothing to say.
        assert_eq!(held(&settings(), &applied, (3840, 2160), 0), None);

        // The user's own scale brings it under the limit: half of 2160.
        let half = ShareSettings {
            scale: Scale::Half,
            ..settings()
        };
        assert_eq!(held(&half, &applied, (3840, 2160), 1080), None);
        // Three quarters of it are 1620 lines, and the roles allow 1080.
        let three_quarters = ShareSettings {
            scale: Scale::ThreeQuarters,
            ..settings()
        };
        assert_eq!(
            held(&three_quarters, &applied, (3840, 2160), 1080),
            Some(1080)
        );

        // The user chose a height themselves, and it is the lower one: it
        // is theirs, not the roles'.
        let own = ShareSettings {
            max_height: Some(720),
            ..settings()
        };
        let own_applied = apply_limits(&own, &limits).expect("something is left");
        assert_eq!(own_applied.max_height, 720);
        assert_eq!(held(&own, &own_applied, (3840, 2160), 720), None);
        // They chose more than the roles allow: the roles hold it.
        let more = ShareSettings {
            max_height: Some(1440),
            ..settings()
        };
        let more_applied = apply_limits(&more, &limits).expect("something is left");
        assert_eq!(more_applied.max_height, 1080);
        assert_eq!(held(&more, &more_applied, (3840, 2160), 1080), Some(1080));
        // A source that delivers within the roles' height already (a
        // camera asked for such a format) is not scaled: nothing is said.
        assert_eq!(held(&more, &more_applied, (1920, 1080), 1080), None);

        // An odd capture is rounded up to even before it is compared, and
        // a limit that is odd sends the even height below it.
        let odd = RoleLimits {
            max_video_height: 1081,
            ..limits
        };
        let odd_applied = apply_limits(&settings(), &odd).expect("something is left");
        assert_eq!(
            held(&settings(), &odd_applied, (1920, 1081), 1080),
            Some(1080)
        );
        assert_eq!(held(&settings(), &odd_applied, (1920, 1080), 1080), None);

        // A picture that left larger than the roles allow (no scaler for a
        // picture on the GPU) was not held by them: the server refuses it.
        assert_eq!(held(&settings(), &applied, (3840, 2160), 2160), None);
        // Without a limit nothing is held.
        let free = apply_limits(&settings(), &RoleLimits::UNLIMITED).expect("everything is left");
        assert_eq!(held(&settings(), &free, (3840, 2160), 2160), None);
    }

    #[test]
    fn the_limits_clamp_rate_bitrate_and_height() {
        let limits = RoleLimits::EVERYONE_DEFAULT;
        // 60 fps, 12 000 kbit/s, 1440 pixels.
        assert_eq!(
            apply_limits(&settings(), &limits),
            Ok(AppliedSettings {
                fps: 60,
                bitrate_bps: 12_000_000,
                max_height: 1440,
            })
        );
        // What the user asks for below the limits stays.
        let modest = ShareSettings {
            fps: 15,
            bitrate_bps: 700_000,
            max_height: Some(480),
            ..settings()
        };
        assert_eq!(
            apply_limits(&modest, &limits),
            Ok(AppliedSettings {
                fps: 15,
                bitrate_bps: 700_000,
                max_height: 480,
            })
        );
        // Settings outside what a pipeline takes are brought inside.
        let wild = ShareSettings {
            fps: 100_000,
            bitrate_bps: 1,
            max_height: Some(1),
            ..settings()
        };
        assert_eq!(
            apply_limits(&wild, &RoleLimits::UNLIMITED),
            Ok(AppliedSettings {
                fps: MAX_FPS,
                bitrate_bps: VIDEO_MIN_BITRATE,
                max_height: MIN_ENCODE_DIMENSION,
            })
        );
        // No limit at all: the header's 16 bits bound the height.
        assert_eq!(
            apply_limits(&settings(), &RoleLimits::UNLIMITED).map(|applied| applied.max_height),
            Ok(MAX_ANNOUNCED_SIDE)
        );
        // Which is no limit, and is not read as a height.
        assert_eq!(
            apply_limits(&settings(), &RoleLimits::UNLIMITED).map(|applied| applied.height_limit()),
            Ok(None)
        );
        assert_eq!(
            apply_limits(&settings(), &RoleLimits::EVERYONE_DEFAULT)
                .map(|applied| applied.height_limit()),
            Ok(Some(1440))
        );
        let tight = RoleLimits {
            max_video_fps: 5,
            max_video_bitrate: 300,
            max_video_height: 90,
            ..limits
        };
        let applied = apply_limits(&settings(), &tight).expect("something is left");
        assert_eq!(
            applied,
            AppliedSettings {
                fps: 5,
                bitrate_bps: 300_000,
                max_height: 90,
            }
        );
        assert_eq!(encode_box(&applied), (MAX_ANNOUNCED_SIDE, 90));
    }

    #[test]
    fn a_limit_that_leaves_nothing_refuses() {
        let limits = RoleLimits::EVERYONE_DEFAULT;
        // A role without limits holds zeros.
        assert_eq!(
            apply_limits(&settings(), &RoleLimits::NONE),
            Err(LimitKind::MaxVideoHeight)
        );
        let cases = [
            (
                RoleLimits {
                    max_video_height: MIN_ENCODE_DIMENSION - 1,
                    ..limits
                },
                LimitKind::MaxVideoHeight,
            ),
            (
                RoleLimits {
                    max_video_fps: 0,
                    ..limits
                },
                LimitKind::MaxVideoFps,
            ),
            (
                RoleLimits {
                    max_video_bitrate: 199,
                    ..limits
                },
                LimitKind::MaxVideoBitrate,
            ),
        ];
        for (limits, kind) in cases {
            assert_eq!(apply_limits(&settings(), &limits), Err(kind));
        }
        // The lowest values that still leave something.
        let lowest = RoleLimits {
            max_video_height: MIN_ENCODE_DIMENSION,
            max_video_fps: 1,
            max_video_bitrate: 200,
            ..limits
        };
        assert!(apply_limits(&settings(), &lowest).is_ok());
    }

    fn voice(session_id: u64, channel_id: u64, codecs: &[VideoCodec]) -> VoiceState {
        VoiceState {
            session_id,
            channel_id,
            decode_codecs: codecs.iter().map(|codec| *codec as i32).collect(),
            ..VoiceState::default()
        }
    }

    #[test]
    fn a_room_decodes_what_all_its_members_decode() {
        let all = [VideoCodec::Av1, VideoCodec::H265, VideoCodec::H264];
        let states = [
            // The publisher itself does not count, nor does another room.
            voice(1, 50, &[]),
            voice(2, 50, &all),
            voice(3, 50, &[VideoCodec::Av1, VideoCodec::H264]),
            voice(4, 51, &[VideoCodec::H264]),
        ];
        let room = room_codecs(&states, 50, 1);
        assert!(room.contains(Codec::Av1) && room.contains(Codec::H264));
        assert!(!room.contains(Codec::H265));
        assert_eq!(preferred_codec(Codec::Av1, room), Codec::Av1);
        assert_eq!(preferred_codec(Codec::H265, room), Codec::Av1);

        // Alone in the room: everything goes.
        assert_eq!(room_codecs(&states[..1], 50, 1), CodecSet::ALL);

        // A member who lists nothing, or only numbers this version does
        // not know: the room falls back to H.264.
        let mut states = states.to_vec();
        states.push(voice(5, 50, &[]));
        assert_eq!(room_codecs(&states, 50, 1), CodecSet::of(Codec::H264));
        let odd = VoiceState {
            decode_codecs: vec![0, 77, -3],
            ..voice(6, 50, &[])
        };
        assert_eq!(room_codecs([&odd], 50, 1), CodecSet::of(Codec::H264));
        assert_eq!(
            preferred_codec(Codec::Av1, CodecSet::of(Codec::H264)),
            Codec::H264
        );
        assert_eq!(preferred_codec(Codec::Av1, CodecSet::EMPTY), Codec::H264);
    }

    #[test]
    fn codecs_cross_the_wire_by_number() {
        for codec in Codec::ALL {
            assert_eq!(codec_of_wire(codec_to_wire(codec) as i32), Some(codec));
        }
        assert_eq!(codec_of_wire(0), None);
        assert_eq!(codec_of_wire(4), None);
        assert_eq!(codec_of_wire(-1), None);
        assert_eq!(codec_of_wire(259), None);
        assert_eq!(
            codecs_to_wire(CodecSet::ALL),
            [VideoCodec::Av1, VideoCodec::H265, VideoCodec::H264]
        );
    }
}

//! The video service of the engine: [`Engine::video`](crate::Engine::video)
//! (`docs/rust-rewrite/08-client-design.md` sections 2 and 5).
//!
//! With it a client shares a screen, a window or a camera into the voice
//! room it is in, and watches the streams of the others. The pipelines are
//! those of `parties-video`: this crate decides when one runs, connects it
//! to the session's connection, and says what there is to see.
//!
//! | Module | What it holds |
//! |---|---|
//! | this one | [`VideoControl`]: what a caller asks for. The rows of the mirror ([`VideoStream`], [`Share`]), the settings of a share, [`VideoFrames`], [`VideoDiagnostics`] |
//! | [`host`] | [`VideoHost`]: where sources and codecs come from. The seam to the platform; the default offers test patterns and software codecs only |
//! | `capability` | Pure: when a codec only hardware decodes (H.265) is told to rooms: probed, withdrawn when a stream of it cannot be decoded, probed again after a growing wait, retired after [`MAX_HARDWARE_CODEC_WITHDRAWALS`] |
//! | `share` | Pure: the state machine of a share with its generations, what the role limits leave of the settings, the codecs of a room |
//! | `backoff` | Pure: what a share does when the server refuses its frames for a role limit: what the refusal was for, how far the ceiling comes down, when it rises again, and when the share ends |
//! | `watch` | Pure: the subscriptions with their bound, what each carries, and where an incoming frame goes |
//! | `sound` | The sound of a share on its way out: the thread that encodes what the capture hands over |
//! | `preview` | The user's own stream, as captured, and the one picture of it a preview for the others is made of |
//! | `still` | Pure: when a share sends a preview picture of itself |
//! | [`thumbnail`] | [`Thumbnails`]: the small pictures of what can be shared, for a share picker: one at a time, on the blocking pool, logged once per target |
//! | [`camera`] | The cameras outside a room: the list with the modes of each, and the preview of a settings page |
//! | `service` | What the sessions and the callers share: the host, the picture slots, the camera preview and the encoders that were found |
//!
//! The session's side (requests, frame streams, keyframe requests,
//! statistics) is `session::video`.
//!
//! # Shape
//!
//! ```text
//! sharing:  source ─▶ send pipeline (parties-video) ─ frames, bounded ─▶ egress task ─▶ one stream per frame
//!                      ▲ keyframe requests, connection statistics, settings   │ acknowledged or not: reported once
//!                      └────────────────────── session task ◀─────────────────┘
//! watching: one stream per frame ─▶ ingress task: route by track ─▶ receive pipeline (parties-video) ─▶ picture slot
//!                                        │ unknown, unsubscribed, over budget: dropped and counted
//! ```
//!
//! - **The session task is still the single writer.** It publishes and
//!   unpublishes, subscribes and unsubscribes, and keeps the rows of
//!   [`SessionState::streams`](crate::SessionState::streams) and
//!   [`SessionState::shares`](crate::SessionState::shares). Frames never
//!   pass through it: two tasks per connection move them, and the
//!   pipelines run on threads of their own.
//! - **One screen and one camera** at a time, as in 1.x and as the
//!   protocol's kinds have it. The server may allow fewer
//!   (`max_published_video_tracks`).
//! - **Watching is the user's choice.** Nothing is subscribed to by
//!   itself; a session watches at most
//!   [`MAX_WATCHED_STREAMS`](crate::limits::MAX_WATCHED_STREAMS) streams.
//! - **The user's own stream** is shown from what was captured
//!   ([`VideoFrames::preview`]), without the encoder and without the
//!   network.
//! - **A stream has a preview picture for those who do not watch it.** A
//!   share sends one small PNG of what it captured when it starts and one
//!   an interval after that (`still`), on a stream of its own, never in
//!   the way of a frame. The server keeps the latest; a session fetches
//!   the previews of the streams its caller shows
//!   ([`VideoControl::show_previews`]) and keeps them in memory
//!   ([`VideoStream::preview`]).
//! - **A share keeps to the limits of the member's roles, twice.** It
//!   clamps its settings before it sends anything ([`Share::applied`]).
//!   The server holds the frames themselves to the limits and refuses
//!   what is over; a share whose frames are refused holds, sends one
//!   keyframe, and lowers its ceiling ([`ShareCeiling`]), which rises
//!   again when the refusals stop. One that cannot get under the limit
//!   ends with [`ShareEnd::Limit`].
//! - **A screen or a window is shared with its sound.** The sound is a
//!   track of its own, linked to the share's
//!   (`docs/rust-rewrite/03-protocol-v2.md` section 6.2): captured by the
//!   platform ([`VideoHost::with_stream_audio`]), encoded here (stereo
//!   Opus, [`STREAM_FRAME_MS`], [`STREAM_BITRATE_BPS`]) and sent as audio
//!   datagrams. It starts and stops with the share and with
//!   [`ShareSettings::audio`], which may change while the share runs. A
//!   share goes on without it when it cannot be had ([`Share::sound`]).
//!   The one who shares never hears it from the client: the server sends
//!   nobody their own track, and the capture leaves this process out.
//! - **Watching is hearing.** A viewer plays the sound of the streams it
//!   watches through the playback chain of the engine's audio, as a mix
//!   of its own: stereo, no gain control, a jitter buffer of
//!   60 ms, in the reference of echo cancellation, silent while deafened
//!   ([`AudioControl::set_stream_volume`](crate::AudioControl::set_stream_volume)).
//!   Whether its pictures are received is a second thing
//!   ([`VideoControl::set_pictures`]): a caller that shows nothing of a
//!   stream turns them off, and the sound goes on. A stream without
//!   sound whose pictures are off is not subscribed to at all.
//! - **Music is shared without a picture.** What an application or the
//!   whole computer plays goes into the room as a track of its own
//!   ([`VideoControl::share_music`], [`music`]): the room hears it like a
//!   voice, each listener sets its volume apart from the voice of the
//!   member, and the limit of the roles on auxiliary audio holds its
//!   bitrate.
//! - **Two things need no room.** A settings page lists the cameras with
//!   what each offers and previews one ([`VideoControl::cameras`],
//!   [`VideoControl::start_camera_preview`]), and names the encoder a
//!   share would get ([`VideoControl::encoders`]): looked for once, off
//!   the caller's thread, by making an encoder of each codec as a share
//!   would. A camera that is shared into a room is taken from the
//!   preview first.
//! - **Nothing survives its room or its connection.** Leaving the room,
//!   losing the connection or dropping the engine stops every share, the
//!   music and every subscription. After a reconnect the session is back
//!   in its room and lists the streams there; it shares and watches
//!   nothing until asked again, as in 1.x.

pub(crate) mod backoff;
pub mod camera;
pub(crate) mod capability;
pub mod host;
pub mod music;
pub(crate) mod preview;
pub(crate) mod service;
pub(crate) mod share;
pub(crate) mod sound;
pub(crate) mod sound_clock;
pub(crate) mod still;
pub mod thumbnail;
pub(crate) mod watch;

use std::sync::Arc;

use parties_media::{VIDEO_DEFAULT_BITRATE, VIDEO_MAX_BITRATE};
use parties_proto::v2::VideoCodec;
use thiserror::Error;
use tokio::sync::oneshot;

#[cfg(target_vendor = "apple")]
pub use parties_encdec::backends::video_toolbox::CoreVideoBuffer;
#[cfg(windows)]
pub use parties_encdec::card::{CardPicture, CardTexture, CardTextures};
pub use parties_encdec::{Backend, BackendKind, Codec, DrawingCard, GpuFrame, PixelBuffer};
pub use parties_perm::LimitKind;
pub use parties_video::sizing::Scale;
pub use parties_video::source::SourceKind;
pub use parties_video::source::camera_format::{CameraMode, CameraPixelFormat};
pub use parties_video::source::targets::{CameraTarget, ScreenTarget, WindowTarget};
pub use parties_video::{
    Anew, CapturedFrame, DeliveryStats, DisplayFrame, Freeze, FreezeCause, FreezeLog, LatestFrame,
    PreviewStats, ProbedEncoder, ReceiveDrop, ReceiveStats, SendDrop, SendStats, SourceError,
};

pub use self::camera::{CAMERA_PREVIEW_POLL, Camera, CameraFormat, CameraPreviewState};
pub use self::capability::{HARDWARE_CODEC_RETRY, MAX_HARDWARE_CODEC_WITHDRAWALS};
pub use self::host::{
    EncoderProbe, EncoderSurvey, HardwareDecodeProbe, OpenedSource, SyntheticSources, VideoHost,
    VideoSources,
};
pub use self::music::{
    Music, MusicEnd, MusicPhase, MusicSource, MusicTarget, music_bitrate, music_targets,
};
pub use self::preview::PreviewSlot;
pub use self::sound::{STREAM_BITRATE_BPS, STREAM_FRAME_MS};
pub use self::thumbnail::{Thumbnail, ThumbnailError, Thumbnails};
use crate::engine::{SessionId, Shared};
use crate::error::RequestError;
use crate::session::video::VideoCommand;
pub use parties_video::stream_audio::StreamAudioError;

/// What a share carries: the two kinds of video track of the protocol
/// (`docs/rust-rewrite/03-protocol-v2.md` section 5.2). A session has at
/// most one share of each.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ShareKind {
    /// A screen or a window.
    Screen,
    /// A camera.
    Camera,
}

impl ShareKind {
    /// Both kinds.
    pub const ALL: [Self; 2] = [Self::Screen, Self::Camera];

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Screen => 0,
            Self::Camera => 1,
        }
    }
}

/// A generated test pattern: the source of a client without capture
/// devices, and of tests. Every picture carries its number
/// (`parties_video::source::synthetic`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SyntheticPattern {
    /// What the pattern is shared as.
    pub kind: ShareKind,
    /// The width of its pictures, in pixels.
    pub width: u32,
    /// The height of its pictures, in pixels.
    pub height: u32,
    /// How many pictures a second it makes.
    pub fps: u32,
    /// The amplitude of a texture on its pictures, which costs an encoder
    /// bits the way the detail of a real screen does. 0 for none.
    pub detail: u8,
}

/// A test pattern as a picker lists it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SyntheticTarget {
    /// Its name.
    pub name: String,
    /// What it makes.
    pub pattern: SyntheticPattern,
}

/// What can be shared, as plain data for a picker
/// ([`VideoControl::targets`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShareTargets {
    /// The displays.
    pub screens: Vec<ScreenTarget>,
    /// The windows, front to back.
    pub windows: Vec<WindowTarget>,
    /// The cameras.
    pub cameras: Vec<CameraTarget>,
    /// Test patterns.
    pub synthetic: Vec<SyntheticTarget>,
    /// The user does not let the program record the screen, so there are no
    /// displays and no windows in the lists. Only macOS asks them.
    pub withheld: bool,
}

/// What to share: one row of [`ShareTargets`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ShareSource {
    /// A display, by [`ScreenTarget::id`].
    Screen {
        /// The display.
        id: u64,
    },
    /// A window, by [`WindowTarget::id`].
    Window {
        /// The window.
        id: u64,
        /// The process that owns it ([`WindowTarget::process_id`]): its
        /// sound is the sound of the share.
        process_id: u32,
    },
    /// A camera, by [`CameraTarget::id`].
    Camera {
        /// The camera.
        id: String,
    },
    /// A test pattern.
    Synthetic(SyntheticPattern),
}

impl From<WindowTarget> for ShareSource {
    fn from(window: WindowTarget) -> Self {
        Self::Window {
            id: window.id,
            process_id: window.process_id,
        }
    }
}

impl ShareSource {
    /// What the source is shared as.
    #[must_use]
    pub const fn kind(&self) -> ShareKind {
        match self {
            Self::Screen { .. } | Self::Window { .. } => ShareKind::Screen,
            Self::Camera { .. } => ShareKind::Camera,
            Self::Synthetic(pattern) => pattern.kind,
        }
    }
}

/// The settings of a share: what the share dialog of the window sets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareSettings {
    /// The scale of the picture: the captured size, or three quarters, a
    /// half or a quarter of each side.
    pub scale: Scale,
    /// The highest picture to encode, in pixels; a picture above it is
    /// scaled down with its aspect kept. `None` for no bound but the
    /// roles'. The presets of a camera are 480, 720 and 1080.
    pub max_height: Option<u32>,
    /// Frames a second: 15, 30, 60 or 120 in the dialog, anything from 1
    /// to 120 here.
    pub fps: u32,
    /// The highest bitrate, in bits a second. The pipeline goes below it
    /// when the connection does not carry it.
    pub bitrate_bps: u32,
    /// The codec to try first. The share uses it when the encoders of
    /// this machine have it and every member of the room can decode it.
    pub codec: Codec,
    /// Whether the sound of what is shared goes with it: the system mix
    /// for a screen, the sound of its process for a window. A camera has
    /// none. What became of it is [`Share::sound`].
    pub audio: bool,
}

impl ShareSettings {
    /// A screen share with the defaults of 1.x: the captured size, 60
    /// frames a second, 2 Mbit/s, AV1 first, with sound. The client shares
    /// with what its settings say, and those start at a higher bitrate.
    #[must_use]
    pub const fn screen() -> Self {
        Self {
            scale: Scale::Full,
            max_height: None,
            fps: 60,
            bitrate_bps: VIDEO_DEFAULT_BITRATE,
            codec: Codec::Av1,
            audio: true,
        }
    }

    /// The defaults of a camera, as in 1.x: 720 pixels high, 30 frames a
    /// second, 1.5 Mbit/s, without sound.
    #[must_use]
    pub const fn camera() -> Self {
        Self {
            scale: Scale::Full,
            max_height: Some(720),
            fps: 30,
            bitrate_bps: 1_500_000,
            codec: Codec::Av1,
            audio: false,
        }
    }

    /// The defaults of a kind.
    #[must_use]
    pub const fn of(kind: ShareKind) -> Self {
        match kind {
            ShareKind::Screen => Self::screen(),
            ShareKind::Camera => Self::camera(),
        }
    }
}

/// The highest bitrate a share can be set to, in bits a second.
pub const MAX_SHARE_BITRATE: u32 = VIDEO_MAX_BITRATE;

/// What is left of the settings of a share after the limits of the
/// member's roles (`docs/rust-rewrite/05-permissions-and-roles.md`
/// section 6): what the pipeline runs with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppliedSettings {
    /// Frames a second.
    pub fps: u32,
    /// The highest bitrate, in bits a second.
    pub bitrate_bps: u32,
    /// The highest picture, in pixels. Without a height of the user's or
    /// of the roles' it is the highest a frame can announce, which is no
    /// limit: read it through [`AppliedSettings::height_limit`] wherever
    /// it is shown or written down.
    pub max_height: u32,
}

impl AppliedSettings {
    /// The highest picture, in pixels, when there is one: `None` when
    /// neither the settings nor the roles bound the height, so that only
    /// what a frame can announce does. That bound (65534) is no height
    /// anybody set, and is never to be shown as one.
    #[must_use]
    pub const fn height_limit(&self) -> Option<u32> {
        if self.max_height >= share::MAX_ANNOUNCED_SIDE {
            None
        } else {
            Some(self.max_height)
        }
    }
}

/// Where a share of the user stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SharePhase {
    /// The server is asked for the track, or the source is being opened.
    Starting,
    /// Frames flow.
    Live,
}

/// Why a share goes without the sound its settings ask for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SoundProblem {
    /// This client cannot capture the sound of what is shared: its host
    /// has no capture ([`VideoHost::with_stream_audio`]).
    NoCapture,
    /// The capture did not start.
    Capture(StreamAudioError),
    /// The server refused the track of the sound, or ended it.
    Refused,
    /// The encoder of the sound, or its thread, did not start.
    Encoder(String),
}

/// Where the sound of a share stands ([`Share::sound`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareSound {
    /// The share has no sound: its settings ask for none, or it is a
    /// camera.
    Off,
    /// The capture is being started, or the server is asked for the
    /// track.
    Starting,
    /// The sound is captured and sent.
    On,
    /// The settings ask for the sound and it cannot be had. The share
    /// goes on without it; a caller says so once.
    Unavailable(SoundProblem),
}

/// A share of the user: a row of
/// [`SessionState::shares`](crate::SessionState::shares), from the moment
/// [`VideoControl::share`] is taken until the share ends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Share {
    /// The kind, which is the id of the row.
    pub kind: ShareKind,
    /// What is shared.
    pub source: ShareSource,
    /// What the user set.
    pub settings: ShareSettings,
    /// What the limits of the member's roles left of it. It follows when
    /// the limits change.
    pub applied: AppliedSettings,
    /// Where it stands.
    pub phase: SharePhase,
    /// The track the server gave it: the id of its row in
    /// [`SessionState::streams`](crate::SessionState::streams).
    pub track_id: Option<u32>,
    /// Where the sound of the share stands.
    pub sound: ShareSound,
}

impl Share {
    /// Whether the sound of the share is captured and sent.
    #[must_use]
    pub const fn audio(&self) -> bool {
        matches!(self.sound, ShareSound::On)
    }

    /// The height the share goes out at, in pixels, when the height the
    /// member's roles allow is why that is less than its settings ask
    /// for; `None` when nothing of the kind holds it.
    ///
    /// `sent` is the share's row of the diagnostics
    /// ([`VideoDiagnostics::sent`]): the size that was captured
    /// ([`SentStream::captured`]) and the height that is encoded. A
    /// picture higher than the roles allow is scaled down to their
    /// height before it is encoded, on the graphics card where it lives
    /// there. Nothing is said for a source that was asked for pictures
    /// under that height in the first place (a camera chooses such a
    /// format): what it would have delivered otherwise is not known.
    ///
    /// The bitrate and the frame rate the roles leave are
    /// [`Share::applied`]; how far refusals of the server hold the share
    /// below those is [`ShareCeiling`].
    #[must_use]
    pub fn height_held_by_roles(&self, sent: &SentStream) -> Option<u32> {
        share::height_held_by_roles(
            &self.settings,
            &self.applied,
            sent.captured?,
            sent.stats.height,
        )
    }
}

/// Why a share of the user ended without the user stopping it
/// ([`Change::ShareEnded`](crate::Change::ShareEnded)).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShareEnd {
    /// The session left its voice room, or went to another, for the reason
    /// given ([`Change::LeftRoom`](crate::Change::LeftRoom) says the same
    /// of the room).
    LeftRoom(crate::LeaveCause),
    /// The connection ended. A reconnect does not bring the share back.
    Disconnected,
    /// The server ended the track: the member lost the permission to
    /// share, or a moderator took the member out of the room (the server
    /// ends the tracks before it says that the member left).
    Unpublished,
    /// What was captured is gone, or the capture failed: the window was
    /// closed, the camera unplugged.
    Source(SourceError),
    /// A limit of the member's roles leaves nothing to share, the server
    /// refused the size the encoder settled on, or the server kept
    /// refusing the share's frames for the limit although the share had
    /// lowered its bitrate or its frame rate as far as it goes
    /// ([`ShareCeiling`]).
    Limit(LimitKind),
}

/// Whether the user watches a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WatchState {
    /// Not watched.
    NotWatching,
    /// The server is asked for it. Pictures may arrive already.
    Subscribing,
    /// Watched.
    Watching,
}

/// One stream of the user's voice room: a row of
/// [`SessionState::streams`](crate::SessionState::streams), by track id.
/// The user's own shares are among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoStream {
    /// The track, which is the id of the row.
    pub track_id: u32,
    /// A screen or a camera.
    pub kind: ShareKind,
    /// The member who shares it.
    pub user_id: u64,
    /// The session that shares it, as the server numbers it.
    pub session_id: u64,
    /// Whether it is a share of this session. It is not watched: its
    /// pictures are the preview.
    pub own: bool,
    /// The codec its publisher announced.
    pub codec: Option<Codec>,
    /// The width its publisher announced, in pixels; 0 before the
    /// encoder exists.
    pub width: u32,
    /// The height its publisher announced, in pixels.
    pub height: u32,
    /// Whether the publisher has announced a codec and a size: its
    /// encoder exists and frames flow. The wire announces no frame rate;
    /// the rate of a watched stream is in its statistics.
    pub live: bool,
    /// The track of the stream's sound, when it has one. The sound of a
    /// stream the user watches is played; how loud, and whether at all,
    /// is set for the member who shares it
    /// ([`AudioControl::set_stream_volume`](crate::AudioControl::set_stream_volume)).
    pub audio_track: Option<u32>,
    /// Whether the pictures of the stream are received: `false` for a
    /// stream that is not watched, and for a watched one whose pictures
    /// the caller turned off ([`VideoControl::set_pictures`]).
    pub pictures: bool,
    /// How many sessions watch it. The server says so to the publisher
    /// only: `None` for the streams of others.
    pub viewers: Option<u32>,
    /// Whether the user watches it.
    pub watch: WatchState,
    /// Which preview picture of the stream the server holds: a number
    /// that grows with every picture its publisher sends, 0 while there
    /// is none (`docs/rust-rewrite/03-protocol-v2.md` section 6.6).
    pub preview_version: u32,
    /// The preview picture of the stream this session holds: fetched
    /// because the caller shows it
    /// ([`VideoControl::show_previews`]), and possibly older than
    /// [`Self::preview_version`] until the newer one arrived. `None` for
    /// the user's own shares, whose picture is what was captured.
    pub preview: Option<StreamPreview>,
}

/// A preview picture of a stream: what its publisher captured a moment
/// ago, small, for the members who do not watch the stream.
///
/// What a server handed out. The session checked that it is a PNG whose
/// header states the size given here, within the limits of the protocol
/// (640 by 360 pixels, 384 KiB), and nothing else: the file is decoded by
/// whoever draws it, with the care any file of a peer needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamPreview {
    /// Which picture of the stream it is.
    pub version: u32,
    /// The width its header states, in pixels.
    pub width: u32,
    /// The height its header states, in pixels.
    pub height: u32,
    /// The file: a PNG.
    pub png: parties_proto::bytes::Bytes,
}

/// Why something about video was not done.
#[derive(Clone, Debug, PartialEq, Error)]
pub enum VideoError {
    /// The engine has no such session.
    #[error("there is no such session")]
    NoSuchSession,
    /// The session is not connected.
    #[error("the session is not connected")]
    NotConnected,
    /// The session is in no voice room: a share goes into the room the
    /// user is in, and the streams to watch are those of that room.
    #[error("the session is in no voice room")]
    NotInRoom,
    /// A share of this kind runs already, or is on its way in or out.
    #[error("a share of this kind is under way")]
    Busy,
    /// There is no share of this kind.
    #[error("nothing of this kind is shared")]
    NotSharing,
    /// A limit of the member's roles leaves nothing to share.
    #[error("the limit {} leaves nothing to share", .0.name())]
    Limit(LimitKind),
    /// The server refused: the permission to share is missing
    /// ([`RequestError::PermissionDenied`]), the member shares as much as
    /// its roles allow ([`RequestError::LimitExceeded`]), or the request
    /// did not get through.
    #[error(transparent)]
    Request(#[from] RequestError),
    /// The source did not start, or this client cannot capture it.
    #[error(transparent)]
    Source(#[from] SourceError),
    /// A thread of the pipeline could not be started.
    #[error("the pipeline did not start: {0}")]
    Pipeline(String),
    /// The share or the subscription was taken back, or its room or its
    /// connection ended, before it was confirmed.
    #[error("it ended before it was confirmed")]
    Stopped,
    /// The room has no such stream.
    #[error("the room has no such stream")]
    NoSuchStream,
    /// The stream is the user's own: it is previewed, not watched.
    #[error("the stream is the user's own")]
    OwnStream,
    /// As many streams are watched as a session may
    /// ([`MAX_WATCHED_STREAMS`](crate::limits::MAX_WATCHED_STREAMS)).
    #[error("too many streams are watched")]
    TooManyWatched,
    /// Music did not start because its sound could not be had: this
    /// client cannot capture it, the capture failed, or its encoder did.
    #[error("the sound cannot be captured or sent")]
    Sound(SoundProblem),
}

/// A picture of a stream.
#[derive(Clone, Debug)]
pub enum FramePicture {
    /// Decoded from a stream the user watches.
    Received(Arc<DisplayFrame>),
    /// Captured for a share of the user.
    Captured(Arc<CapturedFrame>),
}

impl FramePicture {
    /// The picture.
    #[must_use]
    pub fn picture(&self) -> &GpuFrame {
        match self {
            Self::Received(frame) => &frame.picture,
            Self::Captured(frame) => &frame.frame,
        }
    }
}

/// Where the pictures of one stream are read: the latest picture of a
/// stream the user watches, or of the user's own share. A renderer reads
/// it on each draw and never waits for a pipeline: reading clones a
/// pointer under a lock that is held for a pointer swap.
#[derive(Clone, Debug)]
pub struct VideoFrames {
    slot: Slot,
}

#[derive(Clone, Debug)]
enum Slot {
    Received(Arc<LatestFrame>),
    Preview(Arc<PreviewSlot>),
}

impl VideoFrames {
    pub(crate) const fn received_from(slot: Arc<LatestFrame>) -> Self {
        Self {
            slot: Slot::Received(slot),
        }
    }

    pub(crate) const fn preview_of(slot: Arc<PreviewSlot>) -> Self {
        Self {
            slot: Slot::Preview(slot),
        }
    }

    /// The slot of a watched stream, as `parties-video` hands it out:
    /// decoded pictures, in the order they are to be shown.
    #[must_use]
    pub const fn received(&self) -> Option<&Arc<LatestFrame>> {
        match &self.slot {
            Slot::Received(slot) => Some(slot),
            Slot::Preview(_) => None,
        }
    }

    /// The slot of the user's own share: pictures as they were captured,
    /// before the encoder and without the network.
    #[must_use]
    pub const fn preview(&self) -> Option<&Arc<PreviewSlot>> {
        match &self.slot {
            Slot::Preview(slot) => Some(slot),
            Slot::Received(_) => None,
        }
    }

    /// The newest picture, if there is one.
    #[must_use]
    pub fn latest(&self) -> Option<FramePicture> {
        match &self.slot {
            Slot::Received(slot) => slot.latest().map(FramePicture::Received),
            Slot::Preview(slot) => slot.latest().map(FramePicture::Captured),
        }
    }

    /// The newest picture if it is newer than generation `seen`, with its
    /// generation: a renderer that keeps the generation it drew uploads
    /// each picture once.
    #[must_use]
    pub fn newer_than(&self, seen: u64) -> Option<(u64, FramePicture)> {
        match &self.slot {
            Slot::Received(slot) => slot
                .newer_than(seen)
                .map(|(generation, frame)| (generation, FramePicture::Received(frame))),
            Slot::Preview(slot) => slot
                .newer_than(seen)
                .map(|(generation, frame)| (generation, FramePicture::Captured(frame))),
        }
    }

    /// How many pictures the slot was given.
    #[must_use]
    pub fn generation(&self) -> u64 {
        match &self.slot {
            Slot::Received(slot) => slot.generation(),
            Slot::Preview(slot) => slot.generation(),
        }
    }
}

/// The statistics of a share of the user: what the diagnostics card of
/// the stream shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SentStream {
    /// The track.
    pub track_id: u32,
    /// A screen or a camera.
    pub kind: ShareKind,
    /// The send pipeline's statistics: the encoded size, the frame rates
    /// captured and sent, the bitrate, the encoder and whether it fell
    /// back to software, keyframes and the requests for them, drops by
    /// reason, and the send controller's view of the connection.
    pub stats: SendStats,
    /// The size of the picture the source delivered last, in pixels:
    /// what was captured, before the share's scale and before the height
    /// the member's roles allow. `None` before the first picture. With
    /// the encoded size of [`Self::stats`] it says whether the share goes
    /// out smaller than it was captured ([`Share::height_held_by_roles`]).
    pub captured: Option<(u32, u32)>,
}

impl SentStream {
    /// The codec the encoder produces.
    #[must_use]
    pub fn codec(&self) -> Option<Codec> {
        self.stats.encoder.map(|encoder| encoder.codec)
    }

    /// Whether the encoder runs on hardware: every backend but the
    /// software ones.
    #[must_use]
    pub fn hardware(&self) -> bool {
        self.stats
            .encoder
            .is_some_and(|encoder| encoder.backend.kind() != parties_encdec::BackendKind::Software)
    }
}

/// What became of the user's own preview of a share
/// ([`VideoDiagnostics::previews`]): for a capture on the GPU, the
/// pictures read back to memory for it, those skipped, and whether it was
/// given up ([`PreviewSlot::stats`]). All zero for a source whose pictures
/// are in memory, and while the preview is not on show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SharePreview {
    /// The share.
    pub kind: ShareKind,
    /// The counters.
    pub stats: PreviewStats,
}

/// The statistics of a stream the user watches.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WatchedStream {
    /// The track.
    pub track_id: u32,
    /// A screen or a camera.
    pub kind: ShareKind,
    /// The member who shares it.
    pub user_id: u64,
    /// The receive pipeline's statistics: the size of the pictures, the
    /// frame rates received and decoded, the bitrate, the decoder,
    /// keyframes and the requests for them, drops by reason, the decode
    /// time, the playout delay, and freezes.
    pub stats: ReceiveStats,
}

impl WatchedStream {
    /// The codec the decoder takes.
    #[must_use]
    pub fn codec(&self) -> Option<Codec> {
        self.stats.decoder.map(|decoder| decoder.codec)
    }

    /// Whether the decoder runs on hardware.
    #[must_use]
    pub fn hardware(&self) -> bool {
        self.stats
            .decoder
            .is_some_and(|decoder| decoder.backend.kind() != parties_encdec::BackendKind::Software)
    }

    /// The codec of the stream when no decoder of it can be made on this
    /// machine ([`ReceiveStats::undecodable`]): the stream cannot be shown.
    /// For a codec only hardware decodes the engine stops telling the room
    /// it decodes it, and the publisher switches; the first keyframe of
    /// the new codec ends this.
    #[must_use]
    pub const fn cannot_be_shown(&self) -> Option<Codec> {
        self.stats.undecodable
    }
}

/// How far a share of the user is held below its settings because the
/// server refused its frames for a limit of the member's roles
/// ([`VideoDiagnostics::ceilings`]).
///
/// The server stops a frame that is over the bitrate, the frame rate or
/// the height of the member's roles with `LIMIT_EXCEEDED`, and says so
/// with a `FramesRefused` event within about a second. Each run of
/// such frames lowers the ceiling the refusal was about to seven tenths
/// of what it was, down to 200 kbit/s and 5 frames a second; the share
/// holds for a second or more and goes on from one keyframe. After 30 s
/// without a refusal a lowered ceiling rises by an eighth of the
/// configured one, and a refusal that follows a rise doubles that wait, up
/// to eight minutes. A share that is refused three times in a row with
/// nothing left to lower ends with [`ShareEnd::Limit`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShareCeiling {
    /// The share.
    pub kind: ShareKind,
    /// The configured ceiling: what the limits of the member's roles left
    /// of the settings ([`Share::applied`]). The current one never rises
    /// above it.
    pub configured: AppliedSettings,
    /// The current ceiling of the bitrate, in bits a second: what the
    /// pipeline adapts below.
    pub bitrate_bps: u32,
    /// The current ceiling of the frame rate, in frames a second.
    pub fps: u32,
    /// How many runs of refused frames the share had since it started.
    pub refusals: u32,
}

impl ShareCeiling {
    /// Whether the share runs below its configured ceiling.
    #[must_use]
    pub const fn held_back(&self) -> bool {
        self.bitrate_bps < self.configured.bitrate_bps || self.fps < self.configured.fps
    }
}

/// What became of the video frames and keyframe requests of a session,
/// counted from its start over every connection it had.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoCounters {
    /// Frames of the user's shares that the peer acknowledged.
    pub frames_delivered: u64,
    /// Frames of the user's shares that were not delivered: the stream
    /// was refused or reset, the connection ended, or the acknowledgement
    /// did not come in time. The next frame of the share is a keyframe.
    pub frames_failed: u64,
    /// Of [`Self::frames_failed`], the frames the server stopped with
    /// `LIMIT_EXCEEDED`: over the bitrate, the frame rate or the height of
    /// the user's roles, or not what the track announced. The server can
    /// only say so while the frame is not yet acknowledged whole, so a
    /// small frame it refused may be counted as delivered. A run of them
    /// is answered with a hold, one keyframe and a lower ceiling
    /// ([`ShareCeiling`]); the next frame is not a keyframe for it.
    pub frames_refused: u64,
    /// Frames of the user's shares the server said it refused
    /// (`FramesRefused`): every one of them, the ones counted in
    /// [`Self::frames_refused`] among them. A server that sends no such
    /// event leaves this at 0.
    pub frames_refused_told: u64,
    /// `FramesRefused` events for a share of the user: the server sends at
    /// most one a second for a track.
    pub refusal_events: u64,
    /// `FramesRefused` events for a track the session sends no frames of.
    /// Counted, and nothing else.
    pub refusal_events_unknown: u64,
    /// Frames a send pipeline handed over that were dropped before a
    /// stream was opened for them: the queue to the connection was full,
    /// or as many frames were under way as may be.
    pub frames_shed: u64,
    /// Frames of the user's shares that were not sent because the server
    /// had not yet confirmed the codec and the size they are encoded
    /// with: the first frames of a share, and of every new encoder.
    pub frames_unannounced: u64,
    /// Frames that arrived whole for a stream the user watches.
    pub frames_received: u64,
    /// Frame streams that ended before their frame was whole: the server
    /// reset them, before or after their header (it gives up on frames for
    /// a viewer that fell behind), or the frame took too long.
    pub frames_aborted: u64,
    /// Frame streams of a track of the user's room that the user does not
    /// watch. Turned away after their header.
    pub frames_unsubscribed: u64,
    /// Frame streams of a track no stream of the user's room has. Turned
    /// away after their header.
    pub frames_unknown: u64,
    /// Streams whose header does not decode, or did not come in time.
    pub frames_malformed: u64,
    /// Frames longer than a frame stream may be. Turned away where the
    /// excess shows.
    pub frames_too_large: u64,
    /// Frames turned away because as many bytes of unfinished frames were
    /// held as a session holds
    /// ([`VIDEO_INGRESS_BYTES`](crate::limits::VIDEO_INGRESS_BYTES)).
    pub frames_over_budget: u64,
    /// Keyframe requests of the server for a share of the user.
    pub keyframe_requests_received: u64,
    /// Keyframe requests of the server for a track the user does not
    /// share.
    pub keyframe_requests_unknown: u64,
    /// Keyframe requests sent for streams the user watches.
    pub keyframe_requests_sent: u64,
    /// Keyframe requests held back because the session had sent as many
    /// as the protocol allows; the pipeline asks again.
    pub keyframe_requests_limited: u64,
    /// Packets of the sound of the user's shares that were handed to the
    /// transport.
    pub sound_packets_sent: u64,
    /// Packets of that sound that were encoded and not sent: the queue to
    /// the session's task was full
    /// ([`STREAM_AUDIO_SEND_QUEUE`](crate::limits::STREAM_AUDIO_SEND_QUEUE)),
    /// the datagram backlog gate or the transport refused them, the member
    /// is muted by the server, or the track was gone by then. Each keeps
    /// its sequence number: a viewer sees a gap.
    pub sound_packets_unsent: u64,
    /// Frames of that sound (48,000 a second) the queue behind the
    /// capture dropped because the encoder did not keep up.
    pub sound_frames_dropped: u64,
    /// Preview pictures of the user's shares the server took.
    pub previews_sent: u64,
    /// Preview pictures of the user's shares that were due and did not
    /// reach the server: no PNG could be made of the picture, the server
    /// refused it, or its stream failed. The next one is due at its time.
    pub previews_unsent: u64,
    /// Preview pictures of streams of others that were fetched and are
    /// what the protocol says a preview is.
    pub previews_fetched: u64,
    /// Fetches of a preview picture that brought none: refused, failed,
    /// or not what the protocol says a preview is.
    pub previews_unfetched: u64,
}

/// The diagnostics of a session's video
/// ([`SessionReader::video_diagnostics`](crate::SessionReader::video_diagnostics)):
/// per stream what the diagnostics card shows, and the session's
/// counters. Sampled at most every
/// [`VIDEO_DIAGNOSTICS_INTERVAL`](crate::limits::VIDEO_DIAGNOSTICS_INTERVAL),
/// and only while the session shares or watches something. Like the voice
/// diagnostics they are not part of the snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoDiagnostics {
    /// The shares of the user.
    pub sent: Vec<SentStream>,
    /// The streams the user watches, by track id.
    pub watched: Vec<WatchedStream>,
    /// The session's counters.
    pub counters: VideoCounters,
    /// For each share of the user that runs, the current ceiling of its
    /// bitrate and frame rate next to the configured one.
    pub ceilings: Vec<ShareCeiling>,
    /// For each share of the user that runs, what became of its preview.
    pub previews: Vec<SharePreview>,
}

impl VideoDiagnostics {
    /// The preview of a share of the user.
    #[must_use]
    pub fn preview(&self, kind: ShareKind) -> Option<&SharePreview> {
        self.previews.iter().find(|preview| preview.kind == kind)
    }

    /// The ceiling of a share of the user.
    #[must_use]
    pub fn ceiling(&self, kind: ShareKind) -> Option<&ShareCeiling> {
        self.ceilings.iter().find(|ceiling| ceiling.kind == kind)
    }

    /// The statistics of the stream of a track the user watches.
    #[must_use]
    pub fn watched(&self, track_id: u32) -> Option<&WatchedStream> {
        self.watched
            .iter()
            .find(|stream| stream.track_id == track_id)
    }

    /// The statistics of a share of the user.
    #[must_use]
    pub fn sent(&self, kind: ShareKind) -> Option<&SentStream> {
        self.sent.iter().find(|stream| stream.kind == kind)
    }
}

/// The handle to the video of an engine: what can be shared, sharing and
/// watching. Cloning it is cheap.
///
/// A share goes into the voice room the session is in, and the streams to
/// watch are those of that room
/// ([`SessionState::streams`](crate::SessionState::streams)). What becomes
/// of a share and of a subscription is state:
/// [`SessionState::shares`](crate::SessionState::shares),
/// [`VideoStream::watch`], [`Change::ShareEnded`](crate::Change::ShareEnded).
#[derive(Clone)]
pub struct VideoControl {
    engine: Arc<Shared>,
}

impl core::fmt::Debug for VideoControl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("VideoControl").finish_non_exhaustive()
    }
}

impl VideoControl {
    pub(crate) const fn new(engine: Arc<Shared>) -> Self {
        Self { engine }
    }

    /// What can be shared right now: the screens, windows and cameras of
    /// the platform, as plain data for a picker. A client without a video
    /// host lists test patterns only. The lists are read on the blocking
    /// pool: an operating system may take its time over them.
    pub async fn targets(&self) -> ShareTargets {
        let host = self.engine.video.host();
        self.engine
            .runtime
            .spawn_blocking(move || host.sources.targets())
            .await
            .unwrap_or_default()
    }

    /// The window the user works in right now, for a share that starts
    /// without a picker; `None` when what is in front is none a picker
    /// would list: the desktop, or a window of this program. A client
    /// without a video host has the test pattern that stands for a screen.
    /// It is read on the blocking pool.
    ///
    /// # Errors
    ///
    /// Why it cannot be told ([`SourceError::NotAllowed`] while the user
    /// does not let the program record the screen).
    pub async fn active_window(&self) -> Result<Option<ShareSource>, SourceError> {
        let host = self.engine.video.host();
        self.engine
            .runtime
            .spawn_blocking(move || host.sources.active_window())
            .await
            .unwrap_or(Ok(None))
    }

    /// The taking of small pictures of what can be shared, for a share
    /// picker to hold while it is open ([`Thumbnails`]): a picture of
    /// each target is asked for through it, one at a time, on the
    /// blocking pool. Making it takes no picture and opens nothing.
    #[must_use]
    pub fn thumbnails(&self) -> Thumbnails {
        Thumbnails::new(
            self.engine.video.host(),
            self.engine.runtime.clone(),
            self.engine.video.thumbnail_turn(),
        )
    }

    /// The cameras, each with the modes it offers: what a settings page
    /// lists outside a room ([`Camera`]). No screen and no window is
    /// listed for it. The list is read on the blocking pool; a client
    /// without a video host lists the test pattern that stands for a
    /// camera.
    pub async fn cameras(&self) -> Vec<Camera> {
        let host = self.engine.video.host();
        self.engine
            .runtime
            .spawn_blocking(move || host.sources.cameras())
            .await
            .unwrap_or_default()
    }

    /// Starts the preview of a camera outside a room, in place of the one
    /// that runs: the camera is opened on a thread of its own, and its
    /// pictures are read from [`VideoControl::camera_preview_frames`]. No
    /// encoder runs and nothing is sent. Where it stands is
    /// [`VideoControl::camera_preview`]: a camera that does not open is
    /// [`CameraPreviewState::Failed`] there, not an error here.
    ///
    /// The preview ends with [`VideoControl::stop_camera_preview`], and by
    /// itself when a camera is shared into a room
    /// ([`VideoControl::share`]).
    ///
    /// # Errors
    ///
    /// [`SourceError::Unavailable`] for a source that is no camera, and
    /// when no thread can be started; nothing is opened then.
    pub fn start_camera_preview(
        &self,
        camera: &Camera,
        format: CameraFormat,
    ) -> Result<(), SourceError> {
        self.engine
            .video
            .cameras
            .start(self.engine.video.host(), camera, format)
    }

    /// Ends the camera preview. The camera is released on the preview's
    /// thread, within [`CAMERA_PREVIEW_POLL`] and what the camera takes to
    /// stop; [`CameraPreviewState::Off`] is said after that. Nothing
    /// happens without a preview.
    pub fn stop_camera_preview(&self) {
        self.engine.video.cameras.stop();
    }

    /// Where the camera preview stands, and a way to wait for it to
    /// change.
    #[must_use]
    pub fn camera_preview(&self) -> tokio::sync::watch::Receiver<CameraPreviewState> {
        self.engine.video.cameras.subscribe()
    }

    /// Where the pictures of the camera preview are read, as they were
    /// captured. `None` without a preview. The slot is there as soon as
    /// the preview was started, and has pictures once the camera runs and
    /// somebody reads it ([`PreviewSlot`]). Never waits.
    #[must_use]
    pub fn camera_preview_frames(&self) -> Option<VideoFrames> {
        self.engine.video.cameras.frames()
    }

    /// The encoder a share of a screen would get on this machine, for
    /// each codec a user can prefer: `None` until they were looked for.
    /// The first call starts to look, on the blocking pool: an encoder of
    /// each codec is made as such a share would make it, hardware first,
    /// on a device like the one the share hands its encoder
    /// ([`VideoSources::encoder_device`]), and let go of at once. It
    /// happens once per run. A share of a camera has no such device and
    /// is encoded by software.
    #[must_use]
    pub fn encoders(&self) -> tokio::sync::watch::Receiver<Option<Arc<EncoderSurvey>>> {
        self.engine.video.encoders(&self.engine.runtime)
    }

    /// The video codecs this client can decode, best first: what
    /// [`SessionHandle::join_voice`](crate::SessionHandle::join_voice) is
    /// to be given, so that the publishers of the room pick a codec this
    /// client can show. A codec only hardware decodes is in it while a
    /// hardware decoder of it can be made
    /// ([`VideoHost::with_hardware_decode`]); a session in a voice room
    /// tells the room again when that changes.
    #[must_use]
    pub fn decode_codecs(&self) -> Vec<VideoCodec> {
        share::codecs_to_wire(self.engine.video.host().decode_codecs())
    }

    /// Starts to share `source` into the voice room the session is in.
    /// Returns once the source is open and the pipeline runs; the first
    /// frames follow as soon as the server has confirmed their codec and
    /// size.
    ///
    /// The settings are clamped to the limits of the member's roles
    /// before anything is asked of the server
    /// ([`Share::applied`]), and again whenever the limits change. The
    /// share is a row of [`SessionState::shares`](crate::SessionState::shares)
    /// from the moment it is taken, and of
    /// [`SessionState::streams`](crate::SessionState::streams) once the
    /// server gave it a track.
    ///
    /// A camera that is shared is taken from the camera preview
    /// ([`VideoControl::start_camera_preview`]): the preview ends and its
    /// camera is released before the share opens one.
    ///
    /// # Errors
    ///
    /// A [`VideoError`]; nothing is shared then. The server refuses with
    /// [`RequestError::PermissionDenied`] when the permission to share is
    /// missing and with [`RequestError::LimitExceeded`] when the member
    /// shares as many streams as its roles allow.
    pub async fn share(
        &self,
        session: SessionId,
        source: ShareSource,
        settings: ShareSettings,
    ) -> Result<(), VideoError> {
        // The room gets the camera: a preview of the settings page lets
        // go of it first, and is over.
        if source.kind() == ShareKind::Camera {
            self.engine.video.cameras.release().await;
        }
        self.ask(session, |reply| VideoCommand::Share {
            source,
            settings,
            reply,
        })
        .await
    }

    /// Stops a share. One that was on its way never goes live, and its
    /// [`VideoControl::share`] returns [`VideoError::Stopped`].
    ///
    /// # Errors
    ///
    /// [`VideoError::NotSharing`] when there was none.
    pub async fn stop_share(&self, session: SessionId, kind: ShareKind) -> Result<(), VideoError> {
        self.ask(session, |reply| VideoCommand::Stop { kind, reply })
            .await
    }

    /// What can be shared as music right now: the system, and the
    /// applications that have a window ([`music_targets`] of
    /// [`VideoControl::targets`]).
    pub async fn music_targets(&self) -> Vec<MusicTarget> {
        music_targets(&self.targets().await)
    }

    /// Starts to share music into the voice room the session is in: what
    /// `source` plays, as a track of its own that the room hears like a
    /// voice. Returns once the capture runs and the server gave the
    /// track; the music is [`SessionState::music`](crate::SessionState::music)
    /// from the moment it is taken, and a row of
    /// [`SessionState::tracks`](crate::SessionState::tracks) for every
    /// member of the room while it is live.
    ///
    /// It is sent in stereo at [`music::MUSIC_BITRATE_BPS`], or at the
    /// limit of the member's roles where that is lower. The microphone's
    /// mute leaves it; a server mute stops it. It ends with its room and
    /// with its connection ([`Change::MusicEnded`](crate::Change::MusicEnded)).
    ///
    /// # Errors
    ///
    /// A [`VideoError`]; nothing is shared then.
    /// [`VideoError::Busy`] when music is shared already or on its way,
    /// [`VideoError::Limit`] when the limit of the roles leaves no
    /// bitrate for it, [`VideoError::Sound`] when the sound cannot be
    /// captured, and what the server answered:
    /// [`RequestError::PermissionDenied`] without the permission to share
    /// music.
    pub async fn share_music(
        &self,
        session: SessionId,
        source: MusicSource,
    ) -> Result<(), VideoError> {
        self.ask(session, |reply| VideoCommand::Music { source, reply })
            .await
    }

    /// Stops the music. Music that was on its way never goes live, and
    /// its [`VideoControl::share_music`] returns [`VideoError::Stopped`].
    ///
    /// # Errors
    ///
    /// [`VideoError::NotSharing`] when there was none.
    pub async fn stop_music(&self, session: SessionId) -> Result<(), VideoError> {
        self.ask(session, |reply| VideoCommand::StopMusic { reply })
            .await
    }

    /// Starts to watch a stream of the room. Returns once the server has
    /// confirmed the subscription; its pictures are read from
    /// [`VideoControl::frames`], and its sound, when it has one, is played
    /// with the voices of the room (while this session has the
    /// microphone, like them).
    ///
    /// # Errors
    ///
    /// [`VideoError::NoSuchStream`], [`VideoError::OwnStream`],
    /// [`VideoError::TooManyWatched`], or what the server answered; the
    /// stream is not watched then.
    pub async fn watch(&self, session: SessionId, track_id: u32) -> Result<(), VideoError> {
        self.ask(session, |reply| VideoCommand::Watch { track_id, reply })
            .await
    }

    /// Stops watching a stream. Its picture slot empties and its sound
    /// stops.
    ///
    /// # Errors
    ///
    /// [`VideoError::NoSuchStream`] when it was not watched.
    pub async fn unwatch(&self, session: SessionId, track_id: u32) -> Result<(), VideoError> {
        self.ask(session, |reply| VideoCommand::Unwatch { track_id, reply })
            .await
    }

    /// Turns the pictures of a watched stream off or on, and leaves the
    /// watching as it is: for a caller that shows nothing of the stream
    /// right now (its window is minimised, or shows something else).
    ///
    /// Off, no frame of the stream is received or decoded: its picture
    /// slot empties ([`VideoControl::frames`] gives `None`) and its
    /// decoder goes. Its sound goes on. The server is told to send the
    /// sound alone (`Subscribe::audio_only`); a stream without sound, or
    /// whose sound the user muted, is not subscribed to at all meanwhile,
    /// and is again as soon as it has sound to play. On, the pictures
    /// come back in a new slot, from a keyframe.
    ///
    /// Returns once it is decided; the server is told in the same round
    /// and not waited for.
    ///
    /// # Errors
    ///
    /// [`VideoError::NoSuchStream`] when the stream is not watched;
    /// [`VideoError::Pipeline`] when the pictures cannot come back, and
    /// they stay off.
    pub async fn set_pictures(
        &self,
        session: SessionId,
        track_id: u32,
        pictures: bool,
    ) -> Result<(), VideoError> {
        self.ask(session, |reply| VideoCommand::Pictures {
            track_id,
            pictures,
            reply,
        })
        .await
    }

    /// Says which streams of the room the caller shows a preview picture
    /// of right now: the tiles of streams it does not watch, while
    /// somebody can see them. The session fetches the preview of each
    /// when its publisher sent one and whenever a newer one is there, and
    /// puts it into the stream's row ([`VideoStream::preview`]); for a
    /// stream that is not named nothing is fetched. A preview that was
    /// fetched stays in the row while there is room for it
    /// ([`MAX_HELD_STREAM_PREVIEWS`](crate::limits::MAX_HELD_STREAM_PREVIEWS)),
    /// in memory only, and leaves with its stream.
    ///
    /// At most
    /// [`MAX_SHOWN_STREAM_PREVIEWS`](crate::limits::MAX_SHOWN_STREAM_PREVIEWS)
    /// streams; the rest are ignored. The user's own shares have no
    /// preview here. Each call replaces the set of the one before; an
    /// empty one ends the fetching. Returns once the session has taken
    /// the set; nothing is waited for beyond that.
    ///
    /// # Errors
    ///
    /// [`VideoError::NoSuchSession`] when the engine has no such session.
    pub async fn show_previews(
        &self,
        session: SessionId,
        tracks: &[u32],
    ) -> Result<(), VideoError> {
        let handle = self
            .engine
            .handle(session)
            .ok_or(VideoError::NoSuchSession)?;
        let tracks = tracks
            .iter()
            .copied()
            .take(crate::limits::MAX_SHOWN_STREAM_PREVIEWS)
            .collect();
        if handle.video(VideoCommand::Previews { tracks }).await {
            Ok(())
        } else {
            Err(VideoError::NoSuchSession)
        }
    }

    /// Where the pictures of a stream are read: of a stream the user
    /// watches, or of a share of the user that is live. `None` for any
    /// other track. Never waits.
    #[must_use]
    pub fn frames(&self, session: SessionId, track_id: u32) -> Option<VideoFrames> {
        self.engine.video.frames(session, track_id)
    }

    async fn ask(
        &self,
        session: SessionId,
        command: impl FnOnce(oneshot::Sender<Result<(), VideoError>>) -> VideoCommand,
    ) -> Result<(), VideoError> {
        let handle = self
            .engine
            .handle(session)
            .ok_or(VideoError::NoSuchSession)?;
        let (reply, answer) = oneshot::channel();
        if !handle.video(command(reply)).await {
            return Err(VideoError::NoSuchSession);
        }
        // The task dropped the reply: the session ended.
        answer.await.unwrap_or(Err(VideoError::Stopped))
    }
}

//! Video of Parties 2.0: capture, the send and receive pipelines, frames for
//! display, per-stream statistics.
//!
//! The design is `docs/architecture/08-client-design.md` (the video half)
//! with the threading rules of `02-target-architecture.md` section 6. This
//! crate owns threads and the codecs' lifetimes; the decisions it acts on
//! are the flow control of `parties-media` (the send controller, the
//! receive router), and the codecs are `parties-encdec`'s. It does not know
//! the network: a send pipeline hands framed frames to a
//! [`FrameTransport`], and a receive pipeline is fed by the transport
//! through a [`ReceiveInput`].
//!
//! # Sending
//!
//! ```text
//!  source ─► capture thread ─► [latest slot, 1] ─► encode thread ─► FrameTransport
//!             (pacing)                              (admission, encoder, keyframes,
//!                                                    bitrate, fallback, framing)
//! ```
//!
//! [`SendPipeline::start`] takes a [`VideoSource`], the [`Codecs`] and a
//! [`FrameTransport`]; the clonable [`SendHandle`] changes the bitrate,
//! frame rate, scale and codecs, takes keyframe requests (paced at one a
//! second) and the connection's statistics, and reads [`SendStats`]. A
//! frame on the GPU is scaled on its device by the [`GpuScaler`] its
//! source gives ([`scale`]). The user's own preview of such a frame is a
//! small copy read back at a bounded size and rate ([`preview`]). A
//! frame the server refused for a limit of the publisher's roles
//! ([`FrameCompletion::refused`]) is answered with a hold and one keyframe
//! ([`refusal`]).
//!
//! # Receiving
//!
//! ```text
//!  ReceiveInput ─► router thread ─► [decode queue] ─► decode thread ─► LatestFrame / PictureQueue
//!                  (reorder, playout,                  (backlog rules,
//!                   keyframe requests)                  decoder, recovery)
//! ```
//!
//! [`ReceivePipeline::start`] takes the [`Codecs`] and a
//! [`KeyframeRequestSink`]; pictures come out as shared [`DisplayFrame`]s.
//! A stream whose sound the viewer hears is given a [`SoundClock`]: its
//! pictures are then shown when the sound captured with them is played
//! ([`receive::sound_sync`]), and [`SoundSyncStats`] says how closely.
//! [`ReceiveStats`] also say when the stream froze and what each freeze
//! was: the one who shares, the network, lost frames or the decoder
//! ([`freeze`], the classifier).
//!
//! # Before a share
//!
//! What can be shared is listed as plain data ([`source::targets`]): the
//! displays, the windows, the cameras with the modes of each. Which encoder
//! a share would get on this machine is asked with [`probe_encoder`], and
//! the display adapters are named by [`graphics_adapters`]
//! ([`encoder_probe`]).
//!
//! # Bounds
//!
//! Every queue has a named bound in [`limits`], with what happens when it
//! is reached; every drop is counted by reason ([`SendDrop`],
//! [`ReceiveDrop`]).
//!
//! # `unsafe`
//!
//! The pipelines have none. The Windows capture modules
//! (`source::windows`) call Direct3D, Windows Graphics Capture, Media
//! Foundation and the window list, and the Direct3D 11 scaler and preview
//! reader (`source::windows::scaler`, `source::windows::preview`) the
//! shader compiler, the draw and the mapping of staging textures, and the
//! list of display adapters ([`encoder_probe`]) calls DXGI. The capture
//! modules of macOS (`source::macos`) call ScreenCaptureKit, CoreGraphics and
//! VideoToolbox. Each block is allowed one at a time and carries a `SAFETY:`
//! comment.

#![warn(missing_docs)]

pub mod clock;
pub mod codecs;
pub mod delivery;
pub mod display;
pub mod encoder_probe;
pub mod freeze;
mod given_up;
pub mod handover;
pub mod keyframe;
pub mod limits;
pub mod meter;
pub mod pacing;
pub mod preview;
pub mod receive;
pub mod refusal;
pub mod scale;
pub mod send;
pub mod sizing;
pub mod source;
mod source_rates;
pub mod stats;
pub mod still;
pub mod stream_audio;
mod sync;
pub mod transport;
mod waiting_reader;
#[cfg(test)]
#[path = "../tests/support/waiting_slot.rs"]
mod waiting_slot;

pub use codecs::Codecs;
pub use delivery::{DeliveryMeter, DeliveryStats};
pub use display::{Anew, DisplayFrame, LatestFrame, PictureQueue};
pub use encoder_probe::{
    GraphicsAdapter, ProbedEncoder, adapter_of, graphics_adapters, probe_encoder,
};
pub use freeze::{Freeze, FreezeCause, FreezeLog};
pub use handover::HandoverStats;
pub use keyframe::KeyframeDecision;
pub use preview::{GpuPreview, PreviewError, PreviewReader, PreviewReaderFactory, PreviewStats};
pub use receive::sound_sync::{SoundClock, SoundReading};
pub use receive::{DrawingCardSource, ReceiveConfig, ReceiveInput, ReceivePipeline};
pub use scale::{GpuScaler, ScaleError, ScalerFactory};
pub use send::{SendConfig, SendHandle, SendPipeline, StartError};
pub use source::{CapturedFrame, FrameDetail, SourceError, SourceKind, SourceRequest, VideoSource};
pub use stats::{
    ReceiveDrop, ReceiveDrops, ReceiveStats, SendDrop, SendDrops, SendStats, SoundSyncStats,
};
pub use sync::live_threads;
pub use transport::{FrameCompletion, FrameTransport, KeyframeRequestSink, OutgoingFrame};
pub use waiting_reader::WaitingReader;

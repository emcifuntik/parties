//! A low-latency hardware encoder session for H.264, HEVC and AV1.
//!
//! [`Encoder`] configures the encoder component of a codec for interactive
//! streaming and runs the submit and query loop. What it sets, for every
//! codec:
//!
//! - usage "low latency", quality preset "speed", the low-latency mode of the
//!   codec (for AV1: real-time encoding latency);
//! - constant bitrate with the caller's VBV buffer, the HRD enforced so that
//!   the buffer is a hard bound, every frame capped at
//!   [`RateControl::max_frame_bits`], filler data off;
//! - no B-frames: they add reordering delay;
//! - stream headers with every keyframe, and a keyframe whenever the caller
//!   asks for one;
//! - a wait inside `QueryOutput`, so that the output of a frame is collected
//!   by the call that submitted it, without polling.
//!
//! The bitrate can change at any time without a new component
//! ([`Encoder::set_rate_control`]).
//!
//! The rate policy itself (how large the VBV buffer should be for a link) is
//! not decided here: the caller passes the numbers.

use std::time::Duration;

use crate::codec::Codec;
use crate::component::Component;
use crate::context::Context;
use crate::data::{Buffer, Surface};
use crate::error::Error;
use crate::properties::{av1, h264, hevc};
use crate::property::{Property, PropertyStorage, PropertyValue};
use crate::pump::{self, EncodeFailure, Encoded, OutputLedger, Pause, Port};
use crate::result::AmfResult;
use crate::types::{Rate, SurfaceFormat};

/// The floor of the wait inside `QueryOutput`, so that a very high frame rate
/// still gives the hardware a chance to finish a frame.
pub const MIN_QUERY_TIMEOUT_MS: u32 = 8;

/// The largest header insertion spacing the H.264 encoder documents.
const H264_MAX_HEADER_INSERTION_SPACING: i64 = 1000;

/// "Full" on the scale of the initial VBV fullness properties: 0 is empty, 64
/// is full.
const VBV_FULL: i64 = 64;

/// The most properties one configuration can have rejected: a bound for
/// [`Encoder::rejected_properties`].
const MAX_REJECTED_PROPERTIES: usize = 32;

/// The numbers of constant-bitrate rate control. All in bits; the bitrates
/// per second.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RateControl {
    /// The average bitrate the encoder aims at.
    pub target_bitrate: u32,
    /// The highest bitrate. Equal to the target for constant bitrate.
    pub peak_bitrate: u32,
    /// The size of the VBV (HRD) buffer: how far the stream may run ahead of
    /// the target rate. A buffer of two frame intervals at the target rate
    /// keeps every frame, keyframes included, within about two frame
    /// intervals of link time.
    pub vbv_buffer_bits: u32,
    /// The largest size of one encoded frame. The encoders aim at it rather
    /// than guarantee it: a forced H.264 keyframe was measured 3 % above.
    pub max_frame_bits: u32,
}

impl RateControl {
    /// Constant bitrate: the peak equals the target, and no frame may exceed
    /// the VBV buffer.
    #[must_use]
    pub const fn cbr(bitrate: u32, vbv_buffer_bits: u32) -> Self {
        Self {
            target_bitrate: bitrate,
            peak_bitrate: bitrate,
            vbv_buffer_bits,
            max_frame_bits: vbv_buffer_bits,
        }
    }
}

/// The wait to set inside `QueryOutput` for a frame rate: one frame interval
/// rounded up to a millisecond, and not below [`MIN_QUERY_TIMEOUT_MS`]. A
/// frame rate of zero is read as 30 frames per second.
#[must_use]
pub const fn query_timeout_ms(frame_rate: Rate) -> u32 {
    let (num, den) = if frame_rate.num == 0 || frame_rate.den == 0 {
        (30u64, 1u64)
    } else {
        (frame_rate.num as u64, frame_rate.den as u64)
    };
    let interval = (1000 * den).div_ceil(num);
    if interval < MIN_QUERY_TIMEOUT_MS as u64 {
        MIN_QUERY_TIMEOUT_MS
    } else if interval > u32::MAX as u64 {
        u32::MAX
    } else {
        interval as u32
    }
}

/// How to open an [`Encoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EncoderConfig {
    /// The codec.
    pub codec: Codec,
    /// The width of the picture in pixels.
    pub width: u32,
    /// The height of the picture in pixels.
    pub height: u32,
    /// The format of the surfaces that will be submitted. The encoder
    /// converts BGRA itself; for a 1280 x 720 picture the conversion was
    /// measured to be BT.709 in the studio range (the INPUT_COLOR_PROFILE,
    /// OUTPUT_COLOR_PROFILE and range properties of the codec change it).
    pub input_format: SurfaceFormat,
    /// The frame rate the rate control assumes.
    pub frame_rate: Rate,
    /// Bitrate and buffer.
    pub rate_control: RateControl,
    /// Frames between the keyframes the encoder inserts by itself. An
    /// interactive stream sets this high and asks for keyframes when a viewer
    /// needs one.
    pub keyframe_interval: u32,
    /// How long `QueryOutput` waits inside the runtime for the frame being
    /// encoded, in milliseconds.
    pub query_timeout_ms: u32,
}

impl EncoderConfig {
    /// The configuration of an interactive stream from BGRA surfaces, with
    /// the query wait derived from the frame rate.
    #[must_use]
    pub const fn low_latency(
        codec: Codec,
        width: u32,
        height: u32,
        frame_rate: Rate,
        rate_control: RateControl,
        keyframe_interval: u32,
    ) -> Self {
        Self {
            codec,
            width,
            height,
            input_format: SurfaceFormat::Bgra,
            frame_rate,
            rate_control,
            keyframe_interval,
            query_timeout_ms: query_timeout_ms(frame_rate),
        }
    }
}

/// A property the runtime refused while an encoder was configured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RejectedProperty {
    /// The AMF name of the property.
    pub property: &'static str,
    /// What the runtime returned.
    pub result: AmfResult,
}

/// What kind of frame an encoder produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FrameKind {
    /// A random access point: an IDR frame (H.264, HEVC) or a key frame
    /// (AV1). A viewer can start decoding here.
    Key,
    /// An intra-coded frame that is not a random access point: later frames
    /// may still refer to pictures before it.
    Intra,
    /// A predicted frame.
    Inter,
    /// A bidirectionally predicted frame.
    Bidirectional,
    /// An AV1 switch frame.
    Switch,
    /// An AV1 frame that shows an existing frame.
    ShowExisting,
    /// The encoder did not say, or said something this crate does not know.
    Unknown,
}

/// One encoded frame.
#[derive(Debug)]
pub struct EncodedFrame {
    buffer: Buffer,
    kind: FrameKind,
}

impl EncodedFrame {
    /// The bytes of the frame: an Annex B access unit for H.264 and HEVC, a
    /// temporal unit of OBUs for AV1.
    ///
    /// Empty if the runtime returned the frame in memory other than system
    /// memory, which the encoders do not do.
    #[must_use]
    pub fn data(&self) -> &[u8] {
        self.buffer.as_slice().unwrap_or(&[])
    }

    /// What kind of frame this is.
    #[must_use]
    pub const fn kind(&self) -> FrameKind {
        self.kind
    }

    /// Whether a viewer can start decoding at this frame.
    #[must_use]
    pub const fn is_keyframe(&self) -> bool {
        matches!(self.kind, FrameKind::Key)
    }

    /// The presentation time of the input surface this frame was made from,
    /// in units of 100 nanoseconds.
    #[must_use]
    pub fn pts(&self) -> i64 {
        self.buffer.pts()
    }

    /// The buffer itself, for its other properties (statistics, for example).
    #[must_use]
    pub const fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Gives up the frame for its buffer.
    #[must_use]
    pub fn into_buffer(self) -> Buffer {
        self.buffer
    }
}

/// How [`Encoder::encode`] ended when nothing failed before the submit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EncodeOutcome {
    /// The encoder took the frame. Its output went to the sink in this call,
    /// or will in a later one if the hardware was slow.
    Submitted {
        /// A failure of `QueryOutput` while output was collected. The frame
        /// itself went in; outputs the encoder still owed are not waited for
        /// any more.
        output_failure: Option<AmfResult>,
    },
    /// The encoder stayed full for [`MAX_SUBMIT_RETRIES`](pump::MAX_SUBMIT_RETRIES)
    /// attempts and did not take the frame. A pending keyframe request stays
    /// pending.
    Dropped,
}

/// What [`Encoder::set_rate_control`] achieved, property by property.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RateUpdate {
    /// The result for the target bitrate.
    pub target_bitrate: AmfResult,
    /// The result for the peak bitrate.
    pub peak_bitrate: AmfResult,
    /// The result for the VBV buffer size.
    pub vbv_buffer: AmfResult,
    /// The result for the largest frame size.
    pub max_frame: AmfResult,
}

impl RateUpdate {
    /// Whether the runtime accepted every property.
    #[must_use]
    pub const fn is_complete(&self) -> bool {
        self.target_bitrate.is_ok()
            && self.peak_bitrate.is_ok()
            && self.vbv_buffer.is_ok()
            && self.max_frame.is_ok()
    }
}

/// A low-latency encoder session. See the [module documentation](self).
#[derive(Debug)]
pub struct Encoder {
    component: Component,
    config: EncoderConfig,
    ledger: OutputLedger,
    keyframe_pending: bool,
    rejected: Vec<RejectedProperty>,
}

/// Sets one property and notes a refusal instead of failing: an older runtime
/// or an older GPU does not know every property, and what it does not know it
/// cannot do either (B-frames, for example).
fn apply<T: PropertyValue>(
    component: &Component,
    rejected: &mut Vec<RejectedProperty>,
    property: Property<T>,
    value: T,
) {
    if let Err(Error::Property { property, result }) = component.set(property, value)
        && rejected.len() < MAX_REJECTED_PROPERTIES
    {
        rejected.push(RejectedProperty { property, result });
    }
}

impl Encoder {
    /// Creates, configures and initializes the encoder of a codec.
    ///
    /// A property the runtime refuses does not fail the call; it is listed in
    /// [`Encoder::rejected_properties`].
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the component cannot be created or initialized:
    /// the hardware has no encoder for the codec, or does not take the size
    /// or the format.
    pub fn open(context: &Context, config: &EncoderConfig) -> Result<Self, Error> {
        let component = context.create_component(config.codec.encoder())?;
        let mut rejected = Vec::new();
        configure(&component, config, &mut rejected);
        component.init(config.input_format, config.width, config.height)?;
        Ok(Self {
            component,
            config: *config,
            ledger: OutputLedger::default(),
            keyframe_pending: false,
            rejected,
        })
    }

    /// The codec of the session.
    #[must_use]
    pub const fn codec(&self) -> Codec {
        self.config.codec
    }

    /// The configuration the session was opened with, with the rate control
    /// last set.
    #[must_use]
    pub const fn config(&self) -> &EncoderConfig {
        &self.config
    }

    /// The component, for properties this session does not set.
    #[must_use]
    pub const fn component(&self) -> &Component {
        &self.component
    }

    /// The properties the runtime refused when the session was opened.
    #[must_use]
    pub fn rejected_properties(&self) -> &[RejectedProperty] {
        &self.rejected
    }

    /// How many frames the encoder has taken and not yet returned.
    #[must_use]
    pub const fn outstanding(&self) -> u32 {
        self.ledger.outstanding()
    }

    /// Asks for a keyframe: the next frame the encoder takes is encoded as a
    /// random access point with the stream headers.
    pub const fn request_keyframe(&mut self) {
        self.keyframe_pending = true;
    }

    /// Whether a keyframe request is waiting for the next frame.
    #[must_use]
    pub const fn keyframe_pending(&self) -> bool {
        self.keyframe_pending
    }

    /// Changes the bitrate and the buffer of the running encoder.
    ///
    /// The HEVC header lists the VBV buffer size among the properties that
    /// are fixed at `init`. The size is set anyway, for runtimes that take
    /// it; a caller that moves the bitrate far from the rate the buffer was
    /// sized for should open a new encoder.
    pub fn set_rate_control(&mut self, rate_control: RateControl) -> RateUpdate {
        let result = |outcome: Result<(), Error>| match outcome {
            Ok(()) => AmfResult::Ok,
            Err(error) => error.result().unwrap_or(AmfResult::Fail),
        };
        let component = &self.component;
        let target = i64::from(rate_control.target_bitrate);
        let peak = i64::from(rate_control.peak_bitrate);
        let vbv = i64::from(rate_control.vbv_buffer_bits);
        let max_frame = i64::from(rate_control.max_frame_bits);
        let update = match self.config.codec {
            Codec::H264 => RateUpdate {
                target_bitrate: result(component.set(h264::TARGET_BITRATE, target)),
                peak_bitrate: result(component.set(h264::PEAK_BITRATE, peak)),
                vbv_buffer: result(component.set(h264::VBV_BUFFER_SIZE, vbv)),
                max_frame: result(component.set(h264::MAX_AU_SIZE, max_frame)),
            },
            Codec::Hevc => RateUpdate {
                target_bitrate: result(component.set(hevc::TARGET_BITRATE, target)),
                peak_bitrate: result(component.set(hevc::PEAK_BITRATE, peak)),
                vbv_buffer: result(component.set(hevc::VBV_BUFFER_SIZE, vbv)),
                max_frame: result(component.set(hevc::MAX_AU_SIZE, max_frame)),
            },
            Codec::Av1 => RateUpdate {
                target_bitrate: result(component.set(av1::TARGET_BITRATE, target)),
                peak_bitrate: result(component.set(av1::PEAK_BITRATE, peak)),
                vbv_buffer: result(component.set(av1::VBV_BUFFER_SIZE, vbv)),
                max_frame: result(component.set(av1::MAX_COMPRESSED_FRAME_SIZE, max_frame)),
            },
        };
        self.config.rate_control = rate_control;
        update
    }

    /// Marks an input surface as a keyframe with stream headers, or clears
    /// such a mark left from an earlier use of the same surface.
    fn mark_keyframe(&self, input: &Surface, keyframe: bool) -> Result<(), Error> {
        match self.config.codec {
            Codec::H264 => {
                if keyframe || input.has(h264::FORCE_PICTURE_TYPE) {
                    let picture = if keyframe {
                        h264::PictureType::Idr
                    } else {
                        h264::PictureType::None
                    };
                    input.set(h264::FORCE_PICTURE_TYPE, picture)?;
                    input.set(h264::INSERT_SPS, keyframe)?;
                    input.set(h264::INSERT_PPS, keyframe)?;
                }
            }
            Codec::Hevc => {
                if keyframe || input.has(hevc::FORCE_PICTURE_TYPE) {
                    let picture = if keyframe {
                        hevc::PictureType::Idr
                    } else {
                        hevc::PictureType::None
                    };
                    input.set(hevc::FORCE_PICTURE_TYPE, picture)?;
                    input.set(hevc::INSERT_HEADER, keyframe)?;
                }
            }
            Codec::Av1 => {
                if keyframe || input.has(av1::FORCE_FRAME_TYPE) {
                    let frame = if keyframe {
                        av1::ForceFrameType::Key
                    } else {
                        av1::ForceFrameType::None
                    };
                    input.set(av1::FORCE_FRAME_TYPE, frame)?;
                    input.set(av1::FORCE_INSERT_SEQUENCE_HEADER, keyframe)?;
                }
            }
        }
        Ok(())
    }

    /// Encodes one frame: submits the surface and hands every encoded frame
    /// that is ready to `sink`.
    ///
    /// The surface is a texture wrapped with
    /// `Context::surface_from_dx11_texture` (no copy), or a surface in system
    /// memory from [`Context::alloc_surface`]. Its presentation time comes
    /// back on the encoded frame. The surface may be dropped after the call:
    /// the encoder holds its own reference while it needs one. The encoder
    /// reads the picture after the call has returned, so the texture or the
    /// memory behind the surface must not be written again until the frame
    /// has come out; a capture that recycles a few textures gives each frame
    /// its own.
    ///
    /// With `force_keyframe`, or after [`Encoder::request_keyframe`], the
    /// frame is encoded as a keyframe with the stream headers.
    ///
    /// The sink usually receives the frame submitted by the same call, since
    /// `QueryOutput` waits for it; it receives none when the hardware is
    /// slower than that, and then two in a later call.
    ///
    /// # Errors
    ///
    /// [`Error::Property`] when the keyframe mark cannot be set on the
    /// surface; [`Error::Call`] when `SubmitInput` fails, or `QueryOutput`
    /// fails while the encoder is full. The frame did not go in.
    pub fn encode(
        &mut self,
        input: &Surface,
        force_keyframe: bool,
        mut sink: impl FnMut(EncodedFrame),
    ) -> Result<EncodeOutcome, Error> {
        let keyframe = force_keyframe || self.keyframe_pending;
        self.mark_keyframe(input, keyframe)?;
        self.keyframe_pending = keyframe;

        let codec = self.config.codec;
        let mut port = EncoderPort {
            component: &self.component,
            input,
            codec,
            sink: &mut sink,
        };
        match pump::encode_frame(&mut port, &mut self.ledger) {
            Ok(Encoded::Submitted { output_failure }) => {
                self.keyframe_pending = false;
                Ok(EncodeOutcome::Submitted { output_failure })
            }
            Ok(Encoded::Dropped) => Ok(EncodeOutcome::Dropped),
            Err(EncodeFailure::Submit(result)) => {
                Err(Error::call("AMFComponent::SubmitInput", result))
            }
            Err(EncodeFailure::Query(result)) => {
                Err(Error::call("AMFComponent::QueryOutput", result))
            }
        }
    }

    /// Collects encoded frames that are ready without submitting a frame:
    /// asks until the first empty answer, which takes a frame interval, and
    /// not at all while none is owed. Returns a failure of `QueryOutput`.
    pub fn poll(&mut self, mut sink: impl FnMut(EncodedFrame)) -> Option<AmfResult> {
        // The port needs an input only for `submit`, which `collect_owed`
        // never calls.
        let mut port = OutputPort {
            component: &self.component,
            codec: self.config.codec,
            sink: &mut sink,
        };
        pump::collect_owed(&mut port, &mut self.ledger, pump::MAX_EMPTY_POLLS)
    }

    /// Ends the stream: tells the encoder that no input follows and collects
    /// what it still holds, waiting up to `budget` in all.
    ///
    /// A session that is simply dropped does not need this: it discards what
    /// the encoder holds. After a finish the session takes no more frames.
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when `Drain` or `QueryOutput` fails.
    pub fn finish(
        &mut self,
        budget: Duration,
        mut sink: impl FnMut(EncodedFrame),
    ) -> Result<(), Error> {
        self.component.drain()?;
        let deadline = std::time::Instant::now() + budget;
        loop {
            let (result, data) = self.component.query_output();
            let had_data = data.is_some();
            if let Some(frame) = data.and_then(|data| encoded_frame(self.config.codec, data)) {
                sink(frame);
            }
            match result {
                AmfResult::Eof => break,
                AmfResult::Ok | AmfResult::Repeat => {}
                other => return Err(Error::call("AMFComponent::QueryOutput", other)),
            }
            if !had_data {
                if std::time::Instant::now() >= deadline {
                    break;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
        }
        self.ledger.reset();
        Ok(())
    }
}

/// Sets the properties of a low-latency stream on a fresh encoder component,
/// before `init`.
fn configure(component: &Component, config: &EncoderConfig, rejected: &mut Vec<RejectedProperty>) {
    let rate = config.rate_control;
    let target = i64::from(rate.target_bitrate);
    let peak = i64::from(rate.peak_bitrate);
    let vbv = i64::from(rate.vbv_buffer_bits);
    let max_frame = i64::from(rate.max_frame_bits);
    let keyframe_interval = i64::from(config.keyframe_interval);
    let query_timeout = i64::from(config.query_timeout_ms);
    let frame_rate = config.frame_rate;

    match config.codec {
        Codec::H264 => {
            // Static properties: they only count before `init`.
            apply(component, rejected, h264::USAGE, h264::Usage::LowLatency);
            apply(
                component,
                rejected,
                h264::QUALITY_PRESET,
                h264::QualityPreset::Speed,
            );
            apply(component, rejected, h264::LOWLATENCY_MODE, true);
            apply(component, rejected, h264::MAX_CONSECUTIVE_BPICTURES, 0);
            apply(
                component,
                rejected,
                h264::RATE_CONTROL_METHOD,
                h264::RateControlMethod::Cbr,
            );
            // Dynamic properties: initial values.
            apply(component, rejected, h264::QUERY_TIMEOUT, query_timeout);
            apply(component, rejected, h264::TARGET_BITRATE, target);
            apply(component, rejected, h264::PEAK_BITRATE, peak);
            apply(component, rejected, h264::VBV_BUFFER_SIZE, vbv);
            apply(component, rejected, h264::MAX_AU_SIZE, max_frame);
            apply(
                component,
                rejected,
                h264::INITIAL_VBV_BUFFER_FULLNESS,
                VBV_FULL,
            );
            apply(component, rejected, h264::ENFORCE_HRD, true);
            apply(component, rejected, h264::FILLER_DATA_ENABLE, false);
            apply(component, rejected, h264::FRAMERATE, frame_rate);
            apply(component, rejected, h264::IDR_PERIOD, keyframe_interval);
            apply(component, rejected, h264::B_PIC_PATTERN, 0);
            // A forced keyframe inserts its headers itself, so spacing the
            // automatic ones as far as the documented range allows costs
            // nothing.
            apply(
                component,
                rejected,
                h264::HEADER_INSERTION_SPACING,
                keyframe_interval.min(H264_MAX_HEADER_INSERTION_SPACING),
            );
        }
        Codec::Hevc => {
            // Static properties. The header lists the VBV buffer size among
            // them, so the value chosen here is the one that is guaranteed
            // to take effect. The HEVC encoder has no B-frame properties: it
            // never emits B-frames.
            apply(component, rejected, hevc::USAGE, hevc::Usage::LowLatency);
            apply(
                component,
                rejected,
                hevc::QUALITY_PRESET,
                hevc::QualityPreset::Speed,
            );
            apply(component, rejected, hevc::LOWLATENCY_MODE, true);
            apply(
                component,
                rejected,
                hevc::RATE_CONTROL_METHOD,
                hevc::RateControlMethod::Cbr,
            );
            apply(component, rejected, hevc::VBV_BUFFER_SIZE, vbv);
            apply(
                component,
                rejected,
                hevc::INITIAL_VBV_BUFFER_FULLNESS,
                VBV_FULL,
            );
            // Dynamic properties: initial values.
            apply(component, rejected, hevc::QUERY_TIMEOUT, query_timeout);
            apply(component, rejected, hevc::TARGET_BITRATE, target);
            apply(component, rejected, hevc::PEAK_BITRATE, peak);
            apply(component, rejected, hevc::MAX_AU_SIZE, max_frame);
            apply(component, rejected, hevc::ENFORCE_HRD, true);
            apply(component, rejected, hevc::FILLER_DATA_ENABLE, false);
            apply(component, rejected, hevc::FRAMERATE, frame_rate);
            apply(component, rejected, hevc::GOP_SIZE, keyframe_interval);
            apply(
                component,
                rejected,
                hevc::HEADER_INSERTION_MODE,
                hevc::HeaderInsertionMode::IdrAligned,
            );
        }
        Codec::Av1 => {
            // Static properties.
            apply(component, rejected, av1::USAGE, av1::Usage::LowLatency);
            apply(
                component,
                rejected,
                av1::QUALITY_PRESET,
                av1::QualityPreset::Speed,
            );
            apply(
                component,
                rejected,
                av1::ENCODING_LATENCY_MODE,
                av1::EncodingLatencyMode::RealTime,
            );
            apply(component, rejected, av1::QUERY_TIMEOUT, query_timeout);
            // Dynamic properties: initial values. B-frames are a feature of
            // newer hardware; an older runtime refuses the two properties,
            // and cannot produce B-frames either.
            apply(
                component,
                rejected,
                av1::RATE_CONTROL_METHOD,
                av1::RateControlMethod::Cbr,
            );
            apply(component, rejected, av1::MAX_CONSECUTIVE_BPICTURES, 0);
            apply(component, rejected, av1::B_PIC_PATTERN, 0);
            apply(component, rejected, av1::TARGET_BITRATE, target);
            apply(component, rejected, av1::PEAK_BITRATE, peak);
            apply(component, rejected, av1::VBV_BUFFER_SIZE, vbv);
            apply(
                component,
                rejected,
                av1::MAX_COMPRESSED_FRAME_SIZE,
                max_frame,
            );
            apply(
                component,
                rejected,
                av1::INITIAL_VBV_BUFFER_FULLNESS,
                VBV_FULL,
            );
            apply(component, rejected, av1::ENFORCE_HRD, true);
            apply(component, rejected, av1::FILLER_DATA, false);
            apply(component, rejected, av1::FRAMERATE, frame_rate);
            apply(component, rejected, av1::GOP_SIZE, keyframe_interval);
            apply(
                component,
                rejected,
                av1::HEADER_INSERTION_MODE,
                av1::HeaderInsertionMode::KeyFrameAligned,
            );
        }
    }
}

/// Reads what kind of frame an encoder output is.
///
/// Only real random access points are reported as keyframes: viewers join and
/// recover on them. An AV1 intra-only frame, or an I frame of H.264 or HEVC
/// that is not an IDR, does not reset the reference state.
fn frame_kind(codec: Codec, buffer: &Buffer) -> FrameKind {
    match codec {
        Codec::H264 => match buffer.get(h264::OUTPUT_DATA_TYPE) {
            Ok(h264::OutputDataType::Idr) => FrameKind::Key,
            Ok(h264::OutputDataType::I) => FrameKind::Intra,
            Ok(h264::OutputDataType::P) => FrameKind::Inter,
            Ok(h264::OutputDataType::B) => FrameKind::Bidirectional,
            _ => FrameKind::Unknown,
        },
        Codec::Hevc => match buffer.get(hevc::OUTPUT_DATA_TYPE) {
            Ok(hevc::OutputDataType::Idr) => FrameKind::Key,
            Ok(hevc::OutputDataType::I) => FrameKind::Intra,
            Ok(hevc::OutputDataType::P) => FrameKind::Inter,
            _ => FrameKind::Unknown,
        },
        Codec::Av1 => match buffer.get(av1::OUTPUT_FRAME_TYPE) {
            Ok(av1::OutputFrameType::Key) => FrameKind::Key,
            Ok(av1::OutputFrameType::IntraOnly) => FrameKind::Intra,
            Ok(av1::OutputFrameType::Inter) => FrameKind::Inter,
            Ok(av1::OutputFrameType::Switch) => FrameKind::Switch,
            Ok(av1::OutputFrameType::ShowExisting) => FrameKind::ShowExisting,
            _ => FrameKind::Unknown,
        },
    }
}

/// Turns the output of an encoder into an encoded frame. `None` when the
/// output is not a buffer, which an encoder does not produce.
fn encoded_frame(codec: Codec, data: crate::data::Data) -> Option<EncodedFrame> {
    let buffer = data.into_buffer().ok()?;
    let kind = frame_kind(codec, &buffer);
    Some(EncodedFrame { buffer, kind })
}

fn pause(pause: Pause) {
    match pause {
        Pause::Yield => std::thread::yield_now(),
        Pause::Brief => std::thread::sleep(Duration::from_millis(1)),
    }
}

/// The output side of the encoder component, for the loops of `pump`.
struct OutputPort<'a, S: FnMut(EncodedFrame)> {
    component: &'a Component,
    codec: Codec,
    sink: &'a mut S,
}

impl<S: FnMut(EncodedFrame)> Port for OutputPort<'_, S> {
    fn submit(&mut self, _with_input: bool) -> AmfResult {
        // This port has no input: it is only used to collect output.
        AmfResult::WrongState
    }

    fn query(&mut self) -> (AmfResult, bool) {
        let (result, data) = self.component.query_output();
        let had_data = data.is_some();
        if let Some(frame) = data.and_then(|data| encoded_frame(self.codec, data)) {
            (self.sink)(frame);
        }
        (result, had_data)
    }

    fn pause(&mut self, kind: Pause) {
        pause(kind);
    }
}

/// The encoder component with one pending input, for the loops of `pump`.
struct EncoderPort<'a, S: FnMut(EncodedFrame)> {
    component: &'a Component,
    input: &'a Surface,
    codec: Codec,
    sink: &'a mut S,
}

impl<S: FnMut(EncodedFrame)> Port for EncoderPort<'_, S> {
    fn submit(&mut self, _with_input: bool) -> AmfResult {
        self.component.submit_input(self.input)
    }

    fn query(&mut self) -> (AmfResult, bool) {
        OutputPort {
            component: self.component,
            codec: self.codec,
            sink: &mut *self.sink,
        }
        .query()
    }

    fn pause(&mut self, kind: Pause) {
        pause(kind);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_query_wait_is_one_frame_interval_rounded_up_with_a_floor() {
        assert_eq!(query_timeout_ms(Rate::new(30, 1)), 34);
        assert_eq!(query_timeout_ms(Rate::new(60, 1)), 17);
        assert_eq!(query_timeout_ms(Rate::new(30_000, 1001)), 34);
        assert_eq!(query_timeout_ms(Rate::new(24, 1)), 42);
        assert_eq!(query_timeout_ms(Rate::new(1, 1)), 1000);
        // Fast enough that the interval is below the floor.
        assert_eq!(query_timeout_ms(Rate::new(125, 1)), 8);
        assert_eq!(query_timeout_ms(Rate::new(240, 1)), MIN_QUERY_TIMEOUT_MS);
        // A frame rate of zero is read as 30.
        assert_eq!(query_timeout_ms(Rate::new(0, 1)), 34);
        assert_eq!(query_timeout_ms(Rate::new(30, 0)), 34);
        // No overflow at the edges.
        assert_eq!(query_timeout_ms(Rate::new(1, u32::MAX)), u32::MAX);
        assert_eq!(
            query_timeout_ms(Rate::new(u32::MAX, 1)),
            MIN_QUERY_TIMEOUT_MS
        );
    }

    #[test]
    fn constant_bitrate_caps_the_peak_and_every_frame() {
        let rate = RateControl::cbr(4_000_000, 133_332);
        assert_eq!(rate.peak_bitrate, rate.target_bitrate);
        assert_eq!(rate.max_frame_bits, rate.vbv_buffer_bits);
    }

    #[test]
    fn the_low_latency_configuration_takes_bgra_and_derives_the_query_wait() {
        let config = EncoderConfig::low_latency(
            Codec::Hevc,
            1280,
            720,
            Rate::new(60, 1),
            RateControl::cbr(3_000_000, 100_000),
            7200,
        );
        assert_eq!(config.input_format, SurfaceFormat::Bgra);
        assert_eq!(config.query_timeout_ms, 17);
        assert_eq!(config.keyframe_interval, 7200);
    }

    #[test]
    fn a_rate_update_is_complete_only_when_every_property_was_taken() {
        let ok = AmfResult::Ok;
        let update = RateUpdate {
            target_bitrate: ok,
            peak_bitrate: ok,
            vbv_buffer: ok,
            max_frame: ok,
        };
        assert!(update.is_complete());
        assert!(
            !RateUpdate {
                vbv_buffer: AmfResult::AccessDenied,
                ..update
            }
            .is_complete()
        );
    }
}

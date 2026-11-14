//! A low-latency hardware decoder session for H.264, HEVC and AV1.
//!
//! [`Decoder`] is the port of the AMF part of `AmfDecoder`
//! (`encdec/src/amd/amf_decoder.cpp`): it configures the decoder component of
//! a codec for a stream without frame reordering and runs the submit and
//! query loop with the state handling of [`decode_state`](crate::decode_state).
//!
//! Decoded pictures come out as [`Surface`]s in the memory of the context: on
//! a Direct3D 11 context they are NV12 textures, which
//! `Surface::dx11_texture` hands to a renderer without a copy.
//! [`Surface::convert`] to system memory is the fallback for a consumer that
//! needs the pixels.
//!
//! What is not here, because it is Direct3D work and not AMF: choosing the
//! adapter, checking the device for removal, and sharing a texture between a
//! Direct3D 11 and a Direct3D 12 device.

use std::time::Duration;

use crate::codec::Codec;
use crate::component::Component;
use crate::context::Context;
use crate::data::{Buffer, Surface};
use crate::encoder::RejectedProperty;
use crate::error::Error;
use crate::properties::decoder as props;
use crate::property::PropertyStorage;
use crate::pump::{self, Decoded, DecoderLost, Pause, Port};
use crate::result::AmfResult;
use crate::types::{MemoryType, SurfaceFormat};

/// The size a decoder is initialized with when the caller does not know the
/// size of the stream. The decoder takes the real size from the stream.
pub const DEFAULT_DECODER_SIZE: (u32, u32) = (1920, 1080);

/// How to open a [`Decoder`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecoderConfig {
    /// The codec.
    pub codec: Codec,
    /// The expected width of the stream, or 0 when it is not known.
    pub width: u32,
    /// The expected height of the stream, or 0 when it is not known.
    pub height: u32,
    /// The format of the decoded surfaces.
    pub output_format: SurfaceFormat,
    /// Decode without a reorder delay: every picture comes out as soon as it
    /// is decoded. Right for a stream without B-frames; wrong for one whose
    /// frames are stored out of display order.
    pub low_latency: bool,
}

impl DecoderConfig {
    /// The configuration of an interactive stream: NV12 output, no reorder
    /// delay.
    #[must_use]
    pub const fn low_latency(codec: Codec, width: u32, height: u32) -> Self {
        Self {
            codec,
            width,
            height,
            output_format: SurfaceFormat::Nv12,
            low_latency: true,
        }
    }
}

/// How [`Decoder::decode`] ended while the decoder is still usable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeOutcome {
    /// The decoder took the packet. Pictures that were ready went to the
    /// sink.
    Accepted,
    /// The decoder pushed back for
    /// [`MAX_BACKPRESSURE_RETRIES`](pump::MAX_BACKPRESSURE_RETRIES) attempts
    /// and the packet is given up. The stream needs a keyframe to continue
    /// cleanly. This happens when decoded surfaces are held and not dropped:
    /// the pool of the decoder is finite.
    Backpressured,
}

/// Why a decoder cannot go on.
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum DecodeError {
    /// The stream changed resolution. Open a new decoder and feed it this
    /// packet again.
    #[error("the stream changed resolution: the decoder must be opened again")]
    ResolutionChanged,
    /// The runtime failed. Open a new decoder; the stream needs a keyframe.
    #[error("the decoder failed in {call} with {result} and must be opened again")]
    Failed {
        /// The AMF method that failed.
        call: &'static str,
        /// What it returned.
        result: AmfResult,
    },
    /// An earlier call already lost the decoder.
    #[error("the decoder was lost by an earlier failure and must be opened again")]
    Lost,
    /// The input could not be prepared. The decoder is still usable unless
    /// [`Decoder::is_lost`] says otherwise.
    #[error("the input could not be prepared: {0}")]
    Input(#[source] Error),
}

/// A low-latency decoder session. See the [module documentation](self).
#[derive(Debug)]
pub struct Decoder {
    component: Component,
    context: Context,
    config: DecoderConfig,
    lost: bool,
    rejected: Vec<RejectedProperty>,
}

impl Decoder {
    /// Creates, configures and initializes the decoder of a codec.
    ///
    /// A low-latency property the runtime refuses does not fail the call; it
    /// is listed in [`Decoder::rejected_properties`].
    ///
    /// # Errors
    ///
    /// [`Error::Call`] when the component cannot be created or initialized:
    /// the hardware has no decoder for the codec.
    pub fn open(context: &Context, config: &DecoderConfig) -> Result<Self, Error> {
        let component = context.create_component(config.codec.decoder())?;
        let mut rejected = Vec::new();
        let mut note = |outcome: Result<(), Error>| {
            if let Err(Error::Property { property, result }) = outcome {
                rejected.push(RejectedProperty { property, result });
            }
        };
        if config.low_latency {
            note(component.set(props::REORDER_MODE, props::ReorderMode::LowLatency));
            note(component.set(props::LOW_LATENCY, true));
        }

        let (width, height) = if config.width == 0 || config.height == 0 {
            DEFAULT_DECODER_SIZE
        } else {
            (config.width, config.height)
        };
        component.init(config.output_format, width, height)?;
        Ok(Self {
            component,
            context: context.clone(),
            config: *config,
            lost: false,
            rejected,
        })
    }

    /// The codec of the session.
    #[must_use]
    pub const fn codec(&self) -> Codec {
        self.config.codec
    }

    /// The component, for properties this session does not set.
    #[must_use]
    pub const fn component(&self) -> &Component {
        &self.component
    }

    /// The context the session decodes on.
    #[must_use]
    pub const fn context(&self) -> &Context {
        &self.context
    }

    /// The properties the runtime refused when the session was opened.
    #[must_use]
    pub fn rejected_properties(&self) -> &[RejectedProperty] {
        &self.rejected
    }

    /// Whether a failure or a resolution change has ended this session. A
    /// lost session refuses every call; open a new one.
    #[must_use]
    pub const fn is_lost(&self) -> bool {
        self.lost
    }

    /// Records the loss of the decoder. The component is abandoned: it will
    /// be released without `Terminate`, which has nothing left to do after a
    /// failure and can block in the driver.
    fn lose(&mut self, lost: DecoderLost) -> DecodeError {
        self.lost = true;
        self.component.abandon();
        match lost {
            DecoderLost::ResolutionChanged => DecodeError::ResolutionChanged,
            DecoderLost::Submit(result) => DecodeError::Failed {
                call: "AMFComponent::SubmitInput",
                result,
            },
            DecoderLost::Query(result) => DecodeError::Failed {
                call: "AMFComponent::QueryOutput",
                result,
            },
        }
    }

    /// Decodes one compressed packet (an access unit) and hands every picture
    /// that is ready to `sink`.
    ///
    /// The packet is copied once, into a buffer of the runtime: the decoder
    /// may keep its input after the call returns, so it cannot borrow the
    /// caller's bytes. A caller that wants no copy receives the packet
    /// straight into a buffer from [`Context::alloc_buffer`] and calls
    /// [`Decoder::decode_buffer`].
    ///
    /// `pts` is the presentation time in units of 100 nanoseconds; it comes
    /// back on the decoded surface.
    ///
    /// A surface given to the sink belongs to the pool of the decoder until
    /// it is dropped. Drop surfaces as soon as they have been shown.
    ///
    /// # Errors
    ///
    /// See [`DecodeError`]. After [`DecodeError::ResolutionChanged`] or
    /// [`DecodeError::Failed`] the session is lost.
    pub fn decode(
        &mut self,
        packet: &[u8],
        pts: i64,
        sink: impl FnMut(Surface),
    ) -> Result<DecodeOutcome, DecodeError> {
        if self.lost {
            return Err(DecodeError::Lost);
        }
        if packet.is_empty() {
            return Err(DecodeError::Input(Error::InvalidArgument(
                "an empty packet",
            )));
        }
        let mut buffer = match self.context.alloc_buffer(MemoryType::Host, packet.len()) {
            Ok(buffer) => buffer,
            Err(error) => {
                // A context that cannot even allocate system memory is gone.
                if matches!(
                    error.result(),
                    Some(AmfResult::Fail | AmfResult::NotInitialized)
                ) {
                    self.lost = true;
                    self.component.abandon();
                }
                return Err(DecodeError::Input(error));
            }
        };
        match buffer.as_mut_slice() {
            Ok(bytes) if bytes.len() == packet.len() => bytes.copy_from_slice(packet),
            Ok(_) => {
                return Err(DecodeError::Input(Error::NullObject {
                    call: "AMFContext::AllocBuffer",
                }));
            }
            Err(error) => return Err(DecodeError::Input(error)),
        }
        buffer.set_pts(pts);
        self.decode_buffer(&buffer, sink)
    }

    /// Decodes one compressed packet that is already in a buffer of the
    /// runtime. See [`Decoder::decode`].
    ///
    /// # Errors
    ///
    /// See [`DecodeError`].
    pub fn decode_buffer(
        &mut self,
        packet: &Buffer,
        mut sink: impl FnMut(Surface),
    ) -> Result<DecodeOutcome, DecodeError> {
        if self.lost {
            return Err(DecodeError::Lost);
        }
        let mut port = DecoderPort {
            component: &self.component,
            input: Some(packet),
            sink: &mut sink,
        };
        match pump::decode_packet(&mut port) {
            Ok(Decoded::Accepted) => Ok(DecodeOutcome::Accepted),
            Ok(Decoded::Backpressured) => Ok(DecodeOutcome::Backpressured),
            Err(lost) => Err(self.lose(lost)),
        }
    }

    /// Hands pictures that are ready to `sink` without submitting a packet.
    /// Returns how many came.
    ///
    /// # Errors
    ///
    /// See [`DecodeError`].
    pub fn poll(&mut self, mut sink: impl FnMut(Surface)) -> Result<usize, DecodeError> {
        if self.lost {
            return Err(DecodeError::Lost);
        }
        let mut port = DecoderPort {
            component: &self.component,
            input: None,
            sink: &mut sink,
        };
        pump::poll_outputs(&mut port).map_err(|lost| self.lose(lost))
    }

    /// Discards the pictures the decoder holds and keeps its configuration:
    /// what to do before a jump in the stream. The next packet must be a
    /// keyframe.
    ///
    /// # Errors
    ///
    /// [`DecodeError::Failed`] when `Flush` fails; the session is lost.
    pub fn flush(&mut self) -> Result<(), DecodeError> {
        if self.lost {
            return Err(DecodeError::Lost);
        }
        match self.component.flush() {
            Ok(()) => Ok(()),
            Err(error) => {
                self.lost = true;
                self.component.abandon();
                Err(DecodeError::Failed {
                    call: "AMFComponent::Flush",
                    result: error.result().unwrap_or(AmfResult::Fail),
                })
            }
        }
    }
}

/// The decoder component with one pending input, for the loops of `pump`.
struct DecoderPort<'a, S: FnMut(Surface)> {
    component: &'a Component,
    input: Option<&'a Buffer>,
    sink: &'a mut S,
}

impl<S: FnMut(Surface)> Port for DecoderPort<'_, S> {
    fn submit(&mut self, with_input: bool) -> AmfResult {
        match self.input {
            Some(input) if with_input => self.component.submit_input(input),
            _ => self.component.continue_input(),
        }
    }

    fn query(&mut self) -> (AmfResult, bool) {
        let (result, data) = self.component.query_output();
        let had_data = data.is_some();
        // An object that comes with a result other than success is not a
        // picture; it is dropped, which releases it.
        if result.is_ok()
            && let Some(Ok(surface)) = data.map(crate::data::Data::into_surface)
        {
            (self.sink)(surface);
        }
        (result, had_data)
    }

    fn pause(&mut self, pause: Pause) {
        match pause {
            Pause::Yield => std::thread::yield_now(),
            Pause::Brief => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_low_latency_configuration_asks_for_nv12_without_reordering() {
        let config = DecoderConfig::low_latency(Codec::Av1, 0, 0);
        assert_eq!(config.output_format, SurfaceFormat::Nv12);
        assert!(config.low_latency);
        assert_eq!((config.width, config.height), (0, 0));
    }

    #[test]
    fn errors_say_what_to_do() {
        assert_eq!(
            DecodeError::ResolutionChanged.to_string(),
            "the stream changed resolution: the decoder must be opened again"
        );
        let failed = DecodeError::Failed {
            call: "AMFComponent::SubmitInput",
            result: AmfResult::Fail,
        };
        assert_eq!(
            failed.to_string(),
            "the decoder failed in AMFComponent::SubmitInput with AMF_FAIL (1) and must be opened again"
        );
    }
}

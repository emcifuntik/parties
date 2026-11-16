//! Decoding to system memory: the parser, the decoder and the sequence
//! policy put together, with NV12 frames as the result.
//!
//! This is the fallback path. It copies every frame from the GPU to host
//! memory, which the rules of this project allow only where the frame
//! cannot stay on the GPU ([`D3d12Decoder`](super::D3d12Decoder) is the
//! path that keeps it there). [`DecodeStats::host_copies`] counts those
//! copies, so a test can assert on them.

use super::decoder::{Decoder, DecoderConfig, Deinterlace, OutputEngine, SurfaceFormat};
use super::parser::{
    DisplayInfo, PacketFlags, Parser, ParserEvents, ParserOptions, PictureParams, VideoFormat,
};
use super::sequence::{SequenceFormat, SequenceState, can_reuse_decoder};
use super::{ChromaFormat, Cuvid, DecodeCapabilities};
use crate::codec::Codec;
use crate::cuda::{Context, PinnedBuffer};
use crate::error::{Error, Result};

/// How a [`HostDecoder`] sizes what it allocates on the GPU.
///
/// The defaults are what `tests/decoder_memory.rs` of `parties-encdec`
/// measured to cost least without slowing decoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostOptions {
    /// Decode surfaces beyond the minimum the parser announces for the
    /// sequence (the stream's reference pictures plus the one being
    /// decoded).
    pub surface_headroom: u32,
    /// How many pictures can be mapped at once.
    pub output_surfaces: u32,
    /// The largest coded width the decoder is sized for; zero for the
    /// stream's own.
    pub max_width: u32,
    /// The largest coded height, as [`max_width`](Self::max_width).
    pub max_height: u32,
    /// What the output stage does with interlaced pictures.
    pub deinterlace: Deinterlace,
    /// Which engine runs the output stage.
    pub engine: OutputEngine,
}

impl HostOptions {
    /// What the C++ decoder (and this one, until it was measured) made a
    /// session with: four surfaces of headroom and two output surfaces.
    pub const CPP: Self = Self {
        surface_headroom: super::sequence::MAPPED_SURFACE_HEADROOM,
        output_surfaces: 2,
        max_width: 0,
        max_height: 0,
        deinterlace: Deinterlace::Weave,
        engine: OutputEngine::VideoProcessor,
    };
}

impl Default for HostOptions {
    /// No headroom and one output surface: a picture is mapped, copied and
    /// unmapped inside the display callback, before the parser hands out
    /// the next, so nothing beyond the parser's minimum is ever in flight.
    fn default() -> Self {
        Self {
            surface_headroom: 0,
            output_surfaces: 1,
            ..Self::CPP
        }
    }
}

/// A decoded frame in system memory, NV12.
///
/// The planes are borrowed from the decoder's buffer and valid until the
/// callback that receives the frame returns.
#[derive(Debug, Clone, Copy)]
pub struct HostFrame<'a> {
    /// The width of the picture, in pixels.
    pub width: u32,
    /// The height of the picture, in pixels.
    pub height: u32,
    /// The timestamp of the packet the picture came in.
    pub timestamp: i64,
    /// The luma plane: `height` rows of `width` bytes.
    pub luma: &'a [u8],
    /// The chroma plane: interleaved U and V, `(height + 1) / 2` rows of
    /// [`chroma_stride`](HostFrame::chroma_stride) bytes.
    pub chroma: &'a [u8],
    /// Bytes per row of the chroma plane: the width, rounded up to even.
    pub chroma_stride: usize,
}

/// Counters of a decoder, since it was created.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DecodeStats {
    /// Sequence headers seen.
    pub sequences: u64,
    /// Of those, how many kept the decoder that existed.
    pub decoder_reuses: u64,
    /// Of those, how many built a decoder.
    pub decoder_creations: u64,
    /// Pictures handed to the decoder.
    pub pictures: u64,
    /// Frames delivered.
    pub frames: u64,
    /// Frames copied from the GPU to host memory.
    pub host_copies: u64,
    /// Frames copied on the GPU, from the decoder's surface into an output
    /// texture: one for every frame the Direct3D 12 path delivers.
    pub gpu_copies: u64,
    /// Frames that were decoded but not delivered because every output
    /// surface was still held by the consumer.
    pub frames_skipped: u64,
}

struct State {
    cuvid: Cuvid,
    context: Context,
    codec: Codec,
    capabilities: DecodeCapabilities,
    options: HostOptions,
    sequence: SequenceState,
    /// The parser's minimum for the current sequence.
    minimum_surfaces: u32,
    // The frame buffer is declared before the decoder and so dropped
    // first; the two do not depend on each other.
    buffer: Option<PinnedBuffer>,
    decoder: Option<Decoder>,
    stats: DecodeStats,
}

/// A decoder that delivers NV12 frames in system memory.
pub struct HostDecoder {
    // Dropped before the decoder it feeds, as the C++ does.
    parser: Parser,
    state: State,
}

impl HostDecoder {
    /// Creates a decoder for `codec` in `context`.
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when the GPU does not decode the codec in
    /// 4:2:0 at 8 bits.
    pub fn new(cuvid: &Cuvid, context: &Context, codec: Codec) -> Result<Self> {
        Self::with_options(cuvid, context, codec, HostOptions::default())
    }

    /// [`new`](Self::new), with the sizes of what the decoder allocates.
    ///
    /// # Errors
    ///
    /// As [`new`](Self::new), and [`Error::InvalidArgument`] for no output
    /// surface.
    pub fn with_options(
        cuvid: &Cuvid,
        context: &Context,
        codec: Codec,
        options: HostOptions,
    ) -> Result<Self> {
        if options.output_surfaces == 0 {
            return Err(Error::InvalidArgument("a decoder needs an output surface"));
        }
        let capabilities = cuvid.decode_capabilities(context, codec, ChromaFormat::Yuv420, 8)?;
        if !capabilities.supported {
            return Err(Error::Unsupported(format!(
                "this GPU does not decode {codec}"
            )));
        }
        let parser = Parser::new(cuvid, codec, ParserOptions::default())?;
        Ok(Self {
            parser,
            state: State {
                cuvid: cuvid.clone(),
                context: context.clone(),
                codec,
                capabilities,
                options,
                sequence: SequenceState::default(),
                minimum_surfaces: 0,
                buffer: None,
                decoder: None,
                stats: DecodeStats::default(),
            },
        })
    }

    /// Decodes one access unit. `on_frame` is called for every frame that
    /// becomes ready, before the call returns; with streams that have no
    /// B-frames that is the frame of this access unit.
    ///
    /// # Errors
    ///
    /// On any error the chain of reference pictures is broken: drop what
    /// follows up to the next keyframe, and ask the sender for one.
    /// [`Error::is_device_lost`] tells when the decoder itself has to be
    /// created again.
    pub fn decode(
        &mut self,
        access_unit: &[u8],
        timestamp: i64,
        mut on_frame: impl FnMut(&HostFrame<'_>),
    ) -> Result<()> {
        // Once for the whole call; the objects underneath bind again, which
        // nests and is cheap.
        let context = self.state.context.clone();
        let _bound = context.bind()?;
        let mut handler = Handler {
            state: &mut self.state,
            on_frame: &mut on_frame,
        };
        let flags = PacketFlags {
            end_of_picture: true,
            discontinuity: false,
        };
        self.parser
            .parse(access_unit, timestamp, flags, &mut handler)
    }

    /// Delivers the frames the parser still holds, at the end of a stream.
    pub fn flush(&mut self, mut on_frame: impl FnMut(&HostFrame<'_>)) -> Result<()> {
        let context = self.state.context.clone();
        let _bound = context.bind()?;
        let mut handler = Handler {
            state: &mut self.state,
            on_frame: &mut on_frame,
        };
        self.parser.flush(&mut handler)
    }

    /// The codec the decoder was created for.
    #[must_use]
    pub fn codec(&self) -> Codec {
        self.state.codec
    }

    /// The counters of the decoder.
    #[must_use]
    pub fn stats(&self) -> DecodeStats {
        self.state.stats
    }

    /// The decode surfaces of the current sequence: the parser's minimum
    /// and how many the decoder was made with. `None` before the first
    /// sequence.
    #[must_use]
    pub fn decode_surfaces(&self) -> Option<(u32, u32)> {
        self.state.sequence.decoder_active.then_some((
            self.state.minimum_surfaces,
            self.state.sequence.decode_surfaces,
        ))
    }
}

impl core::fmt::Debug for HostDecoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("HostDecoder")
            .field("codec", &self.state.codec)
            .field("sequence", &self.state.sequence)
            .finish_non_exhaustive()
    }
}

struct Handler<'a> {
    state: &'a mut State,
    on_frame: &'a mut dyn FnMut(&HostFrame<'_>),
}

/// The checks every decoding path makes on a sequence before it builds a
/// decoder: a picture this crate can output, within what the GPU decodes.
pub(crate) fn check_sequence(
    format: &VideoFormat,
    sequence: &SequenceFormat,
    capabilities: &DecodeCapabilities,
) -> Result<()> {
    if format.bit_depth_luma != 8 || format.bit_depth_chroma != 8 {
        // The frames are 8-bit NV12; a deeper stream would have to be
        // output as P016, which nothing downstream takes yet.
        return Err(Error::UnsupportedStream("more than 8 bits per sample"));
    }
    if format.chroma != Some(ChromaFormat::Yuv420) {
        return Err(Error::UnsupportedStream("chroma format other than 4:2:0"));
    }
    if sequence.coded_width > capabilities.max_width
        || sequence.coded_height > capabilities.max_height
    {
        return Err(Error::Unsupported(format!(
            "{} x {} is larger than the {} x {} this GPU decodes",
            sequence.coded_width,
            sequence.coded_height,
            capabilities.max_width,
            capabilities.max_height
        )));
    }
    Ok(())
}

/// The sizes of the two planes of an NV12 picture without padding.
fn plane_lengths(width: u32, height: u32) -> Option<(usize, usize)> {
    let luma = (width as usize).checked_mul(height as usize)?;
    let chroma = ((width as usize).checked_add(1)? & !1).checked_mul(height.div_ceil(2) as usize)?;
    Some((luma, chroma))
}

impl ParserEvents for Handler<'_> {
    fn sequence(&mut self, format: &VideoFormat) -> Result<u32> {
        let state = &mut *self.state;
        state.stats.sequences += 1;
        let Some(sequence) = SequenceFormat::from_stream(
            format.coded_width,
            format.coded_height,
            format.display_area,
            format.bit_depth_luma,
            format.min_decode_surfaces,
        ) else {
            // A header without a picture: keep what there is.
            return Ok(state.sequence.decode_surfaces.max(1));
        };
        if can_reuse_decoder(&state.sequence, &sequence) {
            state.stats.decoder_reuses += 1;
            return Ok(state.sequence.decode_surfaces);
        }

        // The old decoder goes first, so that the two never exist together.
        state.decoder = None;
        state.sequence = SequenceState::default();
        check_sequence(format, &sequence, &state.capabilities)?;

        let options = state.options;
        let surfaces = sequence
            .minimum_decode_surfaces
            .saturating_add(options.surface_headroom)
            .max(1);
        let config = DecoderConfig {
            codec: state.codec,
            coded_width: sequence.coded_width,
            coded_height: sequence.coded_height,
            chroma: ChromaFormat::Yuv420,
            bit_depth: 8,
            decode_surfaces: surfaces,
            output: SurfaceFormat::Nv12,
            display_area: Some(format.display_area),
            target_width: sequence.width,
            target_height: sequence.height,
            output_surfaces: options.output_surfaces,
            max_width: options.max_width,
            max_height: options.max_height,
            deinterlace: options.deinterlace,
            engine: options.engine,
        };
        let decoder = Decoder::new(&state.cuvid, &state.context, &config)?;

        let (luma, chroma) = plane_lengths(sequence.width, sequence.height)
            .ok_or(Error::InvalidArgument("picture size"))?;
        let needed = luma + chroma;
        if state
            .buffer
            .as_ref()
            .is_none_or(|buffer| buffer.len() < needed)
        {
            // Release the old buffer before allocating its replacement.
            state.buffer = None;
            state.buffer = Some(state.context.alloc_pinned(needed)?);
        }

        state.decoder = Some(decoder);
        state.sequence = SequenceState::created(&sequence, surfaces);
        state.minimum_surfaces = sequence.minimum_decode_surfaces;
        state.stats.decoder_creations += 1;
        Ok(surfaces)
    }

    fn decode(&mut self, picture: &mut PictureParams<'_>) -> Result<()> {
        let state = &mut *self.state;
        let decoder = state
            .decoder
            .as_mut()
            .ok_or(Error::UnsupportedStream("a picture before a sequence"))?;
        decoder.decode(picture)?;
        state.stats.pictures += 1;
        Ok(())
    }

    fn display(&mut self, info: &DisplayInfo) -> Result<()> {
        let state = &mut *self.state;
        let (Some(decoder), Some(buffer)) = (state.decoder.as_mut(), state.buffer.as_mut()) else {
            return Err(Error::UnsupportedStream("a picture before a sequence"));
        };
        let (width, height) = (state.sequence.width, state.sequence.height);
        let (luma_len, chroma_len) =
            plane_lengths(width, height).ok_or(Error::InvalidArgument("picture size"))?;
        let (luma, chroma) = buffer.as_mut_slice().split_at_mut(luma_len);
        let chroma = &mut chroma[..chroma_len];
        let chroma_stride = {
            let mapped = decoder.map(info)?;
            mapped.copy_to_host(luma, chroma)?;
            mapped.chroma_row_bytes()
        };
        state.stats.host_copies += 1;
        state.stats.frames += 1;
        (self.on_frame)(&HostFrame {
            width,
            height,
            timestamp: info.timestamp,
            luma,
            chroma,
            chroma_stride,
        });
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nvdec::sequence::DisplayArea;

    fn format(bit_depth: u32, chroma: Option<ChromaFormat>) -> VideoFormat {
        VideoFormat {
            codec: Some(Codec::Hevc),
            raw_codec: 0,
            coded_width: 1920,
            coded_height: 1088,
            display_area: DisplayArea {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            },
            chroma,
            raw_chroma: 1,
            bit_depth_luma: bit_depth,
            bit_depth_chroma: bit_depth,
            min_decode_surfaces: 4,
            progressive: true,
            frame_rate: (60, 1),
        }
    }

    fn capabilities(max_width: u32, max_height: u32) -> DecodeCapabilities {
        DecodeCapabilities {
            codec: Codec::Hevc,
            chroma: ChromaFormat::Yuv420,
            bit_depth: 8,
            supported: true,
            min_width: 144,
            min_height: 144,
            max_width,
            max_height,
            max_macroblocks: 0,
            output_format_mask: 1,
            decoder_engines: 1,
        }
    }

    fn sequence_of(format: &VideoFormat) -> SequenceFormat {
        SequenceFormat::from_stream(
            format.coded_width,
            format.coded_height,
            format.display_area,
            format.bit_depth_luma,
            format.min_decode_surfaces,
        )
        .expect("a picture")
    }

    #[test]
    fn a_stream_this_path_cannot_output_is_refused_before_a_decoder_is_built() {
        let caps = capabilities(8192, 8192);
        let eight = format(8, Some(ChromaFormat::Yuv420));
        assert_eq!(check_sequence(&eight, &sequence_of(&eight), &caps), Ok(()));

        let ten = format(10, Some(ChromaFormat::Yuv420));
        assert_eq!(
            check_sequence(&ten, &sequence_of(&ten), &caps),
            Err(Error::UnsupportedStream("more than 8 bits per sample"))
        );
        let full = format(8, Some(ChromaFormat::Yuv444));
        assert_eq!(
            check_sequence(&full, &sequence_of(&full), &caps),
            Err(Error::UnsupportedStream("chroma format other than 4:2:0"))
        );
        let unknown = format(8, None);
        assert!(check_sequence(&unknown, &sequence_of(&unknown), &caps).is_err());

        let small = capabilities(1280, 720);
        assert!(matches!(
            check_sequence(&eight, &sequence_of(&eight), &small),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn a_session_is_made_with_the_parsers_minimum_and_one_output_surface() {
        let options = HostOptions::default();
        assert_eq!(options.surface_headroom, 0);
        assert_eq!(options.output_surfaces, 1);
        // Sized for the stream, not for a larger one.
        assert_eq!((options.max_width, options.max_height), (0, 0));
        assert_eq!(options.deinterlace, Deinterlace::Weave);
        assert_eq!(options.engine, OutputEngine::VideoProcessor);
        // What the C++ made, kept to measure against.
        assert_eq!(HostOptions::CPP.surface_headroom, 4);
        assert_eq!(HostOptions::CPP.output_surfaces, 2);
    }

    #[test]
    fn planes_are_sized_without_padding() {
        assert_eq!(plane_lengths(1280, 720), Some((921_600, 460_800)));
        // Odd sizes round the chroma plane up to whole pairs and rows.
        assert_eq!(plane_lengths(5, 3), Some((15, 12)));
        assert_eq!(plane_lengths(0, 0), Some((0, 0)));
    }
}

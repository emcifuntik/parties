//! The MediaCodec decoder.
//!
//! - **Made at once.** The codec is made and started with the decoder, so
//!   that a phone that cannot make it sends the selection on to the next
//!   backend. A codec that failed is dropped, and the next keyframe gets a
//!   new one.
//! - **A stream may change.** A keyframe with other parameter sets gets a new
//!   codec too: whether a running one can follow differs from phone to
//!   phone.
//! - **The newest picture.** One call may find several pictures ready. The
//!   live view wants the last; the others are given back unread.
//! - **Images first, memory after them.** With a card that draws them the
//!   pictures are rendered into hardware buffers (`image_reader`). Where the
//!   system makes no such images for a new decoder, that decoder reads its
//!   pictures into memory. Where they fail later, the caller is told
//!   ([`DecodeError::NotOnTheCard`]) and makes a decoder that is not told of
//!   the card, for the rest of the stream.

use std::time::{Duration, Instant};

use super::codec::{Failure, Output, OutputBuffer, RunningCodec};
use super::flight::Flight;
use super::image_reader::PictureReader;
use super::image_rules::{MissedImages, Slot};
use super::picture_layout::{OutputFormat, copy_picture};
use super::{HardwareDecoder, first_of_each_codec, stream_header, stream_size};
use crate::codec::{Backend, CodecSet};
use crate::config::DecoderConfig;
use crate::decoder::{DecoderInfo, VideoDecoder};
use crate::error::{CreateError, DecodeError};
use crate::frame::{EncodedFrame, GpuFrame, Nv12Pool};
use crate::limits::{MAX_ENCODED_FRAME_BYTES, NV12_POOL_BUFFERS};
use crate::registry::DecoderFactory;

/// The size a codec is made for when nobody says one, as the look at what
/// the phone can do does not.
const USUAL_SIZE: (u32, u32) = (1920, 1080);

/// How long a call waits for a free input buffer. A codec has several, and
/// its pictures are taken meanwhile: one that has none for this long has
/// stalled.
const INPUT_WAIT: Duration = Duration::from_millis(100);

/// How long a call waits for the image of a picture that was rendered, and
/// for the card to have written it: as long as for the picture before
/// ([`PICTURE_WAIT`](super::flight::PICTURE_WAIT)). In the emulator it is
/// there in well under a millisecond. The picture is dropped after it.
const IMAGE_WAIT: Duration = Duration::from_millis(40);

/// The access unit cannot be decoded, for a reason the system has no status
/// for.
fn refused(reason: &'static str) -> DecodeError {
    Failure::misbehaved(reason).into()
}

/// A picture that waits in its buffer.
struct Ready {
    buffer: OutputBuffer,
    format: OutputFormat,
    timestamp: i64,
}

/// A codec with the stream it decodes.
struct Session {
    codec: RunningCodec,
    /// Where the codec renders its pictures; `None` when they are read.
    images: Option<Images>,
    /// What describes the stream ([`stream_header`]). Empty before the first
    /// keyframe.
    header: Vec<u8>,
    flight: Flight,
    /// The format of the buffers that come out now.
    format: OutputFormat,
}

/// The images of one codec.
#[derive(Debug)]
struct Images {
    reader: PictureReader,
    missed: MissedImages,
}

impl Images {
    fn new(size: (u32, u32)) -> Result<Self, Failure> {
        Ok(Self {
            reader: PictureReader::new(size)?,
            missed: MissedImages::default(),
        })
    }

    /// Has `codec` render `ready`, and takes the image. `None` when it did
    /// not come in time; [`DecodeError::NotOnTheCard`] when none will.
    fn render(
        &mut self,
        codec: &RunningCodec,
        ready: &Ready,
        slot: Slot,
    ) -> Result<Option<GpuFrame>, DecodeError> {
        let time_ns = ready.buffer.time_us.saturating_mul(1000);
        codec
            .render(ready.buffer, time_ns)
            .map_err(Failure::of_images)?;
        let deadline = Instant::now() + IMAGE_WAIT;
        let picture = self
            .reader
            .picture(time_ns, ready.timestamp, slot, deadline)
            .map_err(Failure::of_images)?;
        if self.missed.gives_up(picture.is_some()) {
            return Err(Failure::misbehaved("the images of the pictures do not come").of_images());
        }
        Ok(picture)
    }
}

/// Where pictures go that are handed out, and what became of the others.
struct Outlet {
    pool: Nv12Pool,
    /// Pictures that were dropped because every image was out.
    without_image: u64,
}

impl Session {
    fn new(
        decoder: &HardwareDecoder,
        size: (u32, u32),
        header: Vec<u8>,
        to_images: bool,
    ) -> Result<Self, CreateError> {
        let images = to_images.then(|| Images::new(size)).transpose()?;
        let surface = match &images {
            Some(images) => Some(images.reader.window()?),
            None => None,
        };
        Ok(Self {
            codec: RunningCodec::start(decoder, size, surface.as_ref())?,
            images,
            header,
            flight: Flight::new(),
            format: OutputFormat::default(),
        })
    }

    /// Takes everything that came out, and keeps the newest picture in
    /// `newest`.
    fn take_ready(&mut self, newest: &mut Option<Ready>) -> Result<(), DecodeError> {
        while let Some(output) = self.codec.output()? {
            let buffer = match output {
                Output::Format(format) => {
                    self.format = format;
                    continue;
                }
                Output::Buffer(buffer) => buffer,
            };
            let timestamp = self.flight.picture_came(buffer.time_us);
            let passed_over = match timestamp.filter(|_| !buffer.is_empty()) {
                Some(timestamp) => newest.replace(Ready {
                    buffer,
                    format: self.format,
                    timestamp,
                }),
                None => {
                    self.codec.give_back(buffer)?;
                    None
                }
            };
            if let Some(older) = passed_over {
                self.codec.give_back(older.buffer)?;
            }
        }
        Ok(())
    }

    /// The picture of `ready`: in its image, or copied. `None` when it had
    /// to be dropped.
    fn hand_out(
        &mut self,
        ready: &Ready,
        outlet: &mut Outlet,
    ) -> Result<Option<GpuFrame>, DecodeError> {
        let Some(images) = &mut self.images else {
            return self.codec.read(ready.buffer, |bytes| {
                copy_picture(&ready.format, bytes, &outlet.pool, ready.timestamp)
            });
        };
        let Some(slot) = images.reader.slot() else {
            outlet.without_image = outlet.without_image.saturating_add(1);
            self.codec.give_back(ready.buffer)?;
            return Ok(None);
        };
        images.render(&self.codec, ready, slot)
    }

    /// Gives the codec one access unit and waits for its picture as long as
    /// this codec is worth waiting for.
    fn decode(
        &mut self,
        frame: &EncodedFrame,
        outlet: &mut Outlet,
    ) -> Result<Option<GpuFrame>, DecodeError> {
        let start = Instant::now();
        self.flight.call_starts(start);
        let mut newest = None;
        let deadline = start + INPUT_WAIT;
        let input = loop {
            self.take_ready(&mut newest)?;
            if let Some(input) = self.codec.input() {
                break input;
            }
            if !self.codec.wait(deadline, true) {
                return Err(refused("the codec takes no input"));
            }
        };
        let time_us = self
            .flight
            .unit_queued(frame.timestamp)
            .ok_or_else(|| refused("the codec takes units and gives no picture"))?;
        self.codec.queue(input, &frame.data, time_us)?;

        let deadline = Instant::now() + self.flight.longest_wait();
        let mut waited = false;
        loop {
            self.take_ready(&mut newest)?;
            if !self.flight.waits() {
                break;
            }
            waited = true;
            if !self.codec.wait(deadline, false) {
                self.flight.waited_in_vain();
                break;
            }
        }
        let picture = match newest {
            Some(ready) => self.hand_out(&ready, outlet)?,
            None => None,
        };
        self.flight.call_ends(Instant::now(), waited);
        Ok(picture)
    }
}

/// A decoder of the phone. See the module documentation of
/// [`media_codec`](super).
pub struct MediaCodecDecoder {
    decoder: HardwareDecoder,
    /// The size the sender announced, or [`USUAL_SIZE`].
    size: (u32, u32),
    /// `None` after a failure, until the next keyframe.
    session: Option<Session>,
    /// Whether its codecs render into images: settled when it is made.
    to_images: bool,
    /// Why they do not, although a card draws them.
    no_images: Option<CreateError>,
    outlet: Outlet,
}

impl MediaCodecDecoder {
    /// Makes and starts the codec of `decoder` for `config`.
    ///
    /// # Errors
    ///
    /// [`CreateError::UnsupportedCodec`] when `decoder` is for another codec
    /// than `config`; [`CreateError::Unavailable`] and
    /// [`CreateError::Backend`] when the system does not make or start it,
    /// as when all its instances are in use.
    pub fn new(decoder: HardwareDecoder, config: &DecoderConfig) -> Result<Self, CreateError> {
        config.validate()?;
        if decoder.codec != config.codec {
            return Err(CreateError::UnsupportedCodec {
                backend: Backend::MediaCodec,
                codec: config.codec,
            });
        }
        let size = if config.width == 0 {
            USUAL_SIZE
        } else {
            (config.width, config.height)
        };
        let with_images = config
            .card
            .map(|_| Session::new(&decoder, size, Vec::new(), true));
        let to_images = matches!(with_images, Some(Ok(_)));
        let (session, no_images) = match with_images {
            Some(Ok(session)) => (session, None),
            without => (
                Session::new(&decoder, size, Vec::new(), false)?,
                without.and_then(Result::err),
            ),
        };
        Ok(Self {
            decoder,
            size,
            session: Some(session),
            to_images,
            no_images,
            outlet: Outlet {
                pool: Nv12Pool::new(NV12_POOL_BUFFERS),
                without_image: 0,
            },
        })
    }

    /// How many pictures were decoded and dropped because every image or
    /// every buffer was still held. Only the tests read it: this crate writes
    /// no log, and a pipeline knows its decoder as a [`VideoDecoder`].
    #[must_use]
    pub fn dropped_pictures(&self) -> u64 {
        self.outlet.without_image + self.outlet.pool.exhausted()
    }

    /// Makes the codec fit the keyframe `data`: nothing when the stream goes
    /// on as it was.
    fn follow(&mut self, data: &[u8]) -> Result<(), DecodeError> {
        let Some(header) = stream_header(self.decoder.codec, data) else {
            // A keyframe of a stream that is known may do without it.
            return match &self.session {
                Some(session) if !session.header.is_empty() => Ok(()),
                _ => Err(refused("a keyframe without the description of its stream")),
            };
        };
        let size = stream_size(self.decoder.codec, &header, self.size)
            .ok_or_else(|| refused("a stream of larger pictures than there are"))?;
        match &mut self.session {
            Some(session) if session.header == header => return Ok(()),
            Some(session) if session.header.is_empty() => {
                session.header = header;
                return Ok(());
            }
            _ => {}
        }
        // The old one first: a phone has so many decoders.
        self.session = None;
        let to_images = self.to_images;
        let session =
            Session::new(&self.decoder, size, header, to_images).map_err(|error| match error {
                // Whether it was for the images, a decoder in memory finds out.
                CreateError::Backend(failure) if to_images => DecodeError::NotOnTheCard(failure),
                CreateError::Backend(failure) => DecodeError::Corrupt(failure),
                _ => refused("no codec could be made for the stream"),
            })?;
        self.session = Some(session);
        Ok(())
    }

    fn decode_unit(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        if frame.data.len() > MAX_ENCODED_FRAME_BYTES {
            return Err(DecodeError::FrameTooLarge {
                len: frame.data.len(),
                max: MAX_ENCODED_FRAME_BYTES,
            });
        }
        if frame.data.is_empty() {
            return Err(refused("an empty access unit"));
        }
        if frame.keyframe {
            self.follow(&frame.data)?;
        }
        match &mut self.session {
            Some(session) if !session.header.is_empty() => session.decode(frame, &mut self.outlet),
            _ => Err(refused("no keyframe yet")),
        }
    }
}

impl VideoDecoder for MediaCodecDecoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        if frame.codec != self.decoder.codec {
            return Err(DecodeError::WrongCodec {
                expected: self.decoder.codec,
                got: frame.codec,
            });
        }
        let result = self.decode_unit(frame);
        // The references are gone, and some failures leave a codec that does
        // nothing any more. One that decoded nothing yet is as good as new.
        let used = |session: &Session| !session.header.is_empty();
        if result.is_err() && self.session.as_ref().is_some_and(used) {
            self.session = None;
        }
        result
    }

    /// Drops the pictures the codec holds back, with the codec: after this
    /// there are none, and the next unit has to be a keyframe.
    fn flush(&mut self) -> Result<Option<GpuFrame>, DecodeError> {
        self.session = None;
        Ok(None)
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: Backend::MediaCodec,
            codec: self.decoder.codec,
        }
    }
}

impl core::fmt::Debug for MediaCodecDecoder {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("MediaCodecDecoder")
            .field("decoder", &self.decoder)
            .field("size", &self.size)
            .field("to_images", &self.to_images)
            .field("no_images", &self.no_images)
            .field("format", &self.session.as_ref().map(|it| it.format))
            .finish_non_exhaustive()
    }
}

/// Makes [`MediaCodecDecoder`]s for the
/// [`Registry`](crate::registry::Registry), with the decoders the phone was
/// found to have.
#[derive(Clone, Debug)]
pub struct MediaCodecDecoderFactory {
    /// At most one for each codec.
    decoders: Vec<HardwareDecoder>,
}

impl MediaCodecDecoderFactory {
    /// Of the first decoder of each codec in `decoders`
    /// ([`first_of_each_codec`]).
    #[must_use]
    pub fn new(decoders: Vec<HardwareDecoder>) -> Self {
        Self {
            decoders: first_of_each_codec(decoders),
        }
    }
}

impl DecoderFactory for MediaCodecDecoderFactory {
    fn backend(&self) -> Backend {
        Backend::MediaCodec
    }

    fn codecs(&self) -> Option<CodecSet> {
        let codecs: CodecSet = self.decoders.iter().map(|decoder| decoder.codec).collect();
        (!codecs.is_empty()).then_some(codecs)
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        let decoder = self
            .decoders
            .iter()
            .find(|decoder| decoder.codec == config.codec)
            .ok_or(CreateError::UnsupportedCodec {
                backend: Backend::MediaCodec,
                codec: config.codec,
            })?;
        Ok(Box::new(MediaCodecDecoder::new(decoder.clone(), config)?))
    }
}

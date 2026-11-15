//! An encoder that does not keep to its target, for the tests of what a
//! share does when the server refuses its frames for a role limit.
//!
//! A share clamps its target to the limits of the member's roles, and an
//! encoder that keeps to its target never comes near what the server
//! refuses (five quarters of a limit). The server refuses frames of a real
//! share only when the encoder makes more than it was asked for, which
//! hardware encoders do on content they did not expect. [`GreedyFactory`]
//! is that, made exact: OpenH264 whose every access unit is padded with
//! filler data (NAL unit type 12, which a decoder skips) up to the rate
//! the test names. The pictures stay what the pattern drew.
//!
//! It is registered under the name of a vendor backend so that the
//! selection tries it before the plain OpenH264. Nothing of it is in the
//! engine: a host is made of the public parts every shell uses
//! ([`VideoHost::new`], [`Codecs::new`], [`Registry::register_encoder`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use parties_core::VideoHost;
use parties_core::video::SyntheticSources;
use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, EncodeError, EncodedFrame, EncoderConfig,
    EncoderFactory, EncoderInfo, GpuFrame, Platform, Registry, VideoEncoder,
};
use parties_video::Codecs;

/// How much an encoder makes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appetite {
    /// This many percent of the target it is given: it follows its target,
    /// and overshoots it by a fixed factor.
    Percent(u32),
    /// This many bits a second, whatever its target.
    Fixed(u32),
}

/// What the encoders of a [`GreedyFactory`] were last told, for the test
/// to read.
#[derive(Debug, Default)]
pub struct Told {
    /// The last target bitrate an encoder was made with or set to, in bits
    /// a second.
    pub target_bps: AtomicU32,
    /// The frame rate the last encoder was made for.
    pub fps: AtomicU32,
    /// How many encoders were made.
    pub made: AtomicU32,
}

/// Makes OpenH264 encoders whose output is padded to an [`Appetite`].
pub struct GreedyFactory {
    appetite: Appetite,
    told: Arc<Told>,
}

impl EncoderFactory for GreedyFactory {
    fn backend(&self) -> Backend {
        Backend::Nvenc
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(
        &self,
        config: &EncoderConfig,
        codec: Codec,
    ) -> Result<Box<dyn VideoEncoder>, CreateError> {
        let inner = OpenH264EncoderFactory.create(config, codec)?;
        self.told.target_bps.store(config.bitrate, Ordering::SeqCst);
        self.told.fps.store(config.fps, Ordering::SeqCst);
        self.told.made.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(GreedyEncoder {
            inner,
            appetite: self.appetite,
            told: Arc::clone(&self.told),
            target_bps: config.bitrate,
            fps: config.fps.max(1),
            owed: 0,
        }))
    }
}

struct GreedyEncoder {
    inner: Box<dyn VideoEncoder>,
    appetite: Appetite,
    told: Arc<Told>,
    target_bps: u32,
    fps: u32,
    /// Bytes the output is behind its appetite (negative: ahead, after a
    /// keyframe).
    owed: i64,
}

/// The shortest filler unit: a start code, the unit's header and the
/// trailing bits.
const FILLER_MIN: i64 = 6;

impl GreedyEncoder {
    /// Pads an access unit so that the output keeps up with the appetite.
    fn pad(&mut self, data: &mut Vec<u8>) {
        let rate = match self.appetite {
            Appetite::Percent(percent) => u64::from(self.target_bps) * u64::from(percent) / 100,
            Appetite::Fixed(bps) => u64::from(bps),
        };
        let per_frame = i64::try_from(rate / 8 / u64::from(self.fps)).unwrap_or(i64::MAX);
        let len = i64::try_from(data.len()).unwrap_or(i64::MAX);
        // What a large keyframe is ahead is not held against more than a
        // few frames.
        self.owed = (self.owed + per_frame - len).max(-4 * per_frame);
        if self.owed < FILLER_MIN {
            return;
        }
        // Filler data: nal_ref_idc 0, nal_unit_type 12, bytes of 0xFF and
        // the trailing bits. No start code can appear inside it.
        let fill = usize::try_from(self.owed - FILLER_MIN).unwrap_or(0);
        data.extend_from_slice(&[0, 0, 0, 1, 0x0C]);
        data.resize(data.len() + fill, 0xFF);
        data.push(0x80);
        self.owed = 0;
    }
}

impl VideoEncoder for GreedyEncoder {
    fn encode(
        &mut self,
        frame: &GpuFrame,
        force_keyframe: bool,
    ) -> Result<Option<EncodedFrame>, EncodeError> {
        let mut encoded = self.inner.encode(frame, force_keyframe)?;
        if let Some(encoded) = &mut encoded {
            self.pad(&mut encoded.data);
        }
        Ok(encoded)
    }

    fn set_bitrate(&mut self, bits_per_second: u32) {
        self.target_bps = bits_per_second;
        self.told
            .target_bps
            .store(bits_per_second, Ordering::SeqCst);
        self.inner.set_bitrate(bits_per_second);
    }

    fn needs_reinit(&self) -> bool {
        self.inner.needs_reinit()
    }

    fn info(&self) -> EncoderInfo {
        EncoderInfo {
            backend: Backend::Nvenc,
            ..self.inner.info()
        }
    }
}

/// A video host of test patterns whose encoder has this appetite, and what
/// its encoders are told. It decodes H.264 with the software decoder.
pub fn greedy_host(appetite: Appetite) -> (VideoHost, Arc<Told>) {
    let told = Arc::new(Told::default());
    // The chain of Windows on every platform: it is the one with a vendor
    // backend before the software H.264.
    let mut primary = Registry::new(Platform::Windows);
    primary
        .register_encoder(Box::new(GreedyFactory {
            appetite,
            told: Arc::clone(&told),
        }))
        .expect("the vendor backend is in the chain");
    primary
        .register_decoder(Box::new(OpenH264DecoderFactory))
        .expect("OpenH264 is in the chain");
    let host = VideoHost::new(
        Codecs::new(Arc::new(primary), Arc::new(Registry::with_software())),
        CodecSet::of(Codec::H264),
        SyntheticSources,
    );
    (host, told)
}

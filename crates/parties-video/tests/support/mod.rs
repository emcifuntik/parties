//! What the end-to-end tests share: the software codecs, an in-memory link
//! between a send and a receive pipeline, codec test doubles, picture
//! quality.
//!
//! Nothing here touches a GPU, the screen or the network.

#![allow(dead_code, clippy::missing_panics_doc)]

pub mod doubles;
pub mod held_card;
pub mod link;

use std::sync::Arc;
use std::time::{Duration, Instant};

use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::backends::software_av1::SoftwareAv1Factory;
use parties_encdec::{Codec, CodecSet, I420Frame, Platform, Registry};
use parties_proto::ids::TrackId;
use parties_video::sizing::scale_i420;
use parties_video::source::synthetic::{
    INDEX_BITS, INDEX_BLOCK, SyntheticControl, SyntheticSource, read_index, render_detailed,
};
use parties_video::{
    Codecs, DisplayFrame, ReceiveConfig, ReceivePipeline, SendConfig, SendPipeline, clock,
};

#[allow(unused_imports)]
pub use link::{Link, LinkConfig, LossMode, RefusedFrame, RequestRelay};

/// The software backends, in a registry of the Windows chain on every
/// platform: the chains of the other platforms have no software H.264
/// (`parties_encdec::selection::encoder_order`), and the selection is the
/// same code everywhere.
pub fn software_registry() -> Registry {
    let mut registry = Registry::new(Platform::Windows);
    registry
        .register_encoder(Box::new(OpenH264EncoderFactory))
        .expect("OpenH264 is in the chain");
    registry
        .register_decoder(Box::new(OpenH264DecoderFactory))
        .expect("OpenH264 is in the chain");
    registry
        .register_decoder(Box::new(SoftwareAv1Factory))
        .expect("the AV1 decoder is in the chain");
    registry
}

/// Software codecs only, for both registries.
pub fn software_codecs() -> Codecs {
    let registry = Arc::new(software_registry());
    Codecs::new(Arc::clone(&registry), registry)
}

/// A primary registry of the software backends plus what `extend` adds
/// (test doubles), with the plain software registry as the fallback.
pub fn codecs_with(extend: impl FnOnce(&mut Registry)) -> Codecs {
    let mut primary = software_registry();
    extend(&mut primary);
    Codecs::new(Arc::new(primary), Arc::new(software_registry()))
}

/// A send configuration for H.264 (the software encoder).
pub fn h264_send(track: TrackId, fps: u32, bitrate: u32) -> SendConfig {
    let mut config = SendConfig::new(track);
    config.fps = fps;
    config.target_bitrate_bps = bitrate;
    config.preferred_codec = Codec::H264;
    config.allowed_codecs = CodecSet::ALL;
    config
}

/// A receive configuration that keeps every shown picture.
pub fn collecting_receive(track: TrackId) -> ReceiveConfig {
    let mut config = ReceiveConfig::new(track);
    config.picture_queue = 1024;
    config
}

/// What the pictures were rendered from: the sizes the source captured at,
/// and the texture.
#[derive(Clone, Debug, Default)]
pub struct Reference {
    pub sizes: Vec<(u32, u32)>,
    pub detail: u8,
}

impl Reference {
    /// The captured size a picture of `width` x `height` comes from: one
    /// of the sizes, or a larger one of the same aspect that the sender
    /// scaled down.
    fn source_of(&self, width: u32, height: u32) -> (u32, u32) {
        if self.sizes.contains(&(width, height)) {
            return (width, height);
        }
        self.sizes
            .iter()
            .copied()
            .find(|&(w, h)| {
                w > width && u64::from(w) * u64::from(height) == u64::from(h) * u64::from(width)
            })
            .unwrap_or((width, height))
    }
}

/// Reads the index of a picture scaled down from `source`.
fn read_scaled_index(frame: &I420Frame, source: (u32, u32)) -> Option<u32> {
    let (w, h) = (frame.width() as usize, frame.height() as usize);
    let (sw, sh) = (source.0 as usize, source.1 as usize);
    let block = INDEX_BLOCK as usize;
    let row = (block / 2) * h / sh;
    let mut index = 0;
    for bit in 0..INDEX_BITS as usize {
        let col = (bit * block + block / 2) * w / sw;
        if *frame.y().get(row * w + col)? > 128 {
            index |= 1 << bit;
        }
    }
    Some(index)
}

/// The luma PSNR of `decoded` against what the synthetic source rendered
/// for the index the picture carries (scaled as the sender did), in dB.
/// `None` when the index cannot be read.
pub fn psnr(decoded: &I420Frame, reference: &Reference) -> Option<(u32, f64)> {
    let size = (decoded.width(), decoded.height());
    let source = reference.source_of(size.0, size.1);
    let index = if source == size {
        read_index(decoded)?
    } else {
        read_scaled_index(decoded, source)?
    };
    let mut expected = render_detailed(index, source.0, source.1, reference.detail).ok()?;
    if source != size {
        expected = scale_i420(&expected, size.0, size.1).ok()?;
    }
    let squared: u64 = decoded
        .y()
        .iter()
        .zip(expected.y())
        .map(|(a, b)| {
            let d = i64::from(*a) - i64::from(*b);
            (d * d).unsigned_abs()
        })
        .sum();
    let mse = squared as f64 / decoded.y().len() as f64;
    let db = if mse == 0.0 {
        99.0
    } else {
        10.0 * (255.0 * 255.0 / mse).log10()
    };
    Some((index, db))
}
/// One picture as a test looks at it.
#[derive(Clone, Copy, Debug)]
pub struct Shown {
    pub frame_seq: u32,
    pub index: Option<u32>,
    pub width: u32,
    pub height: u32,
    pub keyframe: bool,
    pub psnr_db: Option<f64>,
    /// When the sender captured the picture, in the milliseconds of the
    /// wire ([`DisplayFrame::capture_ts_ms`]): the sender's own stamp,
    /// which a late thread of the receiver does not move.
    pub capture_ms: u32,
    /// From capture to decoded, in microseconds.
    pub latency_us: i64,
    pub decoded_at_us: i64,
    /// When the pipeline meant the picture to be shown from.
    pub due_at_us: i64,
    /// From capture to the moment the pipeline meant the picture to be
    /// shown from ([`DisplayFrame::due_us`]), in microseconds.
    pub due_latency_us: i64,
    /// From capture to the moment the sound captured with the picture is
    /// handed to the output device, as the pipeline placed it
    /// ([`DisplayFrame::sound_at_us`]), in microseconds.
    pub sound_latency_us: Option<i64>,
}

/// What a test learns from a shown picture.
pub fn inspect(frame: &DisplayFrame, reference: &Reference) -> Shown {
    // A hardware decoder's picture in memory is NV12: compared as I420.
    let converted = frame
        .picture
        .as_nv12()
        .and_then(|planes| planes.to_i420().ok());
    let planes = frame.picture.as_i420().or(converted.as_ref());
    let quality = planes.and_then(|planes| psnr(planes, reference));
    let latency_ms = clock::wire_ms(frame.decoded_at_us).wrapping_sub(frame.capture_ts_ms);
    let since_capture_us = |at_us: i64| {
        i64::from(
            clock::wire_ms(at_us)
                .wrapping_sub(frame.capture_ts_ms)
                .cast_signed(),
        ) * 1000
    };
    Shown {
        frame_seq: frame.frame_seq,
        index: quality.map(|(index, _)| index),
        width: frame.picture.width,
        height: frame.picture.height,
        keyframe: frame.keyframe,
        psnr_db: quality.map(|(_, db)| db),
        capture_ms: frame.capture_ts_ms,
        latency_us: i64::from(latency_ms.cast_signed()) * 1000,
        decoded_at_us: frame.decoded_at_us,
        due_at_us: frame.due_us,
        due_latency_us: since_capture_us(frame.due_us),
        sound_latency_us: frame.sound_at_us.map(since_capture_us),
    }
}

/// A sender and a receiver joined by a [`Link`].
pub struct Session {
    pub send: SendPipeline,
    pub receive: ReceivePipeline,
    pub link: Link,
    pub relay: RequestRelay,
    pub source: SyntheticControl,
    reference: Reference,
    shown: Vec<Shown>,
}

impl Session {
    /// Starts a receiver, the link and a sender of a synthetic source of
    /// `size` at `source_fps`.
    pub fn start(
        send: SendConfig,
        send_codecs: Codecs,
        receive: ReceiveConfig,
        receive_codecs: Codecs,
        link: LinkConfig,
        size: (u32, u32),
        source_fps: u32,
    ) -> Self {
        Self::start_detailed(
            send,
            send_codecs,
            receive,
            receive_codecs,
            link,
            size,
            source_fps,
            0,
        )
    }

    /// [`Session::start`] with a textured source ([`render_detailed`]).
    #[allow(clippy::too_many_arguments)]
    pub fn start_detailed(
        send: SendConfig,
        send_codecs: Codecs,
        receive: ReceiveConfig,
        receive_codecs: Codecs,
        link: LinkConfig,
        size: (u32, u32),
        source_fps: u32,
        detail: u8,
    ) -> Self {
        let relay = RequestRelay::new();
        let receive = ReceivePipeline::start(receive, receive_codecs, Box::new(relay.clone()))
            .expect("starts");
        let link = Link::new(link, receive.input());
        let source = SyntheticSource::new(size.0, size.1, source_fps).with_detail(detail);
        let control = source.control();
        let send = SendPipeline::start(
            send,
            Box::new(source),
            send_codecs,
            Box::new(link.transport()),
        )
        .expect("starts");
        relay.connect(send.handle());
        link.connect(send.handle());
        Self {
            send,
            receive,
            link,
            relay,
            source: control,
            reference: Reference {
                sizes: vec![size],
                detail,
            },
            shown: Vec::new(),
        }
    }

    /// Changes the captured size.
    pub fn set_source_size(&mut self, width: u32, height: u32) {
        self.reference.sizes.push((width, height));
        self.source.set_size(width, height);
    }

    /// Runs for `duration`, collecting what is shown.
    pub fn run_for(&mut self, duration: Duration) {
        let end = Instant::now() + duration;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(20));
            self.collect();
        }
        self.collect();
    }

    /// Runs until what was shown satisfies `done`, collecting it, for at
    /// most `limit`: a slow encoder on a busy machine gets the time it
    /// needs, and a test asks for what it needs instead of for a time.
    /// Returns whether `done` was satisfied.
    pub fn run_until(&mut self, limit: Duration, done: impl Fn(&[Shown]) -> bool) -> bool {
        self.run_until_with(limit, |session| done(&session.shown))
    }

    /// [`Session::run_until`] with a condition on the whole session: the
    /// pipelines' counters, the link's, and what was shown.
    pub fn run_until_with(&mut self, limit: Duration, done: impl Fn(&Self) -> bool) -> bool {
        let end = Instant::now() + limit;
        loop {
            self.collect();
            if done(self) {
                return true;
            }
            if Instant::now() >= end {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Takes the pictures shown since the last call.
    pub fn collect(&mut self) {
        for frame in self.receive.pictures().drain() {
            self.shown.push(inspect(&frame, &self.reference));
        }
    }

    /// Every picture shown so far.
    pub fn shown(&self) -> &[Shown] {
        &self.shown
    }

    /// The pictures shown after `at_us`.
    pub fn shown_after(&self, at_us: i64) -> impl Iterator<Item = &Shown> {
        self.shown.iter().filter(move |s| s.decoded_at_us > at_us)
    }

    /// Stops the sender, the link and the receiver, in that order.
    pub fn stop(mut self) -> Vec<Shown> {
        self.send.stop();
        self.link.stop();
        self.receive.stop();
        self.collect();
        self.shown
    }
}

/// Picture statistics of a run.
#[derive(Debug, Default)]
pub struct Summary {
    pub count: usize,
    pub min_psnr: f64,
    pub mean_psnr: f64,
    pub mean_latency_us: i64,
    pub p95_latency_us: i64,
    pub max_latency_us: i64,
}

pub fn summarize<'a>(shown: impl IntoIterator<Item = &'a Shown>) -> Summary {
    let shown: Vec<&Shown> = shown.into_iter().collect();
    if shown.is_empty() {
        return Summary::default();
    }
    let psnrs: Vec<f64> = shown.iter().filter_map(|s| s.psnr_db).collect();
    let mut latencies: Vec<i64> = shown.iter().map(|s| s.latency_us).collect();
    latencies.sort_unstable();
    let count = shown.len();
    Summary {
        count,
        min_psnr: psnrs.iter().copied().fold(f64::INFINITY, f64::min),
        mean_psnr: psnrs.iter().sum::<f64>() / psnrs.len().max(1) as f64,
        mean_latency_us: latencies.iter().sum::<i64>() / count as i64,
        p95_latency_us: latencies[(count * 95 / 100).min(count - 1)],
        max_latency_us: *latencies.last().unwrap_or(&0),
    }
}

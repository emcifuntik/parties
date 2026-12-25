//! A watched stream whose decoder leaves its pictures in the hardware buffers
//! of Android, end to end: what the window does with them, and that it goes
//! over to pictures in memory by itself where its toolkit does not draw them.
//!
//! Nothing here needs a phone: a decoder that runs on the processor puts each
//! picture into the frame Android's would, and the test stands for the
//! toolkit's side of the buffers.

#![cfg(feature = "live")]

mod live_support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use live_support::video::*;
use live_support::{Live, POLL, Setup, soon};
use lurq::images::{ImageData, StreamingImage};
use parties_core::VideoHost;
use parties_core::video::DrawingCard;
use parties_encdec::backends::openh264::{OpenH264DecoderFactory, OpenH264EncoderFactory};
use parties_encdec::convert::{i420_to_nv12, nv12_len};
use parties_encdec::{
    Backend, Codec, CodecSet, CreateError, DecodeError, DecoderConfig, DecoderFactory, DecoderInfo,
    EncodedFrame, GpuFrame, HardwareBuffer, I420Frame, NativeHandle, Platform, Registry, Surface,
    VideoDecoder,
};
use parties_ui::Command;
use parties_ui::live::LiveOptions;
use parties_ui::live::video::{BufferFrames, CardOpener};
use parties_ui::model::StreamSource;
use parties_video::Codecs;

/// After how many pictures a stream that changes its size does so, and to
/// what: the lower rows are left out.
const FULL_PICTURES: u32 = 20;
const SHORTER: (u32, u32) = (SCREEN.0, SCREEN.1 - 20);

/// OpenH264 under the name of MediaCodec. `told` is what each decoder was
/// told: whether a card draws its pictures where it leaves them.
struct Phone {
    told: Arc<Mutex<Vec<bool>>>,
    changes_size: bool,
}

impl DecoderFactory for Phone {
    fn backend(&self) -> Backend {
        Backend::MediaCodec
    }

    fn codecs(&self) -> Option<CodecSet> {
        Some(CodecSet::of(Codec::H264))
    }

    fn create(&self, config: &DecoderConfig) -> Result<Box<dyn VideoDecoder>, CreateError> {
        self.told.lock().unwrap().push(config.card.is_some());
        Ok(Box::new(Decoder {
            inner: OpenH264DecoderFactory.create(config)?,
            in_buffers: config.card.is_some(),
            changes_size: self.changes_size,
            decoded: 0,
        }))
    }
}

struct Decoder {
    inner: Box<dyn VideoDecoder>,
    in_buffers: bool,
    changes_size: bool,
    decoded: u32,
}

impl VideoDecoder for Decoder {
    fn decode(&mut self, frame: &EncodedFrame) -> Result<Option<GpuFrame>, DecodeError> {
        let picture = self.inner.decode(frame)?;
        if !self.in_buffers {
            return Ok(picture);
        }
        self.decoded += u32::from(picture.is_some());
        let is_shorter = self.changes_size && self.decoded > FULL_PICTURES;
        Ok(picture.map(|picture| {
            let planes = picture.as_i420().expect("a picture in memory").clone();
            GpuFrame {
                surface: Surface::HardwareBuffer(HardwareBuffer {
                    image: NativeHandle::new(planes),
                    crop_x: 0,
                    crop_y: 0,
                }),
                height: if is_shorter {
                    SHORTER.1
                } else {
                    picture.height
                },
                ..picture
            }
        }))
    }

    fn info(&self) -> DecoderInfo {
        DecoderInfo {
            backend: Backend::MediaCodec,
            ..self.inner.info()
        }
    }
}

/// What the toolkit makes of the buffers.
#[derive(Clone, Copy, PartialEq)]
enum Toolkit {
    Draws,
    /// It takes them, and finds out later that it cannot draw them.
    DrawsNothing,
    TakesNone,
}

/// The toolkit's side of the buffers, which draws them into memory so that
/// the test can read them.
struct Frames {
    toolkit: Toolkit,
    image: StreamingImage,
    shown: AtomicUsize,
}

impl BufferFrames for Frames {
    fn show(&self, picture: &GpuFrame) -> bool {
        if self.toolkit == Toolkit::TakesNone {
            return false;
        }
        let buffer = picture.as_hardware_buffer().expect("a buffer");
        let planes = buffer.image.downcast_ref::<I420Frame>().expect("a picture");
        let mut pixels = vec![0; nv12_len(planes.width(), planes.height())];
        i420_to_nv12(planes, &mut pixels).expect("room for the picture");
        // The rows of the picture, of the luma and then of the chroma.
        let row = planes.width() as usize;
        let (rows, all) = (picture.height as usize, planes.height() as usize);
        pixels.drain(row * (all + rows / 2)..);
        pixels.drain(row * rows..row * all);
        self.image.set_nv12(pixels);
        self.shown.fetch_add(1, Ordering::AcqRel);
        true
    }

    fn image(&self) -> ImageData {
        self.image.image_data()
    }

    fn are_drawn(&self) -> Option<bool> {
        let tried = self.shown.load(Ordering::Acquire) > 2;
        tried.then_some(self.toolkit == Toolkit::Draws)
    }
}

/// A window that watches the stream of another, with `toolkit`.
struct Watching {
    stage: Stage,
    /// What each decoder was told.
    told: Arc<Mutex<Vec<bool>>>,
    /// The sizes the toolkit's side was made for.
    opened: Arc<Mutex<Vec<(u32, u32)>>>,
}

async fn watching(seed: u8, toolkit: Toolkit, changes_size: bool) -> Watching {
    let told = Arc::new(Mutex::new(Vec::new()));
    let mut registry = Registry::new(Platform::Android);
    registry
        .register_decoder(Box::new(Phone {
            told: Arc::clone(&told),
            changes_size,
        }))
        .unwrap();
    registry
        .register_encoder(Box::new(OpenH264EncoderFactory))
        .unwrap();
    let registry = Arc::new(registry);
    let video = VideoHost::new(
        Codecs::new(Arc::clone(&registry), registry),
        CodecSet::of(Codec::H264),
        SmallPatterns,
    )
    .with_drawing_card(|| Some(DrawingCard::new((0, 0), true)));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let sizes = Arc::clone(&opened);
    let jonas = Live::with(Setup {
        identity: Some(seed + 2),
        name: "Jonas",
        video: Some(video),
        options: LiveOptions {
            card: CardOpener::of_buffers(move |(width, height)| {
                sizes.lock().unwrap().push((width, height));
                let nothing = vec![0; nv12_len(width, height)];
                Arc::new(Frames {
                    toolkit,
                    image: StreamingImage::new_nv12(nothing, width, height),
                    shown: AtomicUsize::new(0),
                })
            }),
            ..LiveOptions::default()
        },
        ..Setup::default()
    })
    .await;
    let stage = Stage::with(seed, client(seed + 1, "Mila").await, jonas).await;
    let mila = stage.mila.state().me.user;
    share(&stage.mila, StreamSource::Screen).await;
    stage
        .jonas
        .until("the stream of Mila", |state| {
            stream_of(state, mila, StreamSource::Screen).is_some()
        })
        .await;
    stage
        .jonas
        .dispatch(Command::WatchStream(mila, StreamSource::Screen));
    Watching {
        stage,
        told,
        opened,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pictures_in_hardware_buffers_are_drawn_without_a_copy() {
    let watching = watching(240, Toolkit::Draws, false).await;
    let (mila, jonas) = (&watching.stage.mila, &watching.stage.jonas);
    let watched = surface(&jonas.model, mila.state().me.user, StreamSource::Screen).await;
    assert_eq!((watched.image.width(), watched.image.height()), SCREEN);
    assert_moving(&numbers(&watched, 12).await, "the stream, in its buffers");
    let counted = jonas.core.picture_counters();
    assert!(counted.on_card >= 12, "{counted:?}");
    assert_eq!((counted.copied, counted.undrawable), (0, 0));
    assert_eq!(
        *watching.opened.lock().unwrap(),
        [SCREEN],
        "one for the stream"
    );
    assert_eq!(*watching.told.lock().unwrap(), [true], "one decoder");
    watching.stage.stop().await;
}

/// The toolkit's picture has one size, so another size is another picture,
/// which the window has to be given.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pictures_of_another_size_are_drawn_in_a_new_picture_of_the_toolkit() {
    let watching = watching(249, Toolkit::Draws, true).await;
    let (mila, jonas) = (&watching.stage.mila, &watching.stage.jonas);
    let mila = mila.state().me.user;
    let watched = soon(async {
        loop {
            let watched = surface(&jonas.model, mila, StreamSource::Screen).await;
            if (watched.image.width(), watched.image.height()) == SHORTER {
                return watched;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let version = watched.image.version();
    soon(async {
        while watched.image.version() < version + 4 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert_eq!(*watching.opened.lock().unwrap(), [SCREEN, SHORTER]);
    let counted = jonas.core.picture_counters();
    assert_eq!((counted.copied, counted.undrawable), (0, 0));
    assert_eq!(*watching.told.lock().unwrap(), [true], "one decoder");
    watching.stage.stop().await;
}

/// The stream goes on from memory after the next keyframe, which nobody has
/// to ask for and nobody is told of.
async fn gives_way_to_memory(seed: u8, toolkit: Toolkit) {
    let watching = watching(seed, toolkit, false).await;
    let (mila, jonas) = (&watching.stage.mila, &watching.stage.jonas);
    soon(async {
        while jonas.core.picture_counters().copied == 0 {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    let watched = surface(&jonas.model, mila.state().me.user, StreamSource::Screen).await;
    assert_eq!((watched.image.width(), watched.image.height()), SCREEN);
    assert_moving(&numbers(&watched, 8).await, "the stream, from memory");
    let shown = jonas.core.picture_counters().on_card;
    assert_eq!(shown > 0, toolkit != Toolkit::TakesNone, "{shown}");
    assert_eq!(watching.opened.lock().unwrap().len(), 1, "tried once");
    assert_eq!(
        *watching.told.lock().unwrap(),
        [true, false],
        "one decoder of each"
    );
    assert_eq!(failures(&jonas.state()), Vec::<&str>::new());
    watching.stage.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn buffers_the_toolkit_cannot_draw_give_way_to_pictures_in_memory() {
    gives_way_to_memory(243, Toolkit::DrawsNothing).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn buffers_the_toolkit_does_not_take_give_way_to_pictures_in_memory() {
    gives_way_to_memory(246, Toolkit::TakesNone).await;
}

//! A display or a window of a Mac through ScreenCaptureKit.
//!
//! # The pictures
//!
//! The system draws them in the format the encoder reads, NV12 of BT.709,
//! into a small ring of its own ([`BUFFERS`]), and hands them out on a
//! queue. A buffer is written again once nobody holds it: it travels to the
//! encoder as it is ([`CoreVideoBuffer`]), and nothing is copied. The
//! picture has the pixels of the display, two to a point on a Retina
//! screen, and sides that are even, for the encoder takes no others: a
//! picture with an odd side has a black line at its end.
//!
//! A screen that stands still gives no pictures: the system says that
//! nothing changed, and that is not handed on.
//!
//! # What changes meanwhile
//!
//! The system goes on with the size it was told, whatever becomes of the
//! window. So the source looks at it four times a second ([`LOOK_EVERY`]):
//! a new size is told to the system once it has stayed the same between two
//! looks, for an edge that is being dragged is another size each time, and
//! a window or a display that is gone ends the share
//! ([`SourceError::Closed`]). The user can end it too, in the menu bar,
//! where macOS shows that the screen is recorded
//! ([`SourceError::Stopped`]).

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_foundation::{CFDictionary, CFRetained, CGRect};
use objc2_core_graphics::{
    CGDisplayBounds, CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowBounds,
};
use objc2_core_media::{CMClock, CMSampleBuffer, CMTime};
use objc2_core_video::{
    kCVImageBufferYCbCrMatrix_ITU_R_709_2, kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{
    NSArray, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString, NSValue,
};
use objc2_screen_capture_kit::{
    SCFrameStatus, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamFrameInfoDirtyRects,
    SCStreamFrameInfoStatus, SCStreamOutput, SCStreamOutputType,
};
use parties_encdec::backends::video_toolbox::CoreVideoBuffer;
use parties_encdec::{GpuFrame, NativeHandle, PixelBuffer, PixelFormat, Surface, SurfaceLayout};

use super::enumerate::pixels;
use super::transfer::{VideoToolboxPreview, VideoToolboxScaler};
use super::{CaptureTarget, Content, done, failure};
use crate::clock::now_us;
use crate::pacing::source_min_interval_us;
use crate::preview::PreviewReaderFactory;
use crate::scale::ScalerFactory;
use crate::source::{
    CapturedFrame, FrameDetail, SourceError, SourceKind, SourceRequest, VideoSource,
};

/// Buffers of the system's ring: one it draws into, one that waits here,
/// one the pacer holds, one on its way to the encoder, one in it, and one
/// to spare. The system allows eight.
pub const BUFFERS: isize = 6;

/// How often the source looks whether its window or display is still there
/// and of what size it is.
pub const LOOK_EVERY: Duration = Duration::from_millis(250);

/// A picture that says it was drawn longer ago than this, in microseconds,
/// or in the future, has no known time.
const MAX_PLAUSIBLE_LAG_US: i64 = 10_000_000;

/// A picture as the queue of the system gave it.
struct Drawn {
    buffer: CoreVideoBuffer,
    /// When it was drawn, on the pipelines' clock.
    at_us: Option<i64>,
    /// The share of its area that changed.
    changed: Option<f32>,
}

/// What the queue of the system leaves for the capture thread.
#[derive(Default)]
struct Waiting {
    newest: Option<Drawn>,
    /// Pictures that were replaced by a newer one before they were taken.
    merged: u32,
    /// Why the system ended the capture.
    ended: Option<SourceError>,
}

#[derive(Default)]
struct Inbox {
    waiting: Mutex<Waiting>,
    arrived: Condvar,
}

impl Inbox {
    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, drawn: Drawn) {
        let mut waiting = self.lock();
        if waiting.newest.replace(drawn).is_some() {
            waiting.merged = waiting.merged.saturating_add(1);
        }
        drop(waiting);
        self.arrived.notify_one();
    }

    fn end(&self, why: SourceError) {
        self.lock().ended.get_or_insert(why);
        self.arrived.notify_one();
    }
}

define_class!(
    // SAFETY: the superclass has no requirements of its own, and the class
    // has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PartiesScreenOutput"]
    #[ivars = Arc<Inbox>]
    struct Output;

    // SAFETY: the protocol asks for nothing more than an object.
    unsafe impl NSObjectProtocol for Output {}

    // SAFETY: the method has the signature of the protocol.
    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn drew(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Screen
                && let Some(drawn) = drawn(sample)
            {
                self.ivars().put(drawn);
            }
        }
    }

    // SAFETY: the method has the signature of the protocol.
    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            self.ivars().end(failure("SCStream", error));
        }
    }
);

impl Output {
    fn new(inbox: Arc<Inbox>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(inbox);
        // SAFETY: the initializer of NSObject.
        #[allow(unsafe_code)]
        unsafe {
            msg_send![super(this), init]
        }
    }
}

/// The picture in `sample`; none when the system only says that nothing
/// changed, or that it draws nothing now.
fn drawn(sample: &CMSampleBuffer) -> Option<Drawn> {
    // SAFETY: a live sample of the system, and constants of its framework.
    // The attachments of a sample are an array of dictionaries from strings
    // to objects, and the types of the bridged pairs are the same objects.
    #[allow(unsafe_code)]
    let (buffer, info, status, rects) = unsafe {
        let attachments = sample.sample_attachments_array(false)?;
        let attachments: &NSArray<NSDictionary<NSString, AnyObject>> =
            &*CFRetained::as_ptr(&attachments).as_ptr().cast();
        (
            sample.image_buffer()?,
            attachments.firstObject()?,
            SCStreamFrameInfoStatus,
            SCStreamFrameInfoDirtyRects,
        )
    };
    let status = info.objectForKey(status)?.downcast::<NSNumber>().ok()?;
    let status = SCFrameStatus(status.integerValue());
    // The first picture of a stream says that it is the first.
    if status != SCFrameStatus::Complete && status != SCFrameStatus::Started {
        return None;
    }
    let buffer = CoreVideoBuffer::new(buffer);
    let changed = info
        .objectForKey(rects)
        .and_then(|rects| changed(&rects, buffer.size()));
    // SAFETY: a live sample and the clock of the system, which its times
    // are readings of.
    #[allow(unsafe_code)]
    let lag = unsafe {
        CMClock::host_time_clock().time().seconds() - sample.presentation_time_stamp().seconds()
    };
    let lag = (lag * 1e6) as i64;
    Some(Drawn {
        buffer,
        at_us: (lag.unsigned_abs() < MAX_PLAUSIBLE_LAG_US.unsigned_abs())
            .then(|| now_us().saturating_sub(lag.max(0))),
        changed,
    })
}

/// The share of a picture of `size` that `rects` cover, at most all of it.
fn changed(rects: &AnyObject, size: (u32, u32)) -> Option<f32> {
    let area: f64 = rects
        .downcast_ref::<NSArray>()?
        .iter()
        .filter_map(|rect| {
            rect.downcast_ref::<NSValue>()
                .and_then(NSValue::get_rect)
                .or_else(|| rect.downcast_ref::<NSDictionary>().and_then(rect_of))
        })
        .map(|rect| rect.size.width * rect.size.height)
        .sum();
    let whole = f64::from(size.0) * f64::from(size.1);
    (whole > 0.0).then(|| (area / whole).min(1.0) as f32)
}

/// The rectangle a dictionary of CoreGraphics describes.
fn rect_of(dictionary: &NSDictionary) -> Option<CGRect> {
    let mut rect = CGRect::default();
    // SAFETY: a dictionary of either name is the same object, and the place
    // for the rectangle is valid.
    #[allow(unsafe_code)]
    let read = unsafe {
        let dictionary: &CFDictionary = &*core::ptr::from_ref(dictionary).cast();
        CGRectMakeWithDictionaryRepresentation(Some(dictionary), &raw mut rect)
    };
    read.then_some(rect)
}

/// The size of the picture of `target` now, both sides even. None when it
/// is gone.
pub(super) fn size_of(target: CaptureTarget) -> Option<(u32, u32)> {
    let (width, height) = match target {
        CaptureTarget::Display(id) => pixels(u32::try_from(id).ok()?),
        CaptureTarget::Window(id) => {
            let frame = window_frame(u32::try_from(id).ok()?)?;
            let scale = scale_at(frame);
            let side = |points: f64| (points * scale).round() as u32;
            (side(frame.size.width), side(frame.size.height))
        }
    };
    (width > 0 && height > 0).then(|| (width.next_multiple_of(2), height.next_multiple_of(2)))
}

/// Where window `id` is, in points. None when it is gone.
fn window_frame(id: u32) -> Option<CGRect> {
    let windows = CGWindowListCopyWindowInfo(CGWindowListOption::OptionIncludingWindow, id)?;
    // SAFETY: the list is an array of dictionaries from strings to objects,
    // and an array of either name is the same object; the key is a constant
    // of the system.
    #[allow(unsafe_code)]
    let (windows, bounds) = unsafe {
        let windows: &NSArray<NSDictionary<NSString, AnyObject>> =
            &*CFRetained::as_ptr(&windows).as_ptr().cast();
        let bounds: &NSString = &*core::ptr::from_ref(kCGWindowBounds).cast();
        (windows, bounds)
    };
    let bounds = windows.firstObject()?.objectForKey(bounds)?;
    rect_of(bounds.downcast_ref::<NSDictionary>()?)
}

/// How many pixels a point has on the display most of `frame` is on.
fn scale_at(frame: CGRect) -> f64 {
    let overlap = |display: CGRect| {
        let shared = |from: f64, length: f64, other: f64, other_length: f64| {
            ((from + length).min(other + other_length) - from.max(other)).max(0.0)
        };
        shared(
            frame.origin.x,
            frame.size.width,
            display.origin.x,
            display.size.width,
        ) * shared(
            frame.origin.y,
            frame.size.height,
            display.origin.y,
            display.size.height,
        )
    };
    super::enumerate::displays()
        .into_iter()
        .map(|id| (id, CGDisplayBounds(id)))
        .max_by(|(_, one), (_, other)| overlap(*one).total_cmp(&overlap(*other)))
        .filter(|(_, bounds)| bounds.size.width > 0.0)
        .map_or(1.0, |(id, bounds)| {
            f64::from(pixels(id).0) / bounds.size.width
        })
}

/// What the system is asked for: pictures of `size`, up to `fps` a second
/// and the few more the pacer wants.
fn configuration(size: (u32, u32), fps: u32) -> Retained<SCStreamConfiguration> {
    // SAFETY: setters that take plain values, and constants of the system.
    #[allow(unsafe_code)]
    unsafe {
        let wanted = SCStreamConfiguration::new();
        wanted.setWidth(size.0 as usize);
        wanted.setHeight(size.1 as usize);
        wanted.setPixelFormat(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
        wanted.setColorMatrix(kCVImageBufferYCbCrMatrix_ITU_R_709_2);
        wanted.setMinimumFrameInterval(CMTime::new(source_min_interval_us(fps), 1_000_000));
        wanted.setQueueDepth(BUFFERS);
        wanted.setShowsCursor(true);
        wanted
    }
}

/// A capture that runs.
struct Session {
    stream: Retained<SCStream>,
    /// The stream holds its delegate weakly.
    _output: Retained<Output>,
    /// The size the system was told.
    size: (u32, u32),
    /// The size at the last look, when it was another.
    seen: Option<(u32, u32)>,
    looked: Instant,
    detail: FrameDetail,
}

impl Drop for Session {
    fn drop(&mut self) {
        // An error says that it had stopped already.
        let _ = done("stopCapture", |block| {
            // SAFETY: the stream runs or has ended, and the system keeps
            // its own reference to the block until it has called it.
            #[allow(unsafe_code)]
            unsafe {
                self.stream.stopCaptureWithCompletionHandler(Some(block));
            }
        });
    }
}

/// A display or a window as a source. See the [module documentation](self).
pub struct ScreenSource {
    target: CaptureTarget,
    inbox: Arc<Inbox>,
    session: Option<Session>,
    fps: u32,
}

// SAFETY: the objects of ScreenCaptureKit may be used from any thread; the
// thread that owns the source is the only one that calls them here.
#[allow(unsafe_code)]
unsafe impl Send for ScreenSource {}

impl core::fmt::Debug for ScreenSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ScreenSource")
            .field("target", &self.target)
            .field("running", &self.session.is_some())
            .finish_non_exhaustive()
    }
}

impl ScreenSource {
    /// A source for `target`. Nothing is asked of the system before it is
    /// started.
    #[must_use]
    pub fn new(target: CaptureTarget) -> Self {
        Self {
            target,
            inbox: Arc::default(),
            session: None,
            fps: crate::limits::MAX_FPS,
        }
    }

    /// The scaler of its pictures.
    #[must_use]
    pub fn scaler_factory() -> ScalerFactory {
        VideoToolboxScaler::factory()
    }

    /// The reader of its pictures for the user's own preview.
    #[must_use]
    pub fn preview_reader_factory() -> PreviewReaderFactory {
        VideoToolboxPreview::factory()
    }

    const fn what(&self) -> SourceKind {
        match self.target {
            CaptureTarget::Display(_) => SourceKind::Screen,
            CaptureTarget::Window(_) => SourceKind::Window,
        }
    }

    fn open(&self) -> Result<Session, SourceError> {
        let gone = SourceError::Closed(self.what());
        let filter = Content::now()?.filter(self.target);
        let (filter, size) = filter.zip(size_of(self.target)).ok_or(gone)?;
        let output = Output::new(Arc::clone(&self.inbox));
        // SAFETY: live objects; the output lives as long as the session,
        // and its methods may be called from any thread.
        #[allow(unsafe_code)]
        let stream = unsafe {
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &configuration(size, self.fps),
                Some(ProtocolObject::from_ref(&*output)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Screen,
                    None,
                )
                .map_err(|error| failure("addStreamOutput", &error))?;
            stream
        };
        done("startCapture", |block| {
            // SAFETY: the system keeps its own reference to the block until
            // it has called it.
            #[allow(unsafe_code)]
            unsafe {
                stream.startCaptureWithCompletionHandler(Some(block));
            }
        })?;
        Ok(Session {
            stream,
            _output: output,
            size,
            seen: None,
            looked: Instant::now(),
            detail: FrameDetail::default(),
        })
    }

    /// Tells the system the size and the rate of the pictures from now on.
    /// It goes on with the old ones when it does not take them.
    fn configure(session: &Session, fps: u32) {
        // SAFETY: a live configuration; no answer is asked for.
        #[allow(unsafe_code)]
        unsafe {
            session
                .stream
                .updateConfiguration_completionHandler(&configuration(session.size, fps), None);
        }
    }

    /// Looks at the target when it is time to.
    fn look(&mut self) -> Result<(), SourceError> {
        let gone = SourceError::Closed(self.what());
        let Some(session) = &mut self.session else {
            return Err(gone);
        };
        if session.looked.elapsed() < LOOK_EVERY {
            return Ok(());
        }
        session.looked = Instant::now();
        let size = size_of(self.target).ok_or(gone)?;
        if size == session.size {
            session.seen = None;
        } else if session.seen.replace(size) == Some(size) {
            session.size = size;
            session.seen = None;
            Self::configure(session, self.fps);
        }
        Ok(())
    }
}

impl VideoSource for ScreenSource {
    fn kind(&self) -> SourceKind {
        self.what()
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.session = None;
        *self.inbox.lock() = Waiting::default();
        self.fps = request.fps;
        self.session = Some(self.open()?);
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        let deadline = Instant::now() + timeout;
        let (drawn, merged) = loop {
            self.look()?;
            let mut waiting = self.inbox.lock();
            if let Some(why) = &waiting.ended {
                return Err(why.clone());
            }
            if let Some(drawn) = waiting.newest.take() {
                break (drawn, core::mem::take(&mut waiting.merged));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            // However long the caller waits, the target is looked at.
            let _ = self
                .inbox
                .arrived
                .wait_timeout(waiting, left.min(LOOK_EVERY))
                .unwrap_or_else(PoisonError::into_inner);
        };
        let capture_us = now_us();
        if let Some(session) = &mut self.session {
            session.detail = FrameDetail {
                composed_us: drawn.at_us,
                changed: drawn.changed,
                merged,
            };
        }
        let (width, height) = drawn.buffer.size();
        Ok(Some(CapturedFrame {
            frame: GpuFrame {
                timestamp: capture_us.saturating_mul(10),
                width,
                height,
                surface: Surface::PixelBuffer(PixelBuffer {
                    buffer: NativeHandle::new(drawn.buffer),
                    layout: SurfaceLayout::uncropped(width, height, PixelFormat::Nv12),
                }),
            },
            capture_us,
        }))
    }

    fn set_rate(&mut self, fps: u32) {
        self.fps = fps;
        if let Some(session) = &self.session {
            Self::configure(session, fps);
        }
    }

    fn last_frame_detail(&self) -> FrameDetail {
        self.session
            .as_ref()
            .map_or_else(FrameDetail::default, |session| session.detail)
    }

    fn stop(&mut self) {
        self.session = None;
        *self.inbox.lock() = Waiting::default();
    }
}

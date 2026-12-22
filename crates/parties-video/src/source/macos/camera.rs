//! A camera of a Mac through AVFoundation: the one in it, one on a cable,
//! or a phone the system offers as one.
//!
//! The mode is chosen as on Windows
//! ([`choose_camera_mode`](crate::source::camera_format::choose_camera_mode)),
//! and the system hands out NV12 at the size of the mode. The scaler of the
//! screens makes it smaller where a share is smaller. A picture whose
//! colours are not of BT.709, or with an odd side, is written anew first:
//! the encoder says of all it encodes that it is of BT.709.
//!
//! # The permission
//!
//! macOS asks the user the first time a camera is opened, and the opening
//! waits for the answer, at most [`ANSWER_OF_USER`]. Listing the cameras
//! and their modes opens none and asks nothing.
//!
//! The system ends a program that opens a camera without having said in its
//! `Info.plist` what for. A bare executable has said nothing, and is
//! refused here.

use core::time::Duration;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Instant;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, available, define_class, msg_send};
use objc2_av_foundation::{
    AVAuthorizationStatus, AVCaptureConnection, AVCaptureDevice, AVCaptureDeviceDiscoverySession,
    AVCaptureDeviceFormat, AVCaptureDeviceInput, AVCaptureDevicePosition, AVCaptureOutput,
    AVCaptureSession, AVCaptureVideoDataOutput, AVCaptureVideoDataOutputSampleBufferDelegate,
    AVFrameRateRange, AVMediaType, AVMediaTypeVideo,
};
use objc2_core_foundation::CFString;
use objc2_core_media::{CMSampleBuffer, CMTime, CMVideoFormatDescriptionGetDimensions};
use objc2_core_video::{
    kCVPixelBufferMetalCompatibilityKey, kCVPixelBufferPixelFormatTypeKey,
    kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange,
};
use objc2_foundation::{
    NSArray, NSBundle, NSDictionary, NSError, NSNumber, NSObject, NSObjectProtocol, NSString,
    ns_string,
};
use parties_encdec::backends::video_toolbox::CoreVideoBuffer;

use super::inbox::{Drawn, Inbox, captured, made_at_us};
use super::transfer::Converter;
use crate::limits::{MAX_CAMERA_MODES, MAX_SHARE_TARGETS};
use crate::source::camera_format::{CameraMode, CameraPixelFormat, choose_camera_mode};
use crate::source::targets::CameraDevice;
use crate::source::{
    CapturedFrame, FrameDetail, SourceError, SourceKind, SourceRequest, VideoSource,
};

/// The box when the pipeline gives none: 720p.
const DEFAULT_CAMERA_BOX: (u32, u32) = (1280, 720);

/// How long a camera that is being opened waits for the user to answer the
/// question of the system.
pub const ANSWER_OF_USER: Duration = Duration::from_secs(60);

/// How often the source looks whether its camera is still there.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// A rate of a mode is kept in thousandths of a frame a second.
const RATE_DEN: u32 = 1_000;

const NOT_ALLOWED: SourceError = SourceError::NotAllowed(SourceKind::Camera);

fn video() -> Result<&'static AVMediaType, SourceError> {
    // SAFETY: a constant of the system.
    #[allow(unsafe_code)]
    unsafe { AVMediaTypeVideo }.ok_or(SourceError::Unavailable("no AVFoundation"))
}

fn failure(operation: &'static str, error: &NSError) -> SourceError {
    SourceError::Platform {
        operation,
        code: error.code() as i64,
    }
}

/// The kinds of cameras that are offered: not the view of a desk that some
/// make. By their names, for the constants of the later ones are not in
/// every system this runs on.
fn kinds() -> &'static [&'static str] {
    if available!(macos = 14.0) {
        &[
            "AVCaptureDeviceTypeBuiltInWideAngleCamera",
            "AVCaptureDeviceTypeExternal",
            "AVCaptureDeviceTypeContinuityCamera",
        ]
    } else {
        &[
            "AVCaptureDeviceTypeBuiltInWideAngleCamera",
            "AVCaptureDeviceTypeExternalUnknown",
        ]
    }
}

/// The cameras there are.
fn devices() -> Result<Vec<Retained<AVCaptureDevice>>, SourceError> {
    let kinds: Vec<_> = kinds()
        .iter()
        .map(|kind| NSString::from_str(kind))
        .collect();
    // SAFETY: kinds this system knows, and the medium they are of.
    #[allow(unsafe_code)]
    let found = unsafe {
        AVCaptureDeviceDiscoverySession::discoverySessionWithDeviceTypes_mediaType_position(
            &NSArray::from_retained_slice(&kinds),
            Some(video()?),
            AVCaptureDevicePosition::Unspecified,
        )
        .devices()
    };
    Ok(found.to_vec())
}

/// The cameras of the machine with the modes of each. None is opened.
///
/// # Errors
///
/// [`SourceError::Unavailable`] where the system has no AVFoundation.
pub fn cameras() -> Result<Vec<CameraDevice>, SourceError> {
    Ok(devices()?
        .into_iter()
        .take(MAX_SHARE_TARGETS)
        .map(|device| {
            // SAFETY: getters without arguments.
            #[allow(unsafe_code)]
            let (id, name) = unsafe { (device.uniqueID(), device.localizedName()) };
            CameraDevice {
                id: id.to_string(),
                name: name.to_string(),
                modes: modes(&device).into_iter().map(|mode| mode.mode).collect(),
            }
        })
        .collect())
}

/// A mode, and what it is set with.
struct Mode {
    mode: CameraMode,
    format: Retained<AVCaptureDeviceFormat>,
    range: Retained<AVFrameRateRange>,
}

/// The modes of `device`, at most [`MAX_CAMERA_MODES`]: each size at the
/// highest of each of its ranges of rates.
fn modes(device: &AVCaptureDevice) -> Vec<Mode> {
    // SAFETY: getters without arguments.
    #[allow(unsafe_code)]
    let formats = unsafe { device.formats() }.to_vec();
    formats
        .into_iter()
        .flat_map(|format| {
            // SAFETY: getters of a live format and of its description.
            #[allow(unsafe_code)]
            let (size, kind, ranges) = unsafe {
                let description = format.formatDescription();
                (
                    CMVideoFormatDescriptionGetDimensions(&description),
                    description.media_sub_type(),
                    format.videoSupportedFrameRateRanges().to_vec(),
                )
            };
            ranges.into_iter().map(move |range| {
                // SAFETY: a getter without arguments.
                #[allow(unsafe_code)]
                let rate = unsafe { range.maxFrameRate() };
                Mode {
                    mode: CameraMode {
                        width: u32::try_from(size.width).unwrap_or(0),
                        height: u32::try_from(size.height).unwrap_or(0),
                        rate_num: (rate * f64::from(RATE_DEN)).round() as u32,
                        rate_den: RATE_DEN,
                        format: pixel_format(kind),
                    },
                    format: format.clone(),
                    range,
                }
            })
        })
        .take(MAX_CAMERA_MODES)
        .collect()
}

/// What a camera's pixels are, by the four letters the system has for it.
const fn pixel_format(kind: u32) -> CameraPixelFormat {
    match &kind.to_be_bytes() {
        b"420v" | b"420f" => CameraPixelFormat::Nv12,
        b"2vuy" | b"yuvs" | b"yuvf" => CameraPixelFormat::Yuy2,
        b"dmb1" | b"jpeg" | b"mjpg" => CameraPixelFormat::Mjpeg,
        b"avc1" | b"hvc1" | b"hev1" => CameraPixelFormat::Compressed,
        _ => CameraPixelFormat::Other,
    }
}

/// Whether a range of rates holds `fps` itself. The system takes no
/// duration outside the range and ends the program over one.
fn holds(lowest: f64, highest: f64, fps: u32) -> bool {
    (lowest..=highest).contains(&f64::from(fps))
}

/// Whether the user lets the program use a camera, asking them when they
/// never were.
fn allowed() -> Result<(), SourceError> {
    let kind = video()?;
    // SAFETY: the medium is one the method takes.
    #[allow(unsafe_code)]
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(kind) };
    let said_what_for = NSBundle::mainBundle()
        .objectForInfoDictionaryKey(ns_string!("NSCameraUsageDescription"))
        .is_some();
    if !said_what_for {
        tracing::warn!("a program outside its application bundle opens no camera");
        return Err(NOT_ALLOWED);
    }
    if status == AVAuthorizationStatus::Authorized {
        return Ok(());
    }
    if status != AVAuthorizationStatus::NotDetermined {
        return Err(NOT_ALLOWED);
    }
    let (say, answer) = mpsc::sync_channel(1);
    let answered = RcBlock::new(move |granted: Bool| {
        let _ = say.try_send(granted.as_bool());
    });
    // SAFETY: the block takes the one argument the method gives it; the
    // system keeps its own reference to it until it has called it.
    #[allow(unsafe_code)]
    unsafe {
        AVCaptureDevice::requestAccessForMediaType_completionHandler(kind, &answered);
    }
    match answer.recv_timeout(ANSWER_OF_USER) {
        Ok(true) => Ok(()),
        _ => Err(NOT_ALLOWED),
    }
}

define_class!(
    // SAFETY: the superclass has no requirements of its own, and the class
    // has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PartiesCameraOutput"]
    #[ivars = Arc<Inbox>]
    struct Output;

    // SAFETY: the protocol asks for nothing more than an object.
    unsafe impl NSObjectProtocol for Output {}

    // SAFETY: the method has the signature of the protocol.
    unsafe impl AVCaptureVideoDataOutputSampleBufferDelegate for Output {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn took(
            &self,
            _output: &AVCaptureOutput,
            sample: &CMSampleBuffer,
            _connection: &AVCaptureConnection,
        ) {
            // SAFETY: a getter of a live sample.
            #[allow(unsafe_code)]
            let Some(buffer) = (unsafe { sample.image_buffer() }) else {
                return;
            };
            self.ivars().put(Drawn {
                buffer: CoreVideoBuffer::new(buffer),
                at_us: made_at_us(sample),
                changed: None,
            });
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

/// A camera that runs. Dropping it turns the camera off.
struct Running {
    session: Retained<AVCaptureSession>,
    device: Retained<AVCaptureDevice>,
    /// The output of the session holds its delegate weakly.
    _output: Retained<Output>,
    looked: Instant,
}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: a live session; it has stopped when the call returns.
        #[allow(unsafe_code)]
        unsafe {
            self.session.stopRunning();
        }
    }
}

/// A camera as a source. See the [module documentation](self).
pub struct CameraSource {
    id: String,
    inbox: Arc<Inbox>,
    running: Option<Running>,
    converter: Option<Converter>,
    detail: FrameDetail,
}

// SAFETY: the objects of AVFoundation may be used from any thread; the
// thread that owns the source is the only one that calls them here.
#[allow(unsafe_code)]
unsafe impl Send for CameraSource {}

impl core::fmt::Debug for CameraSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("CameraSource")
            .field("running", &self.running.is_some())
            .finish_non_exhaustive()
    }
}

impl CameraSource {
    /// A source for the camera `id` ([`CameraDevice::id`]). It is not
    /// opened before it is started.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            inbox: Arc::default(),
            running: None,
            converter: None,
            detail: FrameDetail::default(),
        }
    }

    fn open(&self, request: &SourceRequest) -> Result<Running, SourceError> {
        // SAFETY: a getter without arguments.
        #[allow(unsafe_code)]
        let device = devices()?
            .into_iter()
            .find(|device| unsafe { device.uniqueID() }.to_string() == self.id)
            .ok_or(SourceError::Closed(SourceKind::Camera))?;
        allowed()?;
        let modes = modes(&device);
        let (width, height) = request.max_size.unwrap_or(DEFAULT_CAMERA_BOX);
        let offered: Vec<CameraMode> = modes.iter().map(|mode| mode.mode).collect();
        let chosen = choose_camera_mode(&offered, width, height, request.fps)
            .and_then(|chosen| modes.get(chosen))
            .ok_or(SourceError::Unavailable("the camera offers no usable mode"))?;

        let output = Output::new(Arc::clone(&self.inbox));
        let queue = DispatchQueue::new("parties.camera", None);
        // SAFETY: live objects; what is added to the session was asked for
        // before; the settings hold what their keys ask for; the delegate
        // lives as long as the session, and its method may be called on the
        // queue, which is a serial one.
        #[allow(unsafe_code)]
        let (session, input) = unsafe {
            let input = AVCaptureDeviceInput::deviceInputWithDevice_error(&device)
                .map_err(|error| failure("AVCaptureDeviceInput", &error))?;
            let pictures = AVCaptureVideoDataOutput::new();
            pictures.setVideoSettings(Some(&settings()));
            pictures.setAlwaysDiscardsLateVideoFrames(true);
            pictures.setSampleBufferDelegate_queue(
                Some(ProtocolObject::from_ref(&*output)),
                Some(&queue),
            );
            let session = AVCaptureSession::new();
            if !session.canAddInput(&input) || !session.canAddOutput(&pictures) {
                return Err(SourceError::Unavailable("the camera cannot be captured"));
            }
            session.addInput(&input);
            session.addOutput(&pictures);
            (session, input)
        };
        drop(input);
        // From here on a camera that was started is stopped again.
        let running = Running {
            session,
            device,
            _output: output,
            looked: Instant::now(),
        };
        // SAFETY: the format and the range are the device's own and belong
        // together, and the duration is one of the range. The device stays
        // locked until it runs: the session would choose a mode of its own.
        #[allow(unsafe_code)]
        unsafe {
            let device = &running.device;
            device
                .lockForConfiguration()
                .map_err(|error| failure("lockForConfiguration", &error))?;
            device.setActiveFormat(&chosen.format);
            let range = &chosen.range;
            let every = if holds(range.minFrameRate(), range.maxFrameRate(), request.fps) {
                CMTime::new(1, request.fps as i32)
            } else {
                range.minFrameDuration()
            };
            device.setActiveVideoMinFrameDuration(every);
            device.setActiveVideoMaxFrameDuration(every);
            running.session.startRunning();
            device.unlockForConfiguration();
            if !running.session.isRunning() {
                return Err(SourceError::Unavailable("the camera did not start"));
            }
        }
        tracing::info!(mode = ?chosen.mode, "the camera runs");
        Ok(running)
    }

    /// Looks at the camera when it is time to.
    fn look(&mut self) -> Result<(), SourceError> {
        let gone = SourceError::Closed(SourceKind::Camera);
        let running = self.running.as_mut().ok_or(gone.clone())?;
        if running.looked.elapsed() >= LOOK_EVERY {
            running.looked = Instant::now();
            // SAFETY: getters without arguments. A session that met an
            // error has stopped.
            #[allow(unsafe_code)]
            if unsafe { !running.device.isConnected() || !running.session.isRunning() } {
                return Err(gone);
            }
        }
        Ok(())
    }

    /// `buffer`, in the colours and with the even sides the encoder takes.
    fn encodable(&mut self, buffer: CoreVideoBuffer) -> Result<CoreVideoBuffer, SourceError> {
        let (width, height) = buffer.size();
        if buffer.is_bt709() && width.is_multiple_of(2) && height.is_multiple_of(2) {
            return Ok(buffer);
        }
        if self.converter.is_none() {
            self.converter = Some(Converter::new()?);
        }
        let converter = self
            .converter
            .as_mut()
            .ok_or(SourceError::Unavailable("no converter"))?;
        converter.convert(&buffer, (width & !1, height & !1))
    }
}

/// What the pictures are asked for as: NV12 that Metal and the encoder can
/// read.
fn settings() -> Retained<NSDictionary<NSString, AnyObject>> {
    let name = |key: &CFString| NSString::from_str(&key.to_string());
    // SAFETY: constants of CoreVideo.
    #[allow(unsafe_code)]
    let keys = unsafe {
        [
            name(kCVPixelBufferPixelFormatTypeKey),
            name(kCVPixelBufferMetalCompatibilityKey),
        ]
    };
    let format = NSNumber::new_u32(kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange);
    let metal = NSNumber::new_bool(true);
    let values: [&AnyObject; 2] = [&format, &metal];
    NSDictionary::from_slices(&[&*keys[0], &*keys[1]], &values)
}

impl VideoSource for CameraSource {
    fn kind(&self) -> SourceKind {
        SourceKind::Camera
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.stop();
        self.running = Some(self.open(request)?);
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        self.look()?;
        let Some((buffer, detail)) = self.inbox.take(timeout.min(LOOK_EVERY))? else {
            return Ok(None);
        };
        self.detail = detail;
        Ok(Some(captured(self.encodable(buffer)?)))
    }

    fn last_frame_detail(&self) -> FrameDetail {
        self.detail
    }

    fn stop(&mut self) {
        self.running = None;
        self.inbox.clear();
        self.detail = FrameDetail::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pixels_of_a_camera_are_told_by_their_letters() {
        for (letters, format) in [
            (b"420v", CameraPixelFormat::Nv12),
            (b"420f", CameraPixelFormat::Nv12),
            (b"2vuy", CameraPixelFormat::Yuy2),
            (b"dmb1", CameraPixelFormat::Mjpeg),
            (b"avc1", CameraPixelFormat::Compressed),
            (b"BGRA", CameraPixelFormat::Other),
        ] {
            assert_eq!(pixel_format(u32::from_be_bytes(*letters)), format);
        }
    }

    #[test]
    #[allow(deprecated)]
    fn the_kinds_of_cameras_are_named_as_the_system_names_them() {
        use objc2_av_foundation::{
            AVCaptureDeviceTypeBuiltInWideAngleCamera, AVCaptureDeviceTypeExternalUnknown,
        };

        // SAFETY: constants every system this runs on has.
        #[allow(unsafe_code)]
        let (built_in, external) = unsafe {
            (
                AVCaptureDeviceTypeBuiltInWideAngleCamera,
                AVCaptureDeviceTypeExternalUnknown,
            )
        };
        assert!(kinds().contains(&built_in.to_string().as_str()));
        // Its name before macOS 14 stands for the same cameras after it.
        let external = external.to_string();
        assert!(
            external.starts_with("AVCaptureDeviceTypeExternal"),
            "{external}"
        );
    }

    #[test]
    fn the_cameras_are_listed_without_opening_one() {
        for camera in cameras().expect("a list") {
            assert!(!camera.id.is_empty());
            assert!(!camera.modes.is_empty(), "a camera without modes");
        }
    }

    #[test]
    fn a_rate_is_set_only_where_the_range_holds_it() {
        assert!(holds(1.0, 30.0, 24));
        assert!(holds(1.0, 30.0, 30));
        assert!(!holds(1.0, 30.0, 60));
        // A webcam with the one rate of 30.00003.
        assert!(!holds(30.000_03, 30.000_03, 30));
        assert!(!holds(29.97, 29.97, 30));
    }

    #[test]
    fn a_program_that_never_said_what_for_opens_no_camera() {
        // A test is no application bundle: nobody is asked.
        assert_eq!(allowed(), Err(NOT_ALLOWED));
    }

    #[test]
    fn a_camera_that_is_not_there_is_closed() {
        let mut source = CameraSource::new("no such camera");
        let request = SourceRequest {
            fps: 30,
            max_size: None,
        };
        let gone = SourceError::Closed(SourceKind::Camera);
        assert_eq!(source.start(&request), Err(gone.clone()));
        assert_eq!(source.next_frame(Duration::ZERO).err(), Some(gone));
    }
}

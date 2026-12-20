//! A screen or a window through Windows Graphics Capture: the port of
//! `client/src/windows/screen_capture.cpp`.
//!
//! **Ran on a real machine once** (2026-11-15: a monitor captured and
//! shared, the picker's lists shown); its tests are `#[ignore]`d and were
//! not run (see the [parent module](super)).
//!
//! # What is kept from the C++
//!
//! - A free-threaded frame pool of three BGRA buffers; the frames arrive on
//!   a thread of the system, which only signals the capture thread here.
//! - `IsBorderRequired(false)` and `IsCursorCaptureEnabled(true)`, where the
//!   system supports them; failures are ignored, as in C++. The dirty
//!   region mode is left at the system's default (the whole picture is
//!   rendered, the regions are reported), and the regions are read to say
//!   how much of a delivery changed ([`FrameDetail`]): whether the system
//!   delivers a frame for a pointer that moved is not documented, and is
//!   read off a real share that way.
//! - `MinUpdateInterval` where the system has it (Windows 11 24H2), but
//!   not at the share's frame interval, which is what the C++ set: at a
//!   quarter of it ([`source_min_interval_us`]). The system delivers at
//!   the first tick of the display that is at least that long after the
//!   frame before, so a whole frame interval made a 144 Hz display deliver
//!   every third tick: 48 frames per second of a share set to 60. The
//!   pipeline's pacer thins what arrives for every source
//!   ([`crate::pacing`]); what arrived and what it took are counted in the
//!   share's statistics.
//! - A change of the content size recreates the pool at the new size, and
//!   the frame of the old size is skipped.
//! - The `Closed` event of the item, and a window that no longer exists,
//!   end the share ([`SourceError::Closed`]).
//! - Sessions are set up one at a time, behind a process-wide lock (the
//!   C++ `g_capture_setup_mutex`): two shares starting together raced in
//!   the capture broker.
//!
//! # Copies
//!
//! The frame pool owns its buffers and reuses them once the frame is
//! closed, so a frame cannot be handed to the encoder as it is: every frame
//! is copied, on the GPU, into a texture of a small ring the source owns
//! ([`RING_TEXTURES`]), and that texture travels in the [`GpuFrame`]. The
//! C++ did the same copy (into its scale or convert target). The ring is
//! sized so that a texture is not overwritten while the pipeline still
//! holds it: one frame in the slot, one in the encoder, one being captured,
//! one spare. That count is of frames that go on toward the encoder: the
//! system delivers up to four frames per frame of the share (see below),
//! the pipeline says which of them its pacer dropped
//! ([`VideoSource::last_frame_used`]), and the next frame is written over
//! a dropped one instead of taking the next texture of the ring. `parties-encdec`'s handle holds only the texture, so the
//! source cannot tell when the encoder let go of one; see the crate report.
//! A frame the pacer holds for its deadline is such a dropped one until it
//! goes on: a newer frame is written over it and takes its place, which is
//! what the pipeline does with the two as well.
//!
//! # What is measured
//!
//! Each frame carries what the system says of it ([`FrameDetail`]): when
//! the compositor rendered it (`SystemRelativeTime`, a reading of the
//! performance counter, from which the time it waited for this thread
//! follows), how much of it changed (the dirty regions, Windows 11 24H2),
//! and how many frames of the pool it replaced because this thread came
//! late. A wait ends when a frame is there or the time is up, not at a
//! signal with nothing behind it: the signal of a frame that was taken
//! with the one before used to end the next wait at once, which the
//! pipeline read as a source that stands still.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use parties_encdec::{D3d11Texture, GpuFrame, NativeHandle, PixelFormat, Surface, SurfaceLayout};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::IsWindow;
use windows::core::{IInspectable, Interface};

use super::preview::D3d11PreviewReader;
use super::scaler::D3d11Scaler;
use super::{create_d3d11_device, ensure_com, platform_error};
use crate::clock::now_us;
use crate::pacing::source_min_interval_us;
use crate::preview::PreviewReaderFactory;
use crate::scale::ScalerFactory;
use crate::source::{
    CapturedFrame, FrameDetail, SourceError, SourceKind, SourceRequest, VideoSource,
};

/// Buffers of the frame pool (`kFramePoolBuffers`).
pub const FRAME_POOL_BUFFERS: i32 = 3;

/// Textures of the source's own ring. See the module documentation.
pub const RING_TEXTURES: usize = 4;

/// Dirty regions of a frame that are added up
/// ([`FrameDetail::changed`]); a frame with more counts as changed whole.
pub const MAX_DIRTY_REGIONS: u32 = 256;

/// A frame the system says it composed longer ago than this, in
/// microseconds, or in the future, has no known time of composition.
const MAX_PLAUSIBLE_LAG_US: i64 = 10_000_000;

/// Sessions start one at a time.
static SETUP: Mutex<()> = Mutex::new(());

/// What to capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CaptureTarget {
    /// A display, by its `HMONITOR` as an integer
    /// ([`ScreenTarget::id`](crate::source::targets::ScreenTarget::id)).
    Monitor(u64),
    /// A window, by its `HWND` as an integer
    /// ([`WindowTarget::id`](crate::source::targets::WindowTarget::id)).
    Window(u64),
}

/// The arrival signal the system's thread raises.
#[derive(Debug, Default)]
struct Arrival {
    pending: Mutex<bool>,
    ready: Condvar,
}

impl Arrival {
    fn raise(&self) {
        *self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        self.ready.notify_one();
    }

    /// Waits up to `timeout` for a raise; consumes it.
    fn wait(&self, timeout: Duration) -> bool {
        let pending = self
            .pending
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (mut pending, _) = self
            .ready
            .wait_timeout_while(pending, timeout, |pending| !*pending)
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        core::mem::take(&mut *pending)
    }
}

/// A running capture session.
struct Session {
    item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    winrt_device: IDirect3DDevice,
    context: ID3D11DeviceContext,
    size: SizeInt32,
    arrived_token: i64,
    closed_token: i64,
    ring: Vec<ID3D11Texture2D>,
    ring_size: (u32, u32),
    ring_next: usize,
    /// The pipeline dropped the frame handed out last
    /// ([`VideoSource::last_frame_used`]): the next one is written over
    /// it, and the ring does not move.
    last_unused: bool,
    /// What the system told of the frame handed out last.
    detail: FrameDetail,
}

impl Drop for Session {
    // The `Close` calls are needed: a session and pool that are only
    // released keep the device, and every texture of it, alive (measured,
    // 2026-11-16). After
    // them the system's per-process GPU memory counter still charges one
    // buffer of each pool that was filled to the process; nothing is held
    // (`tests/share_leak.rs`).
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.arrived_token);
        let _ = self.item.RemoveClosed(self.closed_token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// A screen or window source. See the [module documentation](self).
pub struct ScreenSource {
    target: CaptureTarget,
    device: ID3D11Device,
    session: Option<Session>,
    arrival: Arc<Arrival>,
    closed: Arc<AtomicBool>,
    fps: u32,
}

// SAFETY: the WinRT capture objects are agile. The Direct3D 11 device is
// free-threaded, and its immediate context is used here by the thread that
// owns the source (one at a time: `VideoSource`) under the device's
// multithread protection, which `ScreenSource::new` turns on because the
// encoder uses the same context from its own thread.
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
    /// A source for `target` on `device`, or on a new hardware device when
    /// `None`. The encoder must use the same device: pass
    /// [`device_handle`](Self::device_handle) as the send pipeline's
    /// device.
    ///
    /// # Errors
    ///
    /// [`SourceError::Unavailable`] when Windows Graphics Capture is not
    /// supported here; [`SourceError::Platform`] when no device can be
    /// made.
    pub fn new(target: CaptureTarget, device: Option<ID3D11Device>) -> Result<Self, SourceError> {
        ensure_com();
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err(SourceError::Unavailable(
                "Windows Graphics Capture is not supported",
            ));
        }
        let device = match device {
            Some(device) => device,
            None => create_d3d11_device()?,
        };
        protect(&device)?;
        Ok(Self {
            target,
            device,
            session: None,
            arrival: Arc::new(Arrival::default()),
            closed: Arc::new(AtomicBool::new(false)),
            fps: 30,
        })
    }

    /// The device the frames' textures live on, as the encoders take it.
    #[must_use]
    pub fn device_handle(&self) -> NativeHandle {
        NativeHandle::new(self.device.clone())
    }

    /// The scaler of the frames' textures, on the same device: pass it as
    /// the send pipeline's scaler, so that the scale setting and the size
    /// ceiling apply to these frames ([`crate::scale`]).
    #[must_use]
    pub fn scaler_factory(&self) -> ScalerFactory {
        D3d11Scaler::factory(self.device.clone())
    }

    /// The reader of the user's own preview of the frames' textures, on
    /// the same device: a small copy in memory at a bounded size and rate
    /// ([`crate::preview`]).
    #[must_use]
    pub fn preview_reader_factory(&self) -> PreviewReaderFactory {
        D3d11PreviewReader::factory(self.device.clone())
    }

    const fn kind(&self) -> SourceKind {
        match self.target {
            CaptureTarget::Monitor(_) => SourceKind::Screen,
            CaptureTarget::Window(_) => SourceKind::Window,
        }
    }

    fn create_item(&self) -> Result<GraphicsCaptureItem, SourceError> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|error| platform_error("RoGetActivationFactory", &error))?;
        match self.target {
            CaptureTarget::Monitor(id) => {
                // SAFETY: the handle is the integer the enumeration gave;
                // the system validates it and fails on a stale one.
                #[allow(unsafe_code)]
                unsafe { interop.CreateForMonitor(HMONITOR(id as usize as *mut core::ffi::c_void)) }
                    .map_err(|error| platform_error("CreateForMonitor", &error))
            }
            CaptureTarget::Window(id) => {
                // SAFETY: as above, for a window handle.
                #[allow(unsafe_code)]
                unsafe { interop.CreateForWindow(HWND(id as usize as *mut core::ffi::c_void)) }
                    .map_err(|error| platform_error("CreateForWindow", &error))
            }
        }
    }

    fn open(&self) -> Result<Session, SourceError> {
        let _setup = SETUP
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let item = self.create_item()?;
        let size = item
            .Size()
            .map_err(|error| platform_error("GraphicsCaptureItem::Size", &error))?;

        let dxgi: IDXGIDevice = self
            .device
            .cast()
            .map_err(|error| platform_error("QueryInterface(IDXGIDevice)", &error))?;
        // SAFETY: `dxgi` is a live DXGI device; the call wraps it.
        #[allow(unsafe_code)]
        let inspectable: IInspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .map_err(|error| platform_error("CreateDirect3D11DeviceFromDXGIDevice", &error))?;
        let winrt_device: IDirect3DDevice = inspectable
            .cast()
            .map_err(|error| platform_error("QueryInterface(IDirect3DDevice)", &error))?;

        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
            &winrt_device,
            DirectXPixelFormat::B8G8R8A8UIntNormalized,
            FRAME_POOL_BUFFERS,
            size,
        )
        .map_err(|error| {
            platform_error("Direct3D11CaptureFramePool::CreateFreeThreaded", &error)
        })?;

        let arrival = Arc::clone(&self.arrival);
        let arrived_token = pool
            .FrameArrived(&TypedEventHandler::new(move |_, _| {
                arrival.raise();
                Ok(())
            }))
            .map_err(|error| platform_error("FrameArrived", &error))?;
        let closed = Arc::clone(&self.closed);
        let arrival = Arc::clone(&self.arrival);
        let closed_token = item
            .Closed(&TypedEventHandler::new(move |_, _| {
                closed.store(true, Ordering::Release);
                arrival.raise();
                Ok(())
            }))
            .map_err(|error| platform_error("GraphicsCaptureItem::Closed", &error))?;

        let session = pool
            .CreateCaptureSession(&item)
            .map_err(|error| platform_error("CreateCaptureSession", &error))?;
        // Not every version of Windows has these; the C++ ignores failures.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(true);
        let _ = session.SetMinUpdateInterval(interval(self.fps));

        // SAFETY: `device` is a live device; the call only returns its
        // immediate context.
        #[allow(unsafe_code)]
        let context = unsafe { self.device.GetImmediateContext() }
            .map_err(|error| platform_error("GetImmediateContext", &error))?;

        session
            .StartCapture()
            .map_err(|error| platform_error("StartCapture", &error))?;
        Ok(Session {
            item,
            pool,
            session,
            winrt_device,
            context,
            size,
            arrived_token,
            closed_token,
            ring: Vec::with_capacity(RING_TEXTURES),
            ring_size: (0, 0),
            ring_next: 0,
            last_unused: false,
            detail: FrameDetail::default(),
        })
    }

    /// The next texture of the ring, made at `size` when the ring is of
    /// another size; the one handed out last again when the pipeline
    /// dropped its frame, so that the ring moves once per frame that goes
    /// on and not once per frame the system delivers.
    fn ring_texture(
        &self,
        session: &mut Session,
        size: (u32, u32),
    ) -> Result<ID3D11Texture2D, SourceError> {
        let reuse = core::mem::take(&mut session.last_unused);
        if session.ring_size != size {
            session.ring.clear();
            session.ring_size = size;
            session.ring_next = 0;
        } else if reuse && !session.ring.is_empty() {
            let last = session.ring_next.wrapping_sub(1) % session.ring.len();
            return Ok(session.ring[last].clone());
        }
        if session.ring.len() < RING_TEXTURES {
            let desc = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut texture = None;
            // SAFETY: `desc` is a complete description of a BGRA texture;
            // `texture` is valid to write to; no initial data is passed.
            #[allow(unsafe_code)]
            unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
                .map_err(|error| platform_error("CreateTexture2D", &error))?;
            let texture = texture.ok_or(SourceError::Unavailable("no texture"))?;
            session.ring.push(texture);
        }
        let index = session.ring_next % session.ring.len();
        session.ring_next = session.ring_next.wrapping_add(1);
        Ok(session.ring[index].clone())
    }

    fn window_gone(&self) -> bool {
        match self.target {
            CaptureTarget::Window(id) => {
                // SAFETY: `IsWindow` accepts any value and only reads.
                #[allow(unsafe_code)]
                let alive = unsafe { IsWindow(Some(HWND(id as usize as *mut core::ffi::c_void))) };
                !alive.as_bool()
            }
            CaptureTarget::Monitor(_) => false,
        }
    }
}

/// Turns on the multithread protection of the immediate context of
/// `device`: the capture thread copies on it while the encoder reads back
/// on it.
fn protect(device: &ID3D11Device) -> Result<(), SourceError> {
    let multithread: ID3D11Multithread = device
        .cast()
        .map_err(|error| platform_error("QueryInterface(ID3D11Multithread)", &error))?;
    // SAFETY: a live interface of the device; the call sets a flag.
    #[allow(unsafe_code)]
    let _ = unsafe { multithread.SetMultithreadProtected(true) };
    Ok(())
}

/// How long ago the system composed `frame`, in microseconds: the time
/// from its `SystemRelativeTime` (the reading of the performance counter
/// at which the compositor rendered it, in units of 100 ns) to now. `None`
/// when the system does not say, or says a time that is not within ten
/// seconds before now: then the two are not on one clock here, and the
/// reading would be a lie.
fn lag_us(frame: &Direct3D11CaptureFrame) -> Option<i64> {
    static FREQUENCY: OnceLock<i64> = OnceLock::new();
    let composed = frame.SystemRelativeTime().ok()?.Duration;
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut frequency = 0_i64;
        // SAFETY: the call writes one integer to the place it is given.
        #[allow(unsafe_code)]
        let read = unsafe { QueryPerformanceFrequency(&mut frequency) };
        if read.is_ok() { frequency } else { 0 }
    });
    if frequency <= 0 {
        return None;
    }
    let mut counter = 0_i64;
    // SAFETY: as above.
    #[allow(unsafe_code)]
    unsafe { QueryPerformanceCounter(&mut counter) }.ok()?;
    let now = i128::from(counter) * 10_000_000 / i128::from(frequency);
    let lag = i64::try_from((now - i128::from(composed)) / 10).ok()?;
    (0..=MAX_PLAUSIBLE_LAG_US).contains(&lag).then_some(lag)
}

/// The share of the picture that changed since the frame before, from the
/// frame's dirty regions (Windows 11 24H2). `None` where the system does
/// not report them.
fn changed_share(frame: &Direct3D11CaptureFrame, width: u32, height: u32) -> Option<f32> {
    let regions = frame.DirtyRegions().ok()?;
    let count = regions.Size().ok()?;
    if count > MAX_DIRTY_REGIONS {
        // Too many to add up: that is no small change.
        return Some(1.0);
    }
    let mut area = 0_u64;
    for index in 0..count {
        let region = regions.GetAt(index).ok()?;
        area = area.saturating_add(
            u64::from(region.Width.max(0).unsigned_abs())
                * u64::from(region.Height.max(0).unsigned_abs()),
        );
    }
    let whole = u64::from(width) * u64::from(height);
    if whole == 0 {
        return None;
    }
    // Regions may overlap: the sum is an upper bound, capped at the whole.
    Some((area as f64 / whole as f64).min(1.0) as f32)
}

/// The `TimeSpan` of `MinUpdateInterval` (units of 100 ns) for a share of
/// `fps` frames per second: [`source_min_interval_us`].
fn interval(fps: u32) -> TimeSpan {
    TimeSpan {
        Duration: source_min_interval_us(fps) * 10,
    }
}

impl VideoSource for ScreenSource {
    fn kind(&self) -> SourceKind {
        Self::kind(self)
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        ensure_com();
        self.fps = request.fps;
        self.closed.store(false, Ordering::Release);
        self.session = Some(self.open()?);
        Ok(())
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        ensure_com();
        if self.closed.load(Ordering::Acquire) || self.window_gone() {
            return Err(SourceError::Closed(self.kind()));
        }
        let Some(mut session) = self.session.take() else {
            return Err(SourceError::Closed(self.kind()));
        };
        let result = self.capture(&mut session, timeout);
        self.session = Some(session);
        result
    }

    fn set_rate(&mut self, fps: u32) {
        self.fps = fps;
        if let Some(session) = &self.session {
            let _ = session.session.SetMinUpdateInterval(interval(fps));
        }
    }

    fn last_frame_used(&mut self, used: bool) {
        if let Some(session) = &mut self.session {
            session.last_unused = !used;
        }
    }

    fn last_frame_detail(&self) -> FrameDetail {
        self.session
            .as_ref()
            .map_or_else(FrameDetail::default, |session| session.detail)
    }

    fn stop(&mut self) {
        self.session = None;
    }
}

impl ScreenSource {
    fn capture(
        &self,
        session: &mut Session,
        timeout: Duration,
    ) -> Result<Option<CapturedFrame>, SourceError> {
        // Take the newest frame; older ones are dropped with their buffers,
        // and counted: the capture thread came late for them.
        let deadline = Instant::now() + timeout;
        let mut merged = 0_u32;
        let mut newest = None;
        loop {
            while let Ok(frame) = session.pool.TryGetNextFrame() {
                if newest.replace(frame).is_some() {
                    merged = merged.saturating_add(1);
                }
            }
            if newest.is_some() {
                break;
            }
            // A raise may be of a frame that was taken on the turn before,
            // with nothing behind it: that is not the end of the wait.
            // Giving up early would tell the pipeline that the source
            // stands still when it does not.
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() || !self.arrival.wait(left) {
                return Ok(None);
            }
            if self.closed.load(Ordering::Acquire) {
                return Err(SourceError::Closed(self.kind()));
            }
        }
        let Some(frame) = newest else {
            return Ok(None);
        };
        let capture_us = now_us();
        let composed_us = lag_us(&frame).map(|lag| capture_us.saturating_sub(lag));

        let content = frame
            .ContentSize()
            .map_err(|error| platform_error("ContentSize", &error))?;
        if content.Width <= 0 || content.Height <= 0 {
            return Ok(None);
        }
        if content != session.size {
            // The window or display changed size: a new pool at the new
            // size, and this frame (of the old buffers) is skipped.
            let _ = frame.Close();
            session.size = content;
            session
                .pool
                .Recreate(
                    &session.winrt_device,
                    DirectXPixelFormat::B8G8R8A8UIntNormalized,
                    FRAME_POOL_BUFFERS,
                    content,
                )
                .map_err(|error| platform_error("Direct3D11CaptureFramePool::Recreate", &error))?;
            return Ok(None);
        }

        let surface = frame
            .Surface()
            .map_err(|error| platform_error("Direct3D11CaptureFrame::Surface", &error))?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|error| {
            platform_error("QueryInterface(IDirect3DDxgiInterfaceAccess)", &error)
        })?;
        // SAFETY: `access` wraps the frame's texture; asking for the
        // texture interface only adds a reference to it.
        #[allow(unsafe_code)]
        let source: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(|error| {
            platform_error("IDirect3DDxgiInterfaceAccess::GetInterface", &error)
        })?;

        let (width, height) = (content.Width.unsigned_abs(), content.Height.unsigned_abs());
        let target = self.ring_texture(session, (width, height))?;
        let region = D3D11_BOX {
            left: 0,
            top: 0,
            front: 0,
            right: width,
            bottom: height,
            back: 1,
        };
        // SAFETY: both textures are live, BGRA, of the same device; the box
        // lies within the source (its content size, which the pool was made
        // at) and the target (made at exactly that size).
        #[allow(unsafe_code)]
        unsafe {
            session
                .context
                .CopySubresourceRegion(&target, 0, 0, 0, 0, &source, 0, Some(&region));
        }
        session.detail = FrameDetail {
            composed_us,
            changed: changed_share(&frame, width, height),
            merged,
        };
        // The pool's buffer goes back now; the copy is ordered before any
        // later use of it on the same immediate context.
        let _ = frame.Close();

        Ok(Some(CapturedFrame {
            frame: GpuFrame {
                timestamp: capture_us.saturating_mul(10),
                width,
                height,
                surface: Surface::D3d11(D3d11Texture {
                    texture: NativeHandle::new(target),
                    layout: SurfaceLayout::uncropped(width, height, PixelFormat::Bgra8),
                }),
            },
            capture_us,
        }))
    }
}

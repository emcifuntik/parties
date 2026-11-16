//! WASAPI process loopback: the only part of the crate with `unsafe`.
//!
//! Everything that decides something is in the pure modules next to this
//! one; here are the calls. One thread per capture does all of them: it
//! joins the multithreaded apartment, activates and starts the device,
//! then waits for packets and hands them to the [`Pipeline`]. The COM
//! objects never leave that thread. The only things shared with the owner
//! are the stop event (a kernel handle) and the atomics of [`Shared`].

#![allow(unsafe_code)]

use core::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::mpsc;
use std::thread::{JoinHandle, ThreadId};
use std::time::Duration;

use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{
    CloseHandle, E_NOINTERFACE, E_OUTOFMEMORY, E_UNEXPECTED, ERROR_INVALID_PARAMETER, HANDLE,
    WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_E_UNSUPPORTED_FORMAT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX,
};
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
};
use windows::Win32::System::Com::{
    BLOB, COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemAlloc, CoUninitialize,
};
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::{
    CreateEventW, GetCurrentProcessId, OpenProcess, PROCESS_SYNCHRONIZE, SetEvent,
    WaitForMultipleObjects,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{HRESULT, IUnknown, Interface, PCWSTR, Ref, implement};

use super::activation::{
    ActivationTarget, LoopbackMode, Unsupported, activation_refused, activation_target,
    check_build, mode_of,
};
use super::format::{FORMAT_LADDER, Input, SourceFormat};
use super::pipeline::Pipeline;
use super::state::{EndReason, Lifecycle, Transition, Wake};
use super::{
    ACTIVATION_TIMEOUT_MS, CaptureEvent, CaptureScope, Events, MAX_PACKETS_PER_WAKE, Shared, Sink,
    Stage, SystemCaptureError, WAIT_TIMEOUT_MS,
};

/// The buffer asked of the device, in units of 100 ns: 20 ms, as the C++
/// client asked.
const BUFFER_DURATION_HNS: i64 = 200_000;

/// The stream flags, as the C++ client set them: loopback, driven by an
/// event, and converted by the system from whatever its mix runs at to the
/// format named.
const STREAM_FLAGS: u32 = AUDCLNT_STREAMFLAGS_LOOPBACK
    | AUDCLNT_STREAMFLAGS_EVENTCALLBACK
    | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
    | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;

/// `HRESULT_FROM_WIN32(WAIT_TIMEOUT)`: what a start reports when the
/// activation did not complete in time.
const TIMED_OUT: i32 = 0x8007_0102_u32 as i32;

const fn failed(stage: Stage, error: &windows::core::Error) -> SystemCaptureError {
    SystemCaptureError::Failed {
        stage,
        hresult: error.code().0,
    }
}

/// A kernel handle that is closed when the value is dropped.
#[derive(Debug)]
struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        // SAFETY: the handle was returned open by the call that made this
        // value, which owns it alone: nothing else closes it, and nothing
        // uses it after this.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a kernel handle is valid in every thread of the process, and the
// calls made on these handles (setting and waiting for an event, waiting
// for a process, closing once in `drop`) may come from any thread, also at
// the same time.
unsafe impl Send for OwnedHandle {}
// SAFETY: as above: the value is a number that the kernel synchronises
// behind; no method here takes `&mut`.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    /// An event without a name, not signalled.
    fn event(manual_reset: bool) -> windows::core::Result<Self> {
        // SAFETY: no security attributes and no name: both pointers are
        // null, which the call takes as "default" and "anonymous".
        unsafe { CreateEventW(None, manual_reset, false, PCWSTR::null()) }.map(Self)
    }

    fn signal(&self) {
        // SAFETY: the handle is an open event, owned by `self`.
        let _ = unsafe { SetEvent(self.0) };
    }
}

/// The build of this Windows, or `None` if the system does not tell.
fn os_build() -> Option<u32> {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: `info` is a live structure of the type the call fills, with
    // its size field set as the call requires.
    let status = unsafe { RtlGetVersion(&raw mut info) };
    status.is_ok().then_some(info.dwBuildNumber)
}

pub(super) fn support(scope: CaptureScope) -> Result<(), Unsupported> {
    match os_build() {
        Some(build) => check_build(build, mode_of(scope)),
        // A Windows that does not tell its build is tried.
        None => Ok(()),
    }
}

/// Opens `process_id` to watch for its exit. `None` when the system does
/// not let this process watch it: the capture then runs without the watch.
fn watch_process(process_id: u32) -> Result<Option<OwnedHandle>, SystemCaptureError> {
    // SAFETY: plain values; the handle that comes back is owned by the
    // wrapper from here on.
    let handle = match unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, process_id) } {
        Ok(handle) => OwnedHandle(handle),
        Err(error) if error.code() == ERROR_INVALID_PARAMETER.to_hresult() => {
            return Err(SystemCaptureError::NoSuchProcess { process_id });
        }
        Err(_) => return Ok(None),
    };
    // SAFETY: the one handle in the list is open, owned by `handle`.
    let wait = unsafe { WaitForMultipleObjects(&[handle.0], false, 0) };
    if wait == WAIT_OBJECT_0 {
        // Signalled: the process has exited and only its object is left.
        Err(SystemCaptureError::NoSuchProcess { process_id })
    } else if wait == WAIT_TIMEOUT {
        Ok(Some(handle))
    } else {
        // A handle that cannot be waited on is no watch.
        Ok(None)
    }
}

/// The thread of a capture, as its handle holds it.
#[derive(Debug)]
pub(super) struct Running {
    stop: Arc<OwnedHandle>,
    thread: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl Running {
    pub(super) fn stop(&mut self) {
        self.stop.signal();
        let Some(thread) = self.thread.take() else {
            return;
        };
        if std::thread::current().id() == self.thread_id {
            // Called inside a callback: the thread cannot join itself. It
            // sees the stop event when the callback returns.
            return;
        }
        // A panic of a callback ended the thread; there is nothing to do
        // with it here.
        let _ = thread.join();
    }
}

pub(super) fn start(
    scope: CaptureScope,
    sink: Sink,
    on_event: Events,
    shared: Arc<Shared>,
) -> Result<(Running, SourceFormat), SystemCaptureError> {
    let build = os_build();
    if let Some(build) = build {
        check_build(build, mode_of(scope))?;
    }
    // SAFETY: the call takes nothing and cannot fail.
    let own_process_id = unsafe { GetCurrentProcessId() };
    let target = activation_target(scope, own_process_id)?;
    // The own process is not watched: it cannot exit while this runs.
    let watch = match scope {
        CaptureScope::ProcessTree { process_id } if process_id != own_process_id => {
            watch_process(process_id)?
        }
        _ => None,
    };
    let stop =
        Arc::new(OwnedHandle::event(true).map_err(|error| failed(Stage::StopEvent, &error))?);

    let (ready_sender, ready) = mpsc::sync_channel(1);
    let thread = {
        let stop = Arc::clone(&stop);
        std::thread::Builder::new()
            .name("parties-system-audio".into())
            .spawn(move || {
                run(Capture {
                    target,
                    build,
                    watch,
                    stop,
                    shared,
                    sink,
                    on_event,
                    ready: ready_sender,
                });
            })
            .map_err(|_| SystemCaptureError::Thread)?
    };
    match ready.recv() {
        Ok(Ok(format)) => Ok((
            Running {
                stop,
                thread_id: thread.thread().id(),
                thread: Some(thread),
            },
            format,
        )),
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(error)
        }
        // The thread died before it answered.
        Err(mpsc::RecvError) => {
            let _ = thread.join();
            Err(SystemCaptureError::Thread)
        }
    }
}

/// What the capture thread is started with.
struct Capture {
    target: ActivationTarget,
    build: Option<u32>,
    watch: Option<OwnedHandle>,
    stop: Arc<OwnedHandle>,
    shared: Arc<Shared>,
    sink: Sink,
    on_event: Events,
    ready: mpsc::SyncSender<Result<SourceFormat, SystemCaptureError>>,
}

/// The multithreaded apartment, joined by the capture thread for as long
/// as the value lives.
struct Apartment;

impl Apartment {
    fn join() -> Result<Self, HRESULT> {
        // SAFETY: the reserved pointer is null, as required. On success
        // (also "already joined") the thread owes one `CoUninitialize`,
        // which `drop` pays.
        let result = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if result.is_ok() {
            Ok(Self)
        } else {
            Err(result)
        }
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: pairs the successful `CoInitializeEx` of `join` on this
        // same thread; every COM object of the thread was released before,
        // because `run` declares the apartment first and so drops it last.
        unsafe { CoUninitialize() };
    }
}

/// Marks the capture as ended if the thread unwinds: a callback of the
/// owner panicked.
struct EndOnPanic<'a>(&'a Shared);

impl Drop for EndOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.lifecycle.apply(Transition::Ended(EndReason::Failed {
                hresult: E_UNEXPECTED.0,
            }));
        }
    }
}

/// The body of the capture thread.
fn run(capture: Capture) {
    let Capture {
        target,
        build,
        watch,
        stop,
        shared,
        mut sink,
        mut on_event,
        ready,
    } = capture;

    // As the other audio threads of the crate, and as the C++ did for this
    // one. A refusal leaves the thread at normal priority.
    let _ = thread_priority::set_current_thread_priority(thread_priority::ThreadPriority::Max);

    // Declared before the device, so that it is dropped after it.
    let _apartment = match Apartment::join() {
        Ok(apartment) => apartment,
        Err(result) => {
            let _ = ready.send(Err(SystemCaptureError::Failed {
                stage: Stage::Apartment,
                hresult: result.0,
            }));
            return;
        }
    };
    let device = match Device::open(target, build) {
        Ok(device) => device,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    let Some(mut pipeline) = Pipeline::new(device.format, Arc::clone(&shared.counters)) else {
        // Every format of the ladder has a converter; this is for a ladder
        // that someone extends without one.
        let _ = ready.send(Err(SystemCaptureError::Failed {
            stage: Stage::Initialize,
            hresult: AUDCLNT_E_UNSUPPORTED_FORMAT.0,
        }));
        return;
    };

    shared.lifecycle.apply(Transition::Started);
    if ready.send(Ok(device.format)).is_err() {
        // The owner is gone; so is the receiver of this.
        return;
    }
    drop(ready);

    let _end_on_panic = EndOnPanic(&shared);
    let outcome = device.pump(
        &stop,
        watch.as_ref(),
        &shared.lifecycle,
        &mut pipeline,
        &mut sink,
        &mut on_event,
    );
    // Leave the device before the owner is told.
    drop(device);
    if let Some(reason) = outcome
        && shared.lifecycle.apply(Transition::Ended(reason))
    {
        on_event(CaptureEvent::Ended(reason));
    }
}

/// Tells the waiting thread that the activation completed.
///
/// The system calls it on one of its own threads, so the object must be
/// agile: `implement` makes it so (it answers for `IAgileObject` and
/// marshals by the free-threaded marshaler), as `FtmBase` did in the C++.
/// Its one field is a sender, which may be used from any thread.
#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    done: mpsc::SyncSender<()>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        _operation: Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        // The result is read by the thread that waits, from its own
        // reference to the operation. A full channel means it was told.
        let _ = self.done.try_send(());
        Ok(())
    }
}

/// The activation parameters as the `PROPVARIANT` the call takes: a blob
/// that holds an `AUDIOCLIENT_ACTIVATION_PARAMS`.
///
/// The blob is allocated with the allocator of COM and owned by the
/// variant, whose `Drop` clears it with `PropVariantClear`. `None` when
/// the allocation fails.
fn activation_variant(target: ActivationTarget) -> Option<Box<PROPVARIANT>> {
    let params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: target.process_id,
                ProcessLoopbackMode: match target.mode {
                    LoopbackMode::IncludeTargetProcessTree => {
                        PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE
                    }
                    LoopbackMode::ExcludeTargetProcessTree => {
                        PROCESS_LOOPBACK_MODE_EXCLUDE_TARGET_PROCESS_TREE
                    }
                },
            },
        },
    };
    let size = size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>();
    // SAFETY: a plain allocation; a null result is handled below.
    let memory = unsafe { CoTaskMemAlloc(size) }.cast::<AUDIOCLIENT_ACTIVATION_PARAMS>();
    if memory.is_null() {
        return None;
    }
    // SAFETY: `memory` is a fresh allocation of `size` bytes, the size of
    // the structure, aligned for any type as the COM allocator guarantees,
    // and nothing else refers to it yet.
    unsafe { memory.write(params) };
    Some(Box::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_BLOB,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 {
                    blob: BLOB {
                        cbSize: size as u32,
                        pBlobData: memory.cast(),
                    },
                },
            }),
        },
    }))
}

/// Activates the process-loopback device for `target` and waits for the
/// audio client.
fn activate(
    target: ActivationTarget,
    build: Option<u32>,
) -> Result<IAudioClient, SystemCaptureError> {
    let refused = |hresult: HRESULT| activation_refused(build, hresult.0);

    let variant = activation_variant(target).ok_or(SystemCaptureError::Failed {
        stage: Stage::Activate,
        hresult: E_OUTOFMEMORY.0,
    })?;
    let (done_sender, done) = mpsc::sync_channel(1);
    let handler: IActivateAudioInterfaceCompletionHandler =
        ActivationHandler { done: done_sender }.into();

    // SAFETY: the path is a constant string of the system, the identifier
    // is that of `IAudioClient`, and `handler` is a live COM object that
    // the call takes its own reference to. `variant` is a valid
    // `PROPVARIANT` on the heap that is kept until the operation
    // completed, and leaked if it never does (below), so the system never
    // reads freed parameters.
    let operation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const *variant),
            &handler,
        )
    }
    .map_err(|error| refused(error.code()))?;

    if done
        .recv_timeout(Duration::from_millis(ACTIVATION_TIMEOUT_MS))
        .is_err()
    {
        // The operation may still read the parameters when it gets to
        // them: they stay where they are, for good.
        Box::leak(variant);
        return Err(SystemCaptureError::Failed {
            stage: Stage::Activate,
            hresult: TIMED_OUT,
        });
    }

    let mut result = HRESULT(0);
    let mut activated: Option<IUnknown> = None;
    // SAFETY: both pointers refer to live locals of the types the call
    // writes, and the operation has completed.
    unsafe { operation.GetActivateResult(&raw mut result, &raw mut activated) }
        .map_err(|error| refused(error.code()))?;
    result.ok().map_err(|error| refused(error.code()))?;
    activated
        .ok_or_else(|| refused(E_NOINTERFACE))?
        .cast::<IAudioClient>()
        .map_err(|error| refused(error.code()))
}

/// Names `format` to a fresh audio client.
fn initialize(client: &IAudioClient, format: SourceFormat) -> windows::core::Result<()> {
    let fields = format.wave_format();
    let wave = WAVEFORMATEX {
        wFormatTag: fields.format_tag,
        nChannels: fields.channels,
        nSamplesPerSec: fields.samples_per_sec,
        nAvgBytesPerSec: fields.avg_bytes_per_sec,
        nBlockAlign: fields.block_align,
        wBitsPerSample: fields.bits_per_sample,
        cbSize: 0,
    };
    // SAFETY: `wave` is a complete `WAVEFORMATEX` without extension
    // (`cbSize` is 0) that lives through the call, which copies it; the
    // session identifier is null, for the default session.
    unsafe {
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            STREAM_FLAGS,
            BUFFER_DURATION_HNS,
            0,
            &raw const wave,
            None,
        )
    }
}

/// A started process-loopback stream. Lives on the capture thread only.
struct Device {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    /// Signalled by the device when a packet is ready. Auto-reset.
    event: OwnedHandle,
    format: SourceFormat,
}

impl Device {
    /// Activates the device, names the first format of the ladder it
    /// takes, and starts the stream.
    fn open(target: ActivationTarget, build: Option<u32>) -> Result<Self, SystemCaptureError> {
        let mut refused = AUDCLNT_E_UNSUPPORTED_FORMAT.0;
        let mut opened = None;
        for format in FORMAT_LADDER {
            // A client per attempt: one that refused a format is not
            // asked again.
            let client = activate(target, build)?;
            match initialize(&client, format) {
                Ok(()) => {
                    opened = Some((client, format));
                    break;
                }
                Err(error) if error.code() == AUDCLNT_E_UNSUPPORTED_FORMAT => {
                    refused = error.code().0;
                }
                Err(error) => return Err(failed(Stage::Initialize, &error)),
            }
        }
        let Some((client, format)) = opened else {
            return Err(SystemCaptureError::Failed {
                stage: Stage::Initialize,
                hresult: refused,
            });
        };

        let event =
            OwnedHandle::event(false).map_err(|error| failed(Stage::DeviceEvent, &error))?;
        // SAFETY: `client` is an initialised audio client used by this
        // thread only; `event` is an open event that lives as long as the
        // client does (both are fields of the value returned, and the
        // stream is stopped before either is dropped).
        unsafe { client.SetEventHandle(event.0) }
            .map_err(|error| failed(Stage::DeviceEvent, &error))?;
        // SAFETY: `client` is initialised; the call returns a counted
        // interface of the type asked for.
        let capture = unsafe { client.GetService::<IAudioCaptureClient>() }
            .map_err(|error| failed(Stage::CaptureClient, &error))?;
        // SAFETY: `client` is initialised and has its event set.
        unsafe { client.Start() }.map_err(|error| failed(Stage::Start, &error))?;
        Ok(Self {
            client,
            capture,
            event,
            format,
        })
    }

    /// Reads the device until the owner stops the capture (`None`) or it
    /// cannot go on (why).
    fn pump(
        &self,
        stop: &OwnedHandle,
        watch: Option<&OwnedHandle>,
        lifecycle: &Lifecycle,
        pipeline: &mut Pipeline,
        sink: &mut Sink,
        on_event: &mut Events,
    ) -> Option<EndReason> {
        // The order decides who wins when several are signalled: see
        // `Wake`.
        let with_watch;
        let without_watch;
        let handles: &[HANDLE] = match watch {
            Some(watch) => {
                with_watch = [stop.0, watch.0, self.event.0];
                &with_watch
            }
            None => {
                without_watch = [stop.0, self.event.0];
                &without_watch
            }
        };
        loop {
            // SAFETY: every handle of the list is open: each is owned by a
            // value that outlives this loop.
            let wait = unsafe { WaitForMultipleObjects(handles, false, WAIT_TIMEOUT_MS) };
            match Wake::from_wait(wait.0, watch.is_some()) {
                Wake::Stop => return None,
                Wake::TargetExited => return Some(EndReason::TargetExited),
                Wake::Audio => {
                    if let Err(hresult) = self.drain(lifecycle, pipeline, sink, on_event) {
                        return Some(EndReason::from_hresult(hresult));
                    }
                }
                Wake::Timeout => match self.drain(lifecycle, pipeline, sink, on_event) {
                    // The device answers and has nothing: it is mute.
                    Ok(0) => pipeline.idle(
                        Duration::from_millis(u64::from(WAIT_TIMEOUT_MS)),
                        &mut **on_event,
                    ),
                    Ok(_) => {}
                    Err(hresult) => return Some(EndReason::from_hresult(hresult)),
                },
                Wake::Failed => {
                    return Some(EndReason::Failed {
                        hresult: windows::core::Error::from_thread().code().0,
                    });
                }
            }
        }
    }

    /// Hands the packets the device holds to the pipeline: at most
    /// [`MAX_PACKETS_PER_WAKE`], so that a stop is seen in time, and none
    /// after a callback stopped the capture. Returns how many it handed
    /// over, or the answer of a call that failed.
    fn drain(
        &self,
        lifecycle: &Lifecycle,
        pipeline: &mut Pipeline,
        sink: &mut Sink,
        on_event: &mut Events,
    ) -> Result<usize, i32> {
        let frame_bytes = self.format.bytes_per_frame();
        for taken in 0..MAX_PACKETS_PER_WAKE {
            if taken > 0 && !lifecycle.state().is_live() {
                // A callback stopped the capture: it gets nothing more.
                return Ok(taken);
            }
            // SAFETY: the capture client is a live interface of a started
            // stream, used by this thread only.
            let pending =
                unsafe { self.capture.GetNextPacketSize() }.map_err(|error| error.code().0)?;
            if pending == 0 {
                return Ok(taken);
            }

            let mut data = core::ptr::null_mut::<u8>();
            let mut frames = 0_u32;
            let mut flags = 0_u32;
            // SAFETY: the three pointers refer to live locals of the types
            // the call writes; the positions are not asked for (null).
            unsafe {
                self.capture
                    .GetBuffer(&raw mut data, &raw mut frames, &raw mut flags, None, None)
            }
            .map_err(|error| error.code().0)?;
            if frames == 0 {
                // "The buffer is empty": nothing was handed out, so there
                // is nothing to give back.
                return Ok(taken);
            }

            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null();
            let discontinuity = flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0;
            let input = if silent {
                Input::Silence {
                    frames: frames as usize,
                }
            } else {
                // SAFETY: `GetBuffer` succeeded with a pointer that is not
                // null: it refers to `frames` frames of `frame_bytes`
                // bytes each, in the format the stream was initialised
                // with, which the device neither frees nor writes until
                // `ReleaseBuffer` below. The slice is used only inside
                // this iteration, before that call; bytes have no
                // alignment to respect.
                Input::Samples(unsafe {
                    core::slice::from_raw_parts(data, frames as usize * frame_bytes)
                })
            };
            pipeline.packet(input, discontinuity, &mut **sink, &mut **on_event);

            // SAFETY: gives back exactly the packet `GetBuffer` handed
            // out; nothing refers to its bytes any more.
            unsafe { self.capture.ReleaseBuffer(frames) }.map_err(|error| error.code().0)?;
        }
        Ok(MAX_PACKETS_PER_WAKE)
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: `client` is a live interface on its own thread; stopping
        // a stream that already stopped (or was taken away) is answered
        // with a code that is ignored.
        let _ = unsafe { self.client.Stop() };
    }
}

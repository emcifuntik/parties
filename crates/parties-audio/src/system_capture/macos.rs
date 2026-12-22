//! ScreenCaptureKit without its pictures: the sound of the system, or of
//! one application, on macOS.
//!
//! The system hands blocks of 32-bit float to a queue of its own. There
//! they are copied, interleaved, and passed to the thread of the capture,
//! which does everything else, as the one of Windows does: it feeds the
//! [`Pipeline`], watches the process whose sound is captured, and tells the
//! owner what happens. The objects of the system never leave that thread.
//!
//! | Scope | What is asked for |
//! |---|---|
//! | [`CaptureScope::System`] | A display with everything on it, without the sound of this process |
//! | [`CaptureScope::ProcessTree`] | The display with the one application on it; the system counts the helpers of an application as that application |
//!
//! It takes the permission to record the screen, which the share whose
//! sound this is has already. A stream always draws a picture too: one of
//! two by two pixels an hour, which nobody is handed.

#![allow(unsafe_code)]

use core::ffi::c_void;
use core::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{JoinHandle, ThreadId};
use std::time::{Duration, Instant};

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatLinearPCM,
};
use objc2_core_graphics::{CGMainDisplayID, CGPreflightScreenCaptureAccess};
use objc2_core_media::{CMAudioFormatDescriptionGetStreamBasicDescription, CMSampleBuffer, CMTime};
use objc2_foundation::{NSArray, NSError, NSObject, NSObjectProtocol};
use objc2_screen_capture_kit::{
    SCContentFilter, SCRunningApplication, SCShareableContent, SCStream, SCStreamConfiguration,
    SCStreamDelegate, SCStreamErrorCode, SCStreamOutput, SCStreamOutputType,
};

use super::activation::Unsupported;
use super::format::{Input, SourceFormat};
use super::pipeline::Pipeline;
use super::state::{EndReason, Transition};
use super::{
    ACTIVATION_TIMEOUT_MS, CHANNELS, CaptureEvent, CaptureScope, EndOnPanic, Events, SAMPLE_RATE,
    Shared, Sink, Stage, SystemCaptureError, WAIT_TIMEOUT_MS,
};

/// `ETIMEDOUT`: what a start reports when the system did not answer.
const TIMED_OUT: i32 = 60;

/// `kAudio_ParamError`: what a capture ends with when the system delivers
/// another format than the one it was asked for.
const OTHER_FORMAT: i32 = -50;

/// Blocks that wait for the thread of the capture: over a second, at the
/// 20 ms the system gives at a time. What does not fit is lost.
const WAITING_BLOCKS: usize = 64;

/// The most frames taken from one block of the system: a second.
const MAX_FRAMES: usize = SAMPLE_RATE as usize;

/// How far the time of a block may be from the end of the one before while
/// it still continues it, in seconds.
const CONTINUES_WITHIN: f64 = 0.002;

/// What the queue of the system passes to the thread.
enum Message {
    /// Interleaved frames in [`SourceFormat::WANTED`].
    Sound { bytes: Vec<u8>, continues: bool },
    /// The system ended the capture.
    Ended(EndReason),
    /// The owner stopped it: the flag says so, this only wakes the thread.
    Wake,
}

struct Feed {
    thread: SyncSender<Message>,
    /// When the next block begins if it continues the last, in seconds.
    expected: Option<f64>,
}

impl Feed {
    fn block(&mut self, sample: &CMSampleBuffer) {
        let Some((bytes, frames)) = interleaved(sample) else {
            let _ = self.thread.try_send(Message::Ended(EndReason::Failed {
                hresult: OTHER_FORMAT,
            }));
            return;
        };
        if frames == 0 {
            return;
        }
        // SAFETY: getters of a live sample.
        let at = unsafe { sample.presentation_time_stamp().seconds() };
        let continues = self
            .expected
            .is_some_and(|expected| (at - expected).abs() < CONTINUES_WITHIN);
        let sound = Message::Sound { bytes, continues };
        self.expected = match self.thread.try_send(sound) {
            Ok(()) => Some(at + frames as f64 / f64::from(SAMPLE_RATE)),
            // What was lost leaves a gap before the next block.
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => None,
        };
    }
}

define_class!(
    // SAFETY: the superclass has no requirements of its own, and the class
    // has no `Drop`.
    #[unsafe(super(NSObject))]
    #[name = "PartiesSoundOutput"]
    #[ivars = Mutex<Feed>]
    struct Output;

    // SAFETY: the protocol asks for nothing more than an object.
    unsafe impl NSObjectProtocol for Output {}

    // SAFETY: the method has the signature of the protocol.
    unsafe impl SCStreamOutput for Output {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn heard(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind == SCStreamOutputType::Audio {
                self.feed().block(sample);
            }
        }
    }

    // SAFETY: the method has the signature of the protocol.
    unsafe impl SCStreamDelegate for Output {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            let hresult = code(error);
            let reason = match SCStreamErrorCode(error.code()) {
                SCStreamErrorCode::SystemStoppedStream => EndReason::DeviceLost { hresult },
                _ => EndReason::Failed { hresult },
            };
            let _ = self.feed().thread.try_send(Message::Ended(reason));
        }
    }
);

impl Output {
    fn new(thread: SyncSender<Message>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Mutex::new(Feed {
            thread,
            expected: None,
        }));
        // SAFETY: the initializer of NSObject.
        unsafe { msg_send![super(this), init] }
    }

    fn feed(&self) -> std::sync::MutexGuard<'_, Feed> {
        self.ivars().lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The frames of `sample` in [`SourceFormat::WANTED`], and how many. None
/// when it holds something else than 48 kHz stereo float.
fn interleaved(sample: &CMSampleBuffer) -> Option<(Vec<u8>, usize)> {
    /// An `AudioBufferList` with room for a buffer per channel.
    #[repr(C)]
    struct Planes {
        count: u32,
        buffers: [AudioBuffer; CHANNELS],
    }

    // SAFETY: getters of a live sample; the description it points to
    // belongs to the format, which is held meanwhile.
    let (frames, format) = unsafe {
        let description = sample.format_description()?;
        let format = CMAudioFormatDescriptionGetStreamBasicDescription(&description).as_ref()?;
        (sample.num_samples(), *format)
    };
    let planar = format.mFormatFlags & kAudioFormatFlagIsNonInterleaved != 0;
    if format.mFormatID != kAudioFormatLinearPCM
        || format.mFormatFlags & kAudioFormatFlagIsFloat == 0
        || format.mBitsPerChannel != 32
        || format.mChannelsPerFrame as usize != CHANNELS
        || format.mSampleRate != f64::from(SAMPLE_RATE)
    {
        return None;
    }
    let frames = usize::try_from(frames).ok()?.min(MAX_FRAMES);
    let mut samples = vec![0.0_f32; frames * CHANNELS];
    if frames == 0 {
        return Some((Vec::new(), 0));
    }
    let start = samples.as_mut_ptr();
    let part = if planar { frames } else { samples.len() };
    let mut planes = Planes {
        count: if planar { CHANNELS as u32 } else { 1 },
        buffers: core::array::from_fn(|channel| AudioBuffer {
            mNumberChannels: if planar { 1 } else { CHANNELS as u32 },
            mDataByteSize: (part * size_of::<f32>()) as u32,
            // Of an interleaved block only the first is read.
            mData: start
                .wrapping_add(if planar { channel * frames } else { 0 })
                .cast::<c_void>(),
        }),
    };
    // SAFETY: `planes` has the layout of an `AudioBufferList` of `count`
    // buffers, each with the length of its part of `samples`, which is
    // alive and not looked at during the call.
    let status = unsafe {
        sample.copy_pcm_data_into_audio_buffer_list(
            0,
            frames as i32,
            NonNull::from(&mut planes).cast::<AudioBufferList>(),
        )
    };
    if status != 0 {
        return None;
    }
    let mut bytes = Vec::with_capacity(samples.len() * size_of::<f32>());
    if planar {
        let (left, right) = samples.split_at(frames);
        for (left, right) in left.iter().zip(right) {
            bytes.extend_from_slice(&left.to_le_bytes());
            bytes.extend_from_slice(&right.to_le_bytes());
        }
    } else {
        bytes.extend(samples.iter().flat_map(|sample| sample.to_le_bytes()));
    }
    Some((bytes, frames))
}

fn code(error: &NSError) -> i32 {
    i32::try_from(error.code()).unwrap_or(i32::MIN)
}

const fn failed(stage: Stage, hresult: i32) -> SystemCaptureError {
    SystemCaptureError::Failed { stage, hresult }
}

/// Something the system hands to a block of ours on a queue of its own.
struct Handed<T>(T);

// SAFETY: only the list of ScreenCaptureKit goes through here, which nobody
// changes after it was made.
unsafe impl<T> Send for Handed<T> {}

/// Waits for what a block of the system says.
fn heard<T>(
    stage: Stage,
    answer: &Receiver<Result<T, SystemCaptureError>>,
) -> Result<T, SystemCaptureError> {
    answer
        .recv_timeout(Duration::from_millis(ACTIVATION_TIMEOUT_MS))
        .map_err(|_| failed(stage, TIMED_OUT))?
}

/// The displays, windows and applications there are.
fn content() -> Result<Retained<SCShareableContent>, SystemCaptureError> {
    // Connects a program without a window to the window server, which
    // ScreenCaptureKit takes for granted.
    CGMainDisplayID();
    let (say, answer) = mpsc::sync_channel(1);
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: live objects or null; the list is retained before the
            // block returns.
            let said = unsafe {
                match (Retained::retain(content), error.as_ref()) {
                    (Some(content), _) => Ok(Handed(content)),
                    (None, error) => Err(failed(Stage::Activate, error.map_or(0, code))),
                }
            };
            let _ = say.try_send(said);
        },
    );
    // SAFETY: the block takes what the method gives it, and the system
    // keeps its own reference to it until it has called it.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, false, &block,
        );
    }
    heard(Stage::Activate, &answer).map(|content| content.0)
}

/// Calls `ask` with a block that takes an error or nothing, and waits for
/// it to be called.
fn done(
    stage: Stage,
    ask: impl FnOnce(&DynBlock<dyn Fn(*mut NSError)>),
) -> Result<(), SystemCaptureError> {
    let (say, answer) = mpsc::sync_channel(1);
    let block = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: a live error or null, looked at before the block returns.
        let error = unsafe { error.as_ref() };
        let _ = say.try_send(error.map_or(Ok(()), |error| Err(failed(stage, code(error)))));
    });
    ask(&block);
    heard(stage, &answer)
}

/// A stream of the system that runs until it is dropped.
struct Stream {
    stream: Retained<SCStream>,
    /// The stream holds its delegate weakly.
    _output: Retained<Output>,
}

impl Stream {
    fn open(scope: CaptureScope, thread: SyncSender<Message>) -> Result<Self, SystemCaptureError> {
        let filter = filter(scope)?;
        let output = Output::new(thread);
        // SAFETY: setters that take plain values, and live objects; the
        // output lives as long as the stream, and its methods may be called
        // from any thread.
        let stream = unsafe {
            let wanted = SCStreamConfiguration::new();
            wanted.setCapturesAudio(true);
            wanted.setSampleRate(SAMPLE_RATE as isize);
            wanted.setChannelCount(CHANNELS as isize);
            wanted.setExcludesCurrentProcessAudio(scope == CaptureScope::System);
            wanted.setWidth(2);
            wanted.setHeight(2);
            wanted.setMinimumFrameInterval(CMTime::new(3_600, 1));
            wanted.setShowsCursor(false);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &wanted,
                Some(ProtocolObject::from_ref(&*output)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*output),
                    SCStreamOutputType::Audio,
                    None,
                )
                .map_err(|error| failed(Stage::CaptureClient, code(&error)))?;
            stream
        };
        done(Stage::Start, |block| {
            // SAFETY: the system keeps its own reference to the block until
            // it has called it.
            unsafe { stream.startCaptureWithCompletionHandler(Some(block)) };
        })?;
        Ok(Self {
            stream,
            _output: output,
        })
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // An error says that it had stopped already.
        let _ = done(Stage::Start, |block| {
            // SAFETY: the stream runs or has ended, and the system keeps
            // its own reference to the block until it has called it.
            unsafe { self.stream.stopCaptureWithCompletionHandler(Some(block)) };
        });
    }
}

/// What of the system `scope` is.
fn filter(scope: CaptureScope) -> Result<Retained<SCContentFilter>, SystemCaptureError> {
    /// `kCGErrorInvalidConnection` and the like have no name here: there is
    /// no display to listen beside.
    const NO_DISPLAY: i32 = -3815;

    let content = content()?;
    // SAFETY: getters without arguments.
    let (displays, applications) = unsafe { (content.displays(), content.applications()) };
    let display = displays
        .firstObject()
        .ok_or_else(|| failed(Stage::Activate, NO_DISPLAY))?;
    let filter = SCContentFilter::alloc();
    match scope {
        // SAFETY: a live display of the list, and no windows.
        CaptureScope::System => Ok(unsafe {
            SCContentFilter::initWithDisplay_excludingWindows(filter, &display, &NSArray::new())
        }),
        CaptureScope::ProcessTree { process_id } => {
            let of_the_process = |application: &Retained<SCRunningApplication>| {
                // SAFETY: a getter without arguments.
                u32::try_from(unsafe { application.processID() }) == Ok(process_id)
            };
            let application = applications
                .to_vec()
                .into_iter()
                .find(of_the_process)
                .ok_or(SystemCaptureError::NoSuchProcess { process_id })?;
            // SAFETY: a live display and a live application of the list, and
            // no windows.
            Ok(unsafe {
                SCContentFilter::initWithDisplay_includingApplications_exceptingWindows(
                    filter,
                    &display,
                    &NSArray::from_retained_slice(&[application]),
                    &NSArray::new(),
                )
            })
        }
    }
}

/// Whether there is a process `process_id`.
fn runs(process_id: u32) -> bool {
    let Some(process_id) = i32::try_from(process_id).ok().filter(|id| *id > 0) else {
        return false;
    };
    // SAFETY: a plain call; signal 0 is sent to nobody, only the process is
    // looked for.
    let found = unsafe { libc::kill(process_id, 0) } == 0;
    // Somebody else's process exists too.
    found || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

pub(super) fn support(_scope: CaptureScope) -> Result<(), Unsupported> {
    if CGPreflightScreenCaptureAccess() {
        Ok(())
    } else {
        Err(Unsupported::NotAllowed)
    }
}

/// The thread of a capture, as its handle holds it.
#[derive(Debug)]
pub(super) struct Running {
    stop: Arc<AtomicBool>,
    wake: SyncSender<Message>,
    thread: Option<JoinHandle<()>>,
    thread_id: ThreadId,
}

impl Running {
    pub(super) fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // A queue that is full wakes the thread as well.
        let _ = self.wake.try_send(Message::Wake);
        let Some(thread) = self.thread.take() else {
            return;
        };
        if std::thread::current().id() == self.thread_id {
            // Called inside a callback: the thread cannot join itself. It
            // sees the flag when the callback returns.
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
    if let CaptureScope::ProcessTree { process_id } = scope
        && !runs(process_id)
    {
        return Err(SystemCaptureError::NoSuchProcess { process_id });
    }
    support(scope)?;
    let stop = Arc::new(AtomicBool::new(false));
    let (wake, messages) = mpsc::sync_channel(WAITING_BLOCKS);
    let (ready, is_ready) = mpsc::sync_channel(1);
    let thread = {
        let (stop, sender) = (Arc::clone(&stop), wake.clone());
        std::thread::Builder::new()
            .name("parties-system-audio".into())
            .spawn(move || {
                crate::priority::raise_worker();
                let stream = match Stream::open(scope, sender) {
                    Ok(stream) => stream,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    }
                };
                let Some(pipeline) =
                    Pipeline::new(SourceFormat::WANTED, Arc::clone(&shared.counters))
                else {
                    let _ = ready.send(Err(failed(Stage::Initialize, OTHER_FORMAT)));
                    return;
                };
                shared.lifecycle.apply(Transition::Started);
                if ready.send(Ok(())).is_ok() {
                    run(
                        scope, stream, &messages, &stop, &shared, pipeline, sink, on_event,
                    );
                }
            })
            .map_err(|_| SystemCaptureError::Thread)?
    };
    match is_ready.recv() {
        Ok(Ok(())) => Ok((
            Running {
                stop,
                wake,
                thread_id: thread.thread().id(),
                thread: Some(thread),
            },
            SourceFormat::WANTED,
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

/// The body of the capture thread once the stream runs.
#[allow(clippy::too_many_arguments)]
fn run(
    scope: CaptureScope,
    stream: Stream,
    messages: &Receiver<Message>,
    stop: &AtomicBool,
    shared: &Shared,
    mut pipeline: Pipeline,
    mut sink: Sink,
    mut on_event: Events,
) {
    const WAIT: Duration = Duration::from_millis(WAIT_TIMEOUT_MS as u64);

    let _end_on_panic = EndOnPanic(shared);
    let mut looked = Instant::now();
    let reason = loop {
        let message = messages.recv_timeout(WAIT);
        if stop.load(Ordering::Acquire) {
            return;
        }
        match message {
            Ok(Message::Sound { bytes, continues }) => {
                pipeline.packet(Input::Samples(&bytes), !continues, &mut sink, &mut on_event);
            }
            Ok(Message::Ended(reason)) => break reason,
            Ok(Message::Wake) => {}
            Err(RecvTimeoutError::Timeout) => pipeline.idle(WAIT, &mut on_event),
            // The stream holds the other end.
            Err(RecvTimeoutError::Disconnected) => break EndReason::Failed { hresult: 0 },
        }
        if looked.elapsed() >= WAIT {
            looked = Instant::now();
            if let CaptureScope::ProcessTree { process_id } = scope
                && !runs(process_id)
            {
                break EndReason::TargetExited;
            }
        }
    };
    // Leave the device before the owner is told.
    drop(stream);
    if shared.lifecycle.apply(Transition::Ended(reason)) {
        on_event(CaptureEvent::Ended(reason));
    }
}

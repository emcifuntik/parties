//! The callbacks of the voice-processing unit, and what they work on.
//!
//! Both come on a thread of the system. Each works on what is in its
//! [`Lane`], and only while the door of the lane is open. The lanes live as
//! long as the program: no header says when the last callback of a unit that
//! was stopped or disposed is over, and one that comes late has to find a
//! shut door and not freed memory. That is a few hundred bytes for each
//! backend, and a program makes one when it starts its sound. Another pair is
//! made when a callback hangs in one, which keeps the old one
//! ([`super::door`]).
//!
//! A callback allocates nothing, waits for nothing and calls nothing of the
//! system but the unit's own `AudioUnitRender`, which is how the samples of
//! the microphone are fetched.

#![allow(unsafe_code)]

use core::cell::UnsafeCell;
use core::ffi::c_void;
use core::ptr::{self, NonNull};
use std::panic::{AssertUnwindSafe, catch_unwind};

use objc2_audio_toolbox::{
    AudioUnit, AudioUnitElement, AudioUnitRender, AudioUnitRenderActionFlags,
};
use objc2_core_audio_types::{AudioBuffer, AudioBufferList, AudioTimeStamp};

use super::door::{Door, Stuck};
use super::format::{bytes_of, samples_in};
use super::seam::{CaptureEnd, PlaybackEnd};
use crate::device::callback;

/// The bus of the microphone.
pub(super) const INPUT_BUS: AudioUnitElement = 1;

/// The channels of the microphone, asked for and rendered.
pub(super) const CAPTURE_CHANNELS: u32 = 1;

/// `noErr`.
pub(super) const NO_ERROR: i32 = 0;

/// What a callback works on, behind its door.
pub(super) struct Lane<T> {
    pub(super) door: Door,
    end: UnsafeCell<Option<T>>,
}

impl<T> Lane<T> {
    const fn new() -> Self {
        Self {
            door: Door::new(),
            end: UnsafeCell::new(None),
        }
    }

    /// Runs `work` on the end while the door is open.
    fn with(&self, work: impl FnOnce(&mut T)) -> bool {
        let Some(_inside) = self.door.enter() else {
            return false;
        };
        // SAFETY: the door lets one in at a time, and the owner reaches for
        // the end only behind a shut door (`replace`). So this is the only
        // reference until `_inside` is dropped, after the last use.
        let end = unsafe { &mut *self.end.get() };
        end.as_mut().map(work).is_some()
    }

    /// Shuts the door and puts another end behind it. Behind one that is
    /// given up everything stays as it is.
    ///
    /// # Safety
    ///
    /// Only from the thread that owns the unit: no two of these at once.
    pub(super) unsafe fn replace(&self, end: Option<T>) -> Result<(), Stuck> {
        self.door.shut()?;
        // SAFETY: nobody is behind a door that is shut, and only this thread
        // opens it, as the caller promises.
        unsafe { *self.end.get() = end };
        Ok(())
    }
}

/// The ends of both directions. The microphone's comes with the unit to
/// render from.
pub(super) struct Lanes {
    pub(super) capture: Lane<(CaptureEnd, AudioUnit)>,
    pub(super) playback: Lane<PlaybackEnd>,
}

// SAFETY: what is behind a door is reached by one thread at a time (`Lane`),
// and may be moved between threads: the ends are, and the unit is a handle
// whose `AudioUnitRender` is made to be called on another thread than the
// one that made it.
unsafe impl Sync for Lanes {}

impl Lanes {
    /// Lanes that are never freed. See the module documentation.
    pub(super) fn for_ever() -> &'static Self {
        Box::leak(Box::new(Self {
            capture: Lane::new(),
            playback: Lane::new(),
        }))
    }

    /// Shuts both doors: whether nobody is inside any more.
    pub(super) fn shut(&self) -> Result<(), Stuck> {
        let capture = self.capture.door.shut();
        self.playback.door.shut().and(capture)
    }

    /// Whether a callback hangs in here, and the lanes are its own for good.
    pub(super) fn are_given_up(&self) -> bool {
        self.capture.door.is_given_up() || self.playback.door.is_given_up()
    }
}

/// The samples of the one buffer of an interleaved format: its address, how
/// many there are, and the channels. None when there is nothing to touch.
///
/// # Safety
///
/// `list` is null, or a list of buffers as the unit passes them.
unsafe fn buffer_of(
    list: *const AudioBufferList,
    frames: u32,
) -> Option<(NonNull<f32>, usize, usize)> {
    // SAFETY: the caller's promise. A list has one buffer at least.
    let list = unsafe { list.as_ref() }?;
    if list.mNumberBuffers == 0 {
        return None;
    }
    let AudioBuffer {
        mNumberChannels: channels,
        mDataByteSize: bytes,
        mData: data,
    } = list.mBuffers[0];
    let data = NonNull::new(data.cast::<f32>()).filter(|data| data.is_aligned())?;
    let count = samples_in(bytes, frames, channels);
    (count > 0).then_some((data, count, channels as usize))
}

/// The callback of the speakers: fills what they play next.
pub(super) unsafe extern "C-unwind" fn play(
    lanes: NonNull<c_void>,
    _flags: NonNull<AudioUnitRenderActionFlags>,
    _time: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    buffers: *mut AudioBufferList,
) -> i32 {
    // Nothing in here panics. If it did, it would not get into the system.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: this is the address given with the callback, of lanes that
        // are never freed.
        let lanes = unsafe { lanes.cast::<Lanes>().as_ref() };
        // SAFETY: the unit passes its list.
        let Some((data, count, channels)) = (unsafe { buffer_of(buffers, frames) }) else {
            return;
        };
        // SAFETY: the buffer has room for as many samples (`samples_in`), is
        // aligned, and is nobody else's until this returns; what it holds
        // before is some float.
        let output = unsafe { core::slice::from_raw_parts_mut(data.as_ptr(), count) };
        let played = lanes.playback.with(|end| {
            callback::playback(output, channels, &mut end.source, &end.health, |s| s);
        });
        if !played {
            output.fill(0.0);
        }
    }));
    NO_ERROR
}

/// The callback of the microphone: takes what it heard. The unit gives no
/// samples with it; they are rendered here.
pub(super) unsafe extern "C-unwind" fn hear(
    lanes: NonNull<c_void>,
    flags: NonNull<AudioUnitRenderActionFlags>,
    time: NonNull<AudioTimeStamp>,
    _bus: u32,
    frames: u32,
    _buffers: *mut AudioBufferList,
) -> i32 {
    // As above.
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: as in `play`.
        let lanes = unsafe { lanes.cast::<Lanes>().as_ref() };
        lanes.capture.with(|(end, unit)| {
            // Without an address the unit renders into a buffer of its own
            // (`AUComponent.h`).
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: CAPTURE_CHANNELS,
                    mDataByteSize: bytes_of(frames, CAPTURE_CHANNELS),
                    mData: ptr::null_mut(),
                }],
            };
            // SAFETY: the unit is alive: it takes this end away before it is
            // disposed, and waits for a callback that is inside. A unit that
            // waited in vain is never disposed. The flags
            // and the time are those of this callback, and the list has the
            // one buffer of the format that was read back.
            let status = unsafe {
                AudioUnitRender(
                    *unit,
                    flags.as_ptr(),
                    time,
                    INPUT_BUS,
                    frames,
                    NonNull::from(&mut list),
                )
            };
            // SAFETY: the list is live, and the unit filled it in.
            let heard = unsafe { buffer_of(&raw const list, frames) };
            match heard {
                Some((data, count, channels)) if status == NO_ERROR => {
                    // SAFETY: the unit rendered as many samples (`samples_in`)
                    // to an aligned buffer, which is valid for this cycle of
                    // its thread.
                    let data = unsafe { core::slice::from_raw_parts(data.as_ptr(), count) };
                    callback::capture(data, channels, &mut end.sink, &end.health, |s| s);
                }
                // More frames than were announced, or a moment without
                // sound. It is lost, and counted.
                _ => end.health.note_xrun(),
            }
        });
    }));
    NO_ERROR
}

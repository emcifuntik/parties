//! The voice-processing unit of iOS: `kAudioUnitSubType_VoiceProcessingIO`.
//!
//! It is one unit for the microphone and the speakers, which is what lets it
//! take the sound of the one out of the other. Bus 0 is the output and bus 1
//! the input (`AUComponent.h`); each has one side towards the hardware and
//! one towards the client, and converts between them.
//!
//! What it does with the voice besides is left as it comes: the echo
//! cancellation, the noise suppression and the gain control, which is on
//! unless it is turned off (`AudioUnitProperties.h`).
//!
//! Its callbacks and what they work on are in [`super::lanes`].

#![allow(unsafe_code)]

use core::cell::Cell;
use core::ffi::c_void;
use core::ptr::{self, NonNull};

use objc2_audio_toolbox::{
    AURenderCallback, AURenderCallbackStruct, AudioComponentDescription, AudioComponentFindNext,
    AudioComponentInstanceDispose, AudioComponentInstanceNew, AudioOutputUnitStart,
    AudioOutputUnitStop, AudioUnit, AudioUnitElement, AudioUnitGetProperty, AudioUnitInitialize,
    AudioUnitPropertyID, AudioUnitScope, AudioUnitSetProperty, AudioUnitUninitialize,
    kAudioOutputUnitProperty_EnableIO, kAudioOutputUnitProperty_IsRunning,
    kAudioOutputUnitProperty_SetInputCallback, kAudioUnitManufacturer_Apple,
    kAudioUnitProperty_MaximumFramesPerSlice, kAudioUnitProperty_SetRenderCallback,
    kAudioUnitProperty_StreamFormat, kAudioUnitScope_Global, kAudioUnitScope_Input,
    kAudioUnitScope_Output, kAudioUnitSubType_VoiceProcessingIO, kAudioUnitType_Output,
};
use objc2_core_audio_types::{
    AudioStreamBasicDescription, kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat,
    kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagIsPacked, kAudioFormatLinearPCM,
};

use super::av_session;
use super::door::{Door, Stuck};
use super::events::SharedLog;
use super::format::{
    Described, SAMPLE_BYTES, UnitFormat, agree_on_channels, bytes_of, needed, period_frames,
    whole_rate,
};
use super::lanes::{CAPTURE_CHANNELS, INPUT_BUS, Lanes, NO_ERROR, hear, play};
use super::refusal::refusal;
use super::seam::{CaptureEnd, PlaybackEnd, UnitMaker, VoiceUnit};
use crate::device::{DeviceError, Direction};

/// The bus of the speakers. Properties of the whole unit are on it too.
const OUTPUT_BUS: AudioUnitElement = 0;

/// The most frames the unit moves at once. Apple's guide for the I/O buffer
/// names 0.093 s as the longest, which is this many at 44.1 kHz. A callback
/// that wants more is one the unit refuses.
const MOST_FRAMES: u32 = 4_096;

fn checked(what: &str, status: i32) -> Result<(), DeviceError> {
    if status == NO_ERROR {
        Ok(())
    } else {
        Err(refusal(what, i64::from(status)))
    }
}

/// Makes the units of a backend.
pub(super) struct UnitFactory {
    log: SharedLog,
    /// Those of the next unit. A unit that hangs keeps its own.
    lanes: Cell<&'static Lanes>,
}

impl UnitFactory {
    /// `log` knows when the sound was taken away.
    pub(super) fn new(log: SharedLog) -> Self {
        Self {
            log,
            lanes: Cell::new(Lanes::for_ever()),
        }
    }
}

impl UnitMaker for UnitFactory {
    type Unit = VoiceProcessingUnit;

    fn make(&self) -> Result<VoiceProcessingUnit, DeviceError> {
        let mut description = AudioComponentDescription {
            componentType: kAudioUnitType_Output,
            componentSubType: kAudioUnitSubType_VoiceProcessingIO,
            componentManufacturer: kAudioUnitManufacturer_Apple,
            componentFlags: 0,
            componentFlagsMask: 0,
        };
        // SAFETY: the description lives through the call, and null asks for
        // the first component that fits.
        let component =
            unsafe { AudioComponentFindNext(ptr::null_mut(), NonNull::from(&mut description)) };
        if component.is_null() {
            return Err(DeviceError::Backend(
                "there is no voice-processing unit".to_owned(),
            ));
        }
        let mut unit: AudioUnit = ptr::null_mut();
        // SAFETY: the component was found, and the instance is written to a
        // live value.
        let status = unsafe { AudioComponentInstanceNew(component, NonNull::from(&mut unit)) };
        checked("making the voice-processing unit", status)?;
        if self.lanes.get().are_given_up() {
            self.lanes.set(Lanes::for_ever());
        }
        Ok(VoiceProcessingUnit {
            unit,
            initialized: false,
            lanes: self.lanes.get(),
        })
    }

    fn losses(&self) -> u64 {
        self.log.lock().losses()
    }

    fn resets(&self) -> u64 {
        self.log.lock().resets()
    }
}

/// The unit. It stays on the thread that made it. Its functions that wait
/// for a callback do so at the doors of the lanes, before the system would.
pub(super) struct VoiceProcessingUnit {
    /// An instance that is disposed in `drop` and nowhere else, and not at
    /// all when a callback hangs in it.
    unit: AudioUnit,
    initialized: bool,
    lanes: &'static Lanes,
}

/// A value of a property that is plain data.
trait Plain: Copy {
    const NONE: Self;
}

impl Plain for u32 {
    const NONE: Self = 0;
}

impl Plain for AudioStreamBasicDescription {
    const NONE: Self = Self {
        mSampleRate: 0.0,
        mFormatID: 0,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 0,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 0,
        mBitsPerChannel: 0,
        mReserved: 0,
    };
}

/// Interleaved 32-bit floats.
fn floats(rate: u32, channels: u32) -> AudioStreamBasicDescription {
    let frame = bytes_of(1, channels);
    AudioStreamBasicDescription {
        mSampleRate: f64::from(rate),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: frame,
        mFramesPerPacket: 1,
        mBytesPerFrame: frame,
        mChannelsPerFrame: channels,
        mBitsPerChannel: SAMPLE_BYTES * 8,
        mReserved: 0,
    }
}

fn described(format: AudioStreamBasicDescription) -> Described {
    let has = |flag| format.mFormatFlags & flag != 0;
    Described {
        rate: format.mSampleRate,
        channels: format.mChannelsPerFrame,
        floats: format.mFormatID == kAudioFormatLinearPCM
            && format.mBitsPerChannel == SAMPLE_BYTES * 8
            && has(kAudioFormatFlagIsFloat)
            && has(kAudioFormatFlagIsPacked)
            && !has(kAudioFormatFlagIsBigEndian),
        interleaved: !has(kAudioFormatFlagIsNonInterleaved),
    }
}

impl VoiceProcessingUnit {
    /// Sets a property. `T` has to be the type the header names for it.
    fn set<T>(
        &self,
        (what, id): (&str, AudioUnitPropertyID),
        (scope, bus): (AudioUnitScope, AudioUnitElement),
        value: &T,
    ) -> Result<(), DeviceError> {
        // SAFETY: the unit is alive, and the value is as long as is named
        // and copied by the call. A size that does not fit is refused.
        let status = unsafe {
            AudioUnitSetProperty(
                self.unit,
                id,
                scope,
                bus,
                ptr::from_ref(value).cast(),
                size_of::<T>() as u32,
            )
        };
        checked(what, status)
    }

    fn get<T: Plain>(
        &self,
        (what, id): (&str, AudioUnitPropertyID),
        (scope, bus): (AudioUnitScope, AudioUnitElement),
    ) -> Result<T, DeviceError> {
        let mut value = T::NONE;
        let mut size = size_of::<T>() as u32;
        // SAFETY: the unit is alive, and it writes at most `size` bytes to a
        // live value of that size, for which any bytes are a value (`Plain`).
        let status = unsafe {
            AudioUnitGetProperty(
                self.unit,
                id,
                scope,
                bus,
                NonNull::from(&mut value).cast(),
                NonNull::from(&mut size),
            )
        };
        checked(what, status).map(|()| value)
    }

    fn set_callback(
        &self,
        property: (&str, AudioUnitPropertyID),
        at: (AudioUnitScope, AudioUnitElement),
        callback: AURenderCallback,
    ) -> Result<(), DeviceError> {
        let callback = AURenderCallbackStruct {
            inputProc: callback,
            inputProcRefCon: ptr::from_ref(self.lanes).cast_mut().cast::<c_void>(),
        };
        self.set(property, at, &callback)
    }

    /// Asks for the input, the formats and the callbacks, and initialises the
    /// unit with them.
    fn configure(&self, input: bool) -> Result<(), DeviceError> {
        // Output is on by default, input is not. Without it the system is
        // not asked for the microphone.
        self.set(
            ("the input", kAudioOutputUnitProperty_EnableIO),
            (kAudioUnitScope_Input, INPUT_BUS),
            &u32::from(input),
        )?;
        self.set(
            (
                "the frames of a callback",
                kAudioUnitProperty_MaximumFramesPerSlice,
            ),
            (kAudioUnitScope_Global, OUTPUT_BUS),
            &MOST_FRAMES,
        )?;
        let rate = needed(self.hardware_rate())?;
        let format = ("the format", kAudioUnitProperty_StreamFormat);
        self.set_callback(
            (
                "the callback of the speakers",
                kAudioUnitProperty_SetRenderCallback,
            ),
            (kAudioUnitScope_Input, OUTPUT_BUS),
            Some(play),
        )?;
        if input {
            self.set(
                format,
                (kAudioUnitScope_Output, INPUT_BUS),
                &floats(rate, CAPTURE_CHANNELS),
            )?;
            self.set_callback(
                (
                    "the callback of the microphone",
                    kAudioOutputUnitProperty_SetInputCallback,
                ),
                (kAudioUnitScope_Global, OUTPUT_BUS),
                Some(hear),
            )?;
        }
        agree_on_channels(
            |channels| {
                self.set(
                    format,
                    (kAudioUnitScope_Input, OUTPUT_BUS),
                    &floats(rate, channels),
                )
            },
            || {
                // SAFETY: the unit is alive.
                let status = unsafe { AudioUnitInitialize(self.unit) };
                checked("setting up the voice-processing unit", status)
            },
        )
    }

    const fn door(&self, direction: Direction) -> &Door {
        match direction {
            Direction::Capture => &self.lanes.capture.door,
            Direction::Playback => &self.lanes.playback.door,
        }
    }

    /// The format on the client's side of a bus.
    fn format(
        &self,
        scope: AudioUnitScope,
        bus: AudioUnitElement,
    ) -> Result<AudioStreamBasicDescription, DeviceError> {
        self.get(
            ("the format", kAudioUnitProperty_StreamFormat),
            (scope, bus),
        )
    }

    fn uninitialize(&mut self) {
        if self.initialized {
            // SAFETY: the unit is alive. A refusal leaves a unit that refuses
            // what is asked next, which is told there.
            let _ = unsafe { AudioUnitUninitialize(self.unit) };
            self.initialized = false;
        }
    }
}

impl VoiceUnit for VoiceProcessingUnit {
    fn set_up(&mut self, input: bool) -> Result<UnitFormat, DeviceError> {
        // Formats cannot be changed before that (`AUComponent.h`).
        self.uninitialize();
        self.configure(input)?;
        self.initialized = true;
        let playback = described(self.format(kAudioUnitScope_Input, OUTPUT_BUS)?).read()?;
        let capture = if input {
            let format = self.format(kAudioUnitScope_Output, INPUT_BUS)?;
            Some(described(format).read()?)
        } else {
            None
        };
        Ok(UnitFormat {
            // Read last: setting the unit up may move the hardware.
            hardware_rate: self.hardware_rate().unwrap_or(playback.rate),
            capture,
            playback,
            period_frames: period_frames(av_session::io_buffer_seconds(), playback.rate),
        })
    }

    fn connect_capture(&mut self, end: CaptureEnd) -> Result<(), Stuck> {
        // SAFETY: the unit is on the thread that made it.
        unsafe { self.lanes.capture.replace(Some((end, self.unit))) }
    }

    fn connect_playback(&mut self, end: PlaybackEnd) -> Result<(), Stuck> {
        // SAFETY: the unit is on the thread that made it.
        unsafe { self.lanes.playback.replace(Some(end)) }
    }

    fn disconnect(&mut self, direction: Direction) -> Result<(), Stuck> {
        // SAFETY: the unit is on the thread that made it.
        unsafe {
            match direction {
                Direction::Capture => self.lanes.capture.replace(None),
                Direction::Playback => self.lanes.playback.replace(None),
            }
        }
    }

    fn let_in(&mut self, direction: Direction) {
        self.door(direction).open();
    }

    fn keep_out(&mut self, direction: Direction) -> Result<(), Stuck> {
        self.door(direction).shut()
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        // SAFETY: the unit is alive.
        let status = unsafe { AudioOutputUnitStart(self.unit) };
        checked("starting the voice-processing unit", status)
    }

    fn stop(&mut self) {
        // SAFETY: the unit is alive. One that stopped by itself may refuse.
        let _ = unsafe { AudioOutputUnitStop(self.unit) };
    }

    fn says_it_runs(&self) -> Option<bool> {
        let property = ("running", kAudioOutputUnitProperty_IsRunning);
        let runs = self.get::<u32>(property, (kAudioUnitScope_Global, OUTPUT_BUS));
        runs.ok().map(|runs| runs != 0)
    }

    fn hardware_rate(&self) -> Option<u32> {
        let format = self.format(kAudioUnitScope_Output, OUTPUT_BUS).ok();
        format
            .and_then(|format| whole_rate(format.mSampleRate))
            .or_else(|| whole_rate(av_session::sample_rate()))
    }

    fn give_up(self, count: u32) {
        tracing::error!(
            count,
            "a callback of the voice-processing unit hangs, and the unit is left behind"
        );
        // Whatever else the unit still calls finds nobody.
        let _ = self.lanes.shut();
        // It would wait for the callback: neither stopped nor disposed.
        core::mem::forget(self);
    }
}

impl Drop for VoiceProcessingUnit {
    fn drop(&mut self) {
        let captures = self.disconnect(Direction::Capture);
        let plays = self.disconnect(Direction::Playback);
        if captures.and(plays).is_err() {
            // As in `give_up`. The owner found this out before.
            return;
        }
        self.stop();
        self.uninitialize();
        // SAFETY: the unit is alive, and nothing uses it after this. One the
        // media services left behind refuses, and is gone all the same.
        let _ = unsafe { AudioComponentInstanceDispose(self.unit) };
    }
}

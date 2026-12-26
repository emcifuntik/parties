//! A phone that is only a note of what was done to it, for the tests: its
//! unit and its session. The callbacks of the unit move samples as those of
//! the real one do.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use super::door::Stuck;
use super::events::{Event, SharedLog};
use super::format::{StreamFormat, UnitFormat, needed};
use super::ports::{NamedPort, Port, Ports};
use super::seam::{CaptureEnd, PlaybackEnd, UnitMaker, VoiceUnit};
use super::session::SystemSession;
use crate::device::call::MicrophoneAccess;
use crate::device::{DeviceError, Direction, callback};

/// The frames of a period.
pub(super) const FRAMES: usize = 4;

/// The phone, and the one unit it lets the client have.
#[derive(Default)]
pub(super) struct World {
    pub(super) done: Vec<&'static str>,
    pub(super) units: usize,
    pub(super) losses: u64,
    /// Where the notifications are written, when there is a session.
    pub(super) log: SharedLog,
    pub(super) rate: u32,
    /// Another rate as long as the input is on.
    pub(super) rate_with_input: Option<u32>,
    pub(super) refuses_input: Option<DeviceError>,
    /// The unit is set up with its input, and does not start with it.
    pub(super) refuses_to_hear: Option<DeviceError>,
    pub(super) refuses_everything: bool,
    pub(super) refuses_to_start: bool,
    pub(super) stops_by_itself: bool,
    /// It runs, says so, and calls nobody.
    pub(super) silent: bool,
    /// The callback of this direction does not come out any more.
    pub(super) hangs: Option<Direction>,
    /// How many units were left behind, as they were told.
    pub(super) left_behind: u32,
    /// The next start is refused, because an interruption begins.
    pub(super) interrupts_on_start: bool,
    /// Whether the unit only starts with an active session.
    pub(super) needs_session: bool,
    pub(super) input: bool,
    pub(super) runs: bool,
    pub(super) capture: Option<(CaptureEnd, bool)>,
    pub(super) playback: Option<(PlaybackEnd, bool)>,
    pub(super) access: Option<MicrophoneAccess>,
    /// Who has the sound, when the session cannot.
    pub(super) held: Option<DeviceError>,
    pub(super) active: bool,
    /// How often it was said what is wished of the hardware.
    pub(super) wishes: u32,
    /// What is connected, and hears.
    pub(super) headset: Option<NamedPort>,
    /// The headset is unplugged while the ports are read next.
    pub(super) unplugs_while_read: bool,
    pub(super) preferred: Option<NamedPort>,
    pub(super) on_speaker: bool,
    pub(super) default_to_speaker: bool,
}

impl World {
    /// What stops, sets up or disposes a unit waits for its callbacks.
    fn waits_for_the_callbacks(&self) {
        if !std::thread::panicking() {
            assert_eq!(self.hangs, None, "this would never return");
        }
    }

    /// Whether the callback of a direction does its work, if it has an end.
    fn let_through(&mut self, direction: Direction, passes: bool) {
        match direction {
            Direction::Capture => self.capture.iter_mut().for_each(|end| end.1 = passes),
            Direction::Playback => self.playback.iter_mut().for_each(|end| end.1 = passes),
        }
    }
}

#[derive(Clone)]
pub(super) struct Phone(Arc<Mutex<World>>);

pub(super) struct Unit(Phone);

pub(super) fn refused() -> DeviceError {
    DeviceError::Backend("the unit refuses".to_owned())
}

impl Phone {
    pub(super) fn new() -> Self {
        Self(Arc::new(Mutex::new(World {
            rate: 48_000,
            ..World::default()
        })))
    }

    pub(super) fn world(&self) -> MutexGuard<'_, World> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What was done since this was asked last.
    pub(super) fn done(&self) -> Vec<&'static str> {
        core::mem::take(&mut self.world().done)
    }

    /// One period of the device: what is played. Without a unit that runs
    /// no callback comes.
    pub(super) fn period(&self) -> Option<Vec<f32>> {
        let mut world = self.world();
        if !world.runs || world.stops_by_itself || world.silent {
            return None;
        }
        if world.input
            && let Some((end, true)) = &mut world.capture
        {
            callback::capture(&[0.25; FRAMES], 1, &mut end.sink, &end.health, |s| s);
        }
        let mut output = vec![0.0; FRAMES];
        if let Some((end, true)) = &mut world.playback {
            callback::playback(&mut output, 1, &mut end.source, &end.health, |s| s);
        }
        Some(output)
    }
}

impl UnitMaker for Phone {
    type Unit = Unit;

    fn make(&self) -> Result<Unit, DeviceError> {
        let mut world = self.world();
        if world.refuses_everything {
            return Err(refused());
        }
        assert_eq!(world.units, 0, "one unit at a time");
        world.units = 1;
        world.done.push("make");
        drop(world);
        Ok(Unit(self.clone()))
    }

    fn losses(&self) -> u64 {
        let world = self.world();
        world.losses + world.log.lock().losses()
    }

    fn resets(&self) -> u64 {
        self.world().log.lock().resets()
    }
}

impl VoiceUnit for Unit {
    fn set_up(&mut self, input: bool) -> Result<UnitFormat, DeviceError> {
        let mut world = self.0.world();
        assert!(!world.runs, "a unit that runs cannot be set up");
        world.waits_for_the_callbacks();
        world.input = input;
        world.done.push(if input { "hears" } else { "deaf" });
        if world.refuses_everything {
            return Err(refused());
        }
        if input && let Some(error) = &world.refuses_input {
            return Err(error.clone());
        }
        needed(Some(world.rate).filter(|&rate| rate > 0))?;
        let rate = match world.rate_with_input {
            Some(rate) if input => rate,
            _ => world.rate,
        };
        Ok(UnitFormat {
            hardware_rate: world.rate,
            capture: input.then_some(StreamFormat { rate, channels: 1 }),
            playback: StreamFormat { rate, channels: 2 },
            period_frames: Some(FRAMES as u32),
        })
    }

    fn connect_capture(&mut self, end: CaptureEnd) -> Result<(), Stuck> {
        self.disconnect(Direction::Capture)?;
        self.0.world().capture = Some((end, false));
        Ok(())
    }

    fn connect_playback(&mut self, end: PlaybackEnd) -> Result<(), Stuck> {
        self.disconnect(Direction::Playback)?;
        self.0.world().playback = Some((end, false));
        Ok(())
    }

    fn disconnect(&mut self, direction: Direction) -> Result<(), Stuck> {
        self.keep_out(direction)?;
        let mut world = self.0.world();
        match direction {
            Direction::Capture => world.capture = None,
            Direction::Playback => world.playback = None,
        }
        Ok(())
    }

    fn let_in(&mut self, direction: Direction) {
        self.0.world().let_through(direction, true);
    }

    fn keep_out(&mut self, direction: Direction) -> Result<(), Stuck> {
        let mut world = self.0.world();
        if world.hangs == Some(direction) {
            return Err(Stuck);
        }
        world.let_through(direction, false);
        Ok(())
    }

    fn start(&mut self) -> Result<(), DeviceError> {
        let mut world = self.0.world();
        if core::mem::take(&mut world.interrupts_on_start) {
            let now = Instant::now();
            world.log.lock().note(Event::InterruptionBegan, now);
            world.active = false;
        }
        if world.refuses_to_start || (world.needs_session && !world.active) {
            return Err(refused());
        }
        if world.input
            && let Some(error) = &world.refuses_to_hear
        {
            return Err(error.clone());
        }
        world.runs = true;
        world.done.push("start");
        Ok(())
    }

    fn stop(&mut self) {
        let mut world = self.0.world();
        world.waits_for_the_callbacks();
        world.runs = false;
        world.done.push("stop");
    }

    fn says_it_runs(&self) -> Option<bool> {
        let world = self.0.world();
        Some(world.runs && !world.stops_by_itself)
    }

    fn hardware_rate(&self) -> Option<u32> {
        Some(self.0.world().rate).filter(|&rate| rate > 0)
    }

    fn give_up(self, count: u32) {
        let mut world = self.0.world();
        // The next unit has nothing of this one.
        let ends = (world.capture.take(), world.playback.take());
        world.hangs = None;
        world.units -= 1;
        world.runs = false;
        world.left_behind = count;
        world.done.push("left behind");
        drop(world);
        core::mem::forget((self, ends));
    }
}

impl Drop for Unit {
    fn drop(&mut self) {
        let mut world = self.0.world();
        world.waits_for_the_callbacks();
        world.units -= 1;
        world.runs = false;
        world.done.push("gone");
    }
}

fn own(port: Port) -> NamedPort {
    NamedPort {
        port,
        name: "Phone".to_owned(),
    }
}

impl SystemSession for Phone {
    fn microphone(&self) -> MicrophoneAccess {
        let mut world = self.world();
        world.done.push("ask");
        world.access.unwrap_or(MicrophoneAccess::Granted)
    }

    fn set_category(&self, default_to_speaker: bool) -> Result<(), DeviceError> {
        let mut world = self.world();
        world.done.push("category");
        world.default_to_speaker = default_to_speaker;
        Ok(())
    }

    fn wish(&self) {
        self.world().wishes += 1;
    }

    fn activate(&self) -> Result<(), DeviceError> {
        let mut world = self.world();
        world.done.push("activate");
        match &world.held {
            Some(error) => Err(error.clone()),
            None => {
                world.active = true;
                Ok(())
            }
        }
    }

    fn deactivate(&self) {
        let mut world = self.world();
        assert!(!world.runs, "the unit stops before the session");
        world.active = false;
        world.done.push("deactivate");
    }

    fn prefer_input(&self, input: Option<&NamedPort>) -> Result<(), DeviceError> {
        self.world().preferred = input.cloned();
        Ok(())
    }

    fn override_to_speaker(&self, on: bool) -> Result<(), DeviceError> {
        self.world().on_speaker = on;
        Ok(())
    }

    fn ports(&self) -> Ports {
        let mut world = self.world();
        let mut inputs = vec![own(Port::BuiltInMic)];
        let with_microphone = |headset: &NamedPort| headset.port != Port::Headphones;
        inputs.extend(world.headset.clone().filter(with_microphone));
        let wants_own = world.preferred == Some(own(Port::BuiltInMic));
        let output = match &world.headset {
            _ if world.on_speaker => own(Port::BuiltInSpeaker),
            Some(headset) if !wants_own => headset.clone(),
            _ if world.default_to_speaker => own(Port::BuiltInSpeaker),
            _ => own(Port::BuiltInReceiver),
        };
        if core::mem::take(&mut world.unplugs_while_read) {
            world.headset = None;
            world.log.lock().note(Event::DeviceGone, Instant::now());
        }
        Ports {
            inputs,
            outputs: vec![output],
            headphones: None,
        }
    }
}

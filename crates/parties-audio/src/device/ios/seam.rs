//! What a voice-processing unit is to the two streams that share it
//! ([`super::shared`]): the real one is `unit`, and the tests have one that is
//! only a note of what was done to it.

use std::sync::Arc;

use super::door::Stuck;
use super::format::UnitFormat;
use crate::device::{DeviceError, Direction, StreamHealth};
use crate::ring::{SampleConsumer, SampleProducer};

/// What the callback of the microphone works on.
pub(super) struct CaptureEnd {
    pub(super) sink: SampleProducer,
    pub(super) health: Arc<StreamHealth>,
}

/// What the callback of the speakers works on.
pub(super) struct PlaybackEnd {
    pub(super) source: SampleConsumer,
    pub(super) health: Arc<StreamHealth>,
}

/// A voice-processing unit. Dropped, it is stopped and disposed, and no
/// callback has an end any more.
pub(super) trait VoiceUnit {
    /// Sets the unit up, with or without its input. It is stopped.
    fn set_up(&mut self, input: bool) -> Result<UnitFormat, DeviceError>;

    /// Gives the callback of the microphone its end. Nothing passes until
    /// [`VoiceUnit::let_in`].
    fn connect_capture(&mut self, end: CaptureEnd) -> Result<(), Stuck>;

    /// Gives the callback of the speakers its end.
    fn connect_playback(&mut self, end: PlaybackEnd) -> Result<(), Stuck>;

    /// Takes the end of a direction away.
    fn disconnect(&mut self, direction: Direction) -> Result<(), Stuck>;

    /// Lets the callback of a direction do its work.
    fn let_in(&mut self, direction: Direction);

    /// Keeps the callback of a direction out: nothing is heard, or played.
    fn keep_out(&mut self, direction: Direction) -> Result<(), Stuck>;

    /// Starts the unit.
    fn start(&mut self) -> Result<(), DeviceError>;

    /// Stops the unit. No callback is let in.
    fn stop(&mut self);

    /// Whether the unit runs, when it says so.
    fn says_it_runs(&self) -> Option<bool>;

    /// The rate of the hardware now, when there is one.
    fn hardware_rate(&self) -> Option<u32>;

    /// Leaves the unit and all its callbacks touch as they are, for good. It
    /// is the `count`th that was left.
    fn give_up(self, count: u32);
}

/// Makes units.
pub(super) trait UnitMaker {
    type Unit: VoiceUnit;

    fn make(&self) -> Result<Self::Unit, DeviceError>;

    /// How often the system took the sound away. A unit from before is
    /// stopped, or dead.
    fn losses(&self) -> u64;

    /// How often the media services started anew.
    fn resets(&self) -> u64;
}

//! One unit for the two streams of a call: when it is made, set up, started
//! and taken down, and what one stream feels of the other.
//!
//! The unit is made for the first stream and gone with the last. All of this
//! happens on the thread that owns the devices; the callbacks meet it only
//! at the doors of the unit ([`super::door`]).
//!
//! # What the unit forces
//!
//! Its input can only be turned on or off while it is not initialised. So a
//! microphone that opens or closes while the speakers play stops the unit
//! for as long as setting it up takes: the listener hears a gap, and the
//! callbacks and the ring of the speakers go on where they were. Their health
//! stays good, unless the unit came back with another rate or not at all.
//! Then the speakers are [`StreamStatus::Invalidated`], and their owner opens
//! them again. If the unit does not work with its input on, it goes back to
//! playing without, and the microphone is what fails.
//!
//! The input is on only while a microphone is open: a client that listens
//! must not make the system ask for one, nor show that it hears.
//!
//! # What breaks
//!
//! [`SharedUnit::look`] is called with every poll of the devices, and finds
//! what no callback tells: an interruption that is over already, media
//! services that started anew, hardware that runs at another rate, a unit
//! that stopped by itself, and one that calls nobody whatever it says
//! ([`LONGEST_SILENCE`]). It then breaks the streams and drops the unit. A
//! stream that is broken, whoever broke it, is no longer part of the unit:
//! what its owner still does with it does nothing.
//!
//! # A unit that hangs
//!
//! The callbacks are kept out before the unit is stopped, set up again or
//! disposed, because each of these may wait for them. One that does not come
//! out ([`Stuck`]) hangs in the system, and so might this thread. Such a unit
//! is left as it is, with all its callbacks touch, for as long as the program
//! runs; its streams are broken, and the next one makes a new unit.
//!
//! # What is tried again
//!
//! The owner of the devices tries once a second what may pass. How that is
//! kept from harming what works, and how many units may hang or stand still,
//! is in [`super::patience`].

use core::time::Duration;
use std::sync::Arc;
use std::time::Instant;

use super::door::Stuck;
use super::format::{StreamFormat, UnitFormat, needed};
use super::patience::{LeftBehind, Patience, Stillness, Surroundings};
use super::seam::{CaptureEnd, PlaybackEnd, UnitMaker, VoiceUnit};
use crate::device::{DeviceError, Direction, StreamHealth, StreamStatus, ring_capacity};
use crate::ring::{SampleConsumer, SampleProducer, sample_ring};

/// How long a unit that is started may call nobody. A period of the device
/// is far shorter, and a unit that is just starting is not that slow.
pub(super) const LONGEST_SILENCE: Duration = Duration::from_secs(3);

/// A stream as the unit knows it. Its health is also what tells it from
/// another stream of the direction.
struct Side {
    health: Arc<StreamHealth>,
    started: bool,
}

struct Made<U> {
    unit: U,
    /// [`UnitMaker::losses`] when it was made.
    losses: u64,
    format: UnitFormat,
    input: bool,
    runs: bool,
    /// The callbacks of the streams when they were last looked at.
    callbacks: u64,
    /// Since when a unit that runs was seen to call nobody.
    silent_since: Option<Instant>,
    /// When it was seen to call for the first time.
    calls_since: Option<Instant>,
}

impl<U: VoiceUnit> Made<U> {
    fn start(&mut self) -> Result<(), DeviceError> {
        if !self.runs {
            self.unit.start()?;
            self.runs = true;
            self.silent_since = None;
        }
        Ok(())
    }

    fn stop(&mut self) {
        if self.runs {
            self.unit.stop();
            self.runs = false;
        }
    }
}

/// The unit and its streams.
pub(super) struct SharedUnit<M: UnitMaker> {
    maker: M,
    made: Option<Made<M::Unit>>,
    capture: Option<Side>,
    playback: Option<Side>,
    /// The last change of the hardware's rate that broke the streams.
    rate_change: Option<(u32, u32)>,
    /// The refusals of the microphone while the speakers ran.
    input: Patience,
    /// The try of the microphone that disturbs the speakers right now.
    disturbs: Option<(Instant, Surroundings)>,
    still: Stillness,
    left: LeftBehind,
}

const BOTH: [Direction; 2] = [Direction::Capture, Direction::Playback];

/// The unit went away under a stream. The next try makes another.
const GONE: DeviceError = DeviceError::Interrupted;

fn too_many_hang() -> DeviceError {
    DeviceError::Backend("its units hang, and no other is made until it starts anew".to_owned())
}

impl<M: UnitMaker> SharedUnit<M> {
    /// No unit yet.
    pub(super) fn new(maker: M) -> Self {
        Self {
            maker,
            made: None,
            capture: None,
            playback: None,
            rate_change: None,
            input: Patience::default(),
            disturbs: None,
            still: Stillness::default(),
            left: LeftBehind::default(),
        }
    }

    const fn side(&mut self, direction: Direction) -> &mut Option<Side> {
        match direction {
            Direction::Capture => &mut self.capture,
            Direction::Playback => &mut self.playback,
        }
    }

    fn any_started(&self) -> bool {
        [&self.capture, &self.playback]
            .into_iter()
            .flatten()
            .any(|side| side.started)
    }

    /// The stream with this health, while it is part of the unit.
    fn own_side(&mut self, direction: Direction, health: &Arc<StreamHealth>) -> Option<&mut Side> {
        self.side(direction)
            .as_mut()
            .filter(|side| Arc::ptr_eq(&side.health, health))
    }

    /// Whether something is heard, or would be if somebody spoke.
    pub(super) fn speakers_run(&self) -> bool {
        self.made.as_ref().is_some_and(|made| made.runs)
            && self.playback.as_ref().is_some_and(|side| side.started)
    }

    /// Whether so many units hang that no other is made.
    pub(super) fn is_worn_out(&mut self) -> bool {
        self.left.are_too_many(self.maker.resets())
    }

    /// Opens the microphone: its samples and their format. It is not
    /// started. While the speakers run it answers with the refusal that
    /// stands ([`Patience`]).
    pub(super) fn open_capture(
        &mut self,
        health: Arc<StreamHealth>,
        now: Instant,
        around: &Surroundings,
    ) -> Result<(SampleConsumer, StreamFormat), DeviceError> {
        self.make_room(Direction::Capture, now, around.changes)?;
        self.disturbs = None;
        if self.speakers_run() {
            if let Some(refusal) = self.input.answer(now, around) {
                return Err(refusal);
            }
            // Without a rate the unit would not come back at all.
            needed(self.made.as_ref().and_then(|m| m.unit.hardware_rate()))?;
            self.disturbs = Some((now, around.clone()));
        }
        let opened = self.connect_microphone(health);
        if let Err(error) = &opened {
            self.microphone_failed(error);
        }
        opened
    }

    /// The microphone was refused, and is not tried again too soon if that
    /// disturbed the speakers. What does not pass, its owner does not try
    /// again by itself.
    fn microphone_failed(&mut self, error: &DeviceError) {
        if let Some((now, around)) = self.disturbs.take()
            && error.may_pass()
        {
            self.input.refused(error.clone(), now, around);
        }
    }

    /// What was in the way of the microphone is another thing now.
    pub(super) fn forget_the_refusal(&mut self) {
        self.input.forget();
    }

    fn connect_microphone(
        &mut self,
        health: Arc<StreamHealth>,
    ) -> Result<(SampleConsumer, StreamFormat), DeviceError> {
        let format = self.unit_with(true)?.capture.ok_or(GONE)?;
        let (sink, samples) = sample_ring(ring_capacity(format.rate, 1));
        let end = CaptureEnd {
            sink,
            health: Arc::clone(&health),
        };
        self.join(Direction::Capture, health, |unit| unit.connect_capture(end))?;
        Ok((samples, format))
    }

    /// Opens the speakers: where to write, and the format of the unit. They
    /// are not started.
    pub(super) fn open_playback(
        &mut self,
        health: Arc<StreamHealth>,
        now: Instant,
        around: &Surroundings,
    ) -> Result<(SampleProducer, UnitFormat), DeviceError> {
        self.make_room(Direction::Playback, now, around.changes)?;
        let format = self.unit_with(self.capture.is_some())?;
        let (samples, source) = sample_ring(ring_capacity(format.playback.rate, 2));
        let end = PlaybackEnd {
            source,
            health: Arc::clone(&health),
        };
        self.join(Direction::Playback, health, |unit| {
            unit.connect_playback(end)
        })?;
        Ok((samples, format))
    }

    fn join(
        &mut self,
        direction: Direction,
        health: Arc<StreamHealth>,
        connect: impl FnOnce(&mut M::Unit) -> Result<(), Stuck>,
    ) -> Result<(), DeviceError> {
        self.unless_stuck(connect)?;
        *self.side(direction) = Some(Side {
            health,
            started: false,
        });
        Ok(())
    }

    /// Does something with the unit that waits for its callbacks, and gives
    /// the unit up when one hangs.
    fn unless_stuck(
        &mut self,
        work: impl FnOnce(&mut M::Unit) -> Result<(), Stuck>,
    ) -> Result<(), DeviceError> {
        let made = self.made.as_mut().ok_or(GONE)?;
        work(&mut made.unit).map_err(|Stuck| {
            self.give_up();
            GONE
        })
    }

    /// Leaves the unit to the callback that hangs in it, and breaks its
    /// streams.
    fn give_up(&mut self) {
        if let Some(made) = self.made.take() {
            let count = self.left.add(self.maker.resets());
            made.unit.give_up(count);
        }
        let sides = [self.capture.take(), self.playback.take()];
        for side in sides.into_iter().flatten() {
            side.health.set_status(StreamStatus::Invalidated);
        }
    }

    /// Lets go of what is broken, and fails when the direction has a stream
    /// that is not, or when the next unit has to wait.
    fn make_room(
        &mut self,
        direction: Direction,
        now: Instant,
        changes: u64,
    ) -> Result<(), DeviceError> {
        self.let_go_of_the_broken();
        if self.side(direction).is_some() {
            return Err(DeviceError::Backend(format!(
                "the {direction:?} stream is open already"
            )));
        }
        self.ready(now, changes)
    }

    /// Fails when there is no unit and it is too soon for one: too many of
    /// them hang, or stood still. `changes` are those of [`Surroundings`].
    pub(super) fn ready(&mut self, now: Instant, changes: u64) -> Result<(), DeviceError> {
        if self.made.is_some() {
            return Ok(());
        }
        if self.is_worn_out() {
            return Err(too_many_hang());
        }
        self.still.answer(now, changes).map_or(Ok(()), Err)
    }

    /// The unit with its input on or off: a new one, the one that is there,
    /// or that one set up again.
    fn unit_with(&mut self, input: bool) -> Result<UnitFormat, DeviceError> {
        match &self.made {
            Some(made) if made.input == input => Ok(made.format),
            Some(_) => self.change_input(input),
            None => {
                let losses = self.maker.losses();
                let mut unit = self.maker.make()?;
                let format = unit.set_up(input)?;
                self.made = Some(Made {
                    unit,
                    losses,
                    format,
                    input,
                    runs: false,
                    callbacks: 0,
                    silent_since: None,
                    calls_since: None,
                });
                Ok(format)
            }
        }
    }

    /// Turns the input on or off, and the unit back to what it was when that
    /// fails.
    fn change_input(&mut self, input: bool) -> Result<UnitFormat, DeviceError> {
        let changed = self.set_up_again(input);
        if changed.is_err() && self.set_up_again(!input).is_err() {
            self.break_all();
        }
        if changed.is_err() {
            self.drop_the_unused();
        }
        changed
    }

    /// Stops the unit, sets it up, and starts it again for the streams that
    /// were running. One whose rate is another now is broken.
    fn set_up_again(&mut self, input: bool) -> Result<UnitFormat, DeviceError> {
        for direction in BOTH {
            self.unless_stuck(|unit| unit.keep_out(direction))?;
        }
        let made = self.made.as_mut().ok_or(GONE)?;
        made.stop();
        // True whatever comes of it: nothing is taken for granted of a unit
        // that failed half way.
        made.input = input;
        let format = made.unit.set_up(input)?;
        let before = core::mem::replace(&mut made.format, format);
        if format.playback != before.playback {
            self.break_side(Direction::Playback);
        }
        if format.capture != before.capture {
            self.break_side(Direction::Capture);
        }
        self.run()?;
        Ok(format)
    }

    /// Lets the streams that are started do their work, and starts the unit
    /// for them.
    fn run(&mut self) -> Result<(), DeviceError> {
        for direction in BOTH {
            let started = self.side(direction).as_ref().is_some_and(|s| s.started);
            if started && let Some(made) = &mut self.made {
                made.unit.let_in(direction);
            }
        }
        if self.any_started() {
            self.made.as_mut().ok_or(GONE)?.start()?;
        }
        Ok(())
    }

    /// Starts a stream, and the unit with the first.
    pub(super) fn start(
        &mut self,
        direction: Direction,
        health: &Arc<StreamHealth>,
    ) -> Result<(), DeviceError> {
        self.let_go_of_the_broken();
        let input = self.capture.is_some();
        if self.made.as_ref().is_some_and(|made| made.input != input) {
            // The microphone closed while nothing ran.
            self.change_input(input)?;
        }
        let Some(side) = self.own_side(direction, health) else {
            // It broke since it was opened. Its owner opens it again.
            health.set_status(StreamStatus::Invalidated);
            self.drop_the_unused();
            return Ok(());
        };
        side.started = true;
        let runs = self.run();
        match &runs {
            Ok(()) if direction == Direction::Capture => {
                self.disturbs = None;
                self.input.forget();
            }
            Ok(()) => {}
            Err(error) => {
                if direction == Direction::Capture {
                    self.microphone_failed(error);
                }
                self.stop(direction, health);
            }
        }
        runs
    }

    /// Stops a stream, and the unit with the last.
    pub(super) fn stop(&mut self, direction: Direction, health: &Arc<StreamHealth>) {
        let Some(side) = self.own_side(direction, health) else {
            return;
        };
        side.started = false;
        let kept_out = self.unless_stuck(|unit| unit.keep_out(direction));
        if kept_out.is_ok() {
            self.settle();
        }
    }

    /// Closes a stream, and takes the unit down with the last.
    pub(super) fn close(&mut self, direction: Direction, health: &Arc<StreamHealth>) {
        if self.own_side(direction, health).is_some() {
            self.take_out(direction);
            self.settle();
        }
    }

    /// Takes a stream out of the unit.
    fn take_out(&mut self, direction: Direction) -> Option<Side> {
        let side = self.side(direction).take()?;
        // A unit that hangs is given up, and the stream leaves it all the
        // same.
        let _ = self.unless_stuck(|unit| unit.disconnect(direction));
        Some(side)
    }

    /// Takes a stream out and tells its owner to open it again.
    fn break_side(&mut self, direction: Direction) {
        if let Some(side) = self.take_out(direction) {
            side.health.set_status(StreamStatus::Invalidated);
        }
    }

    /// Breaks the streams there are, and drops the unit.
    fn break_all(&mut self) {
        self.break_side(Direction::Capture);
        self.break_side(Direction::Playback);
        self.settle();
    }

    /// Breaks the speakers: the sound of the call went somewhere else.
    pub(super) fn break_playback(&mut self) {
        self.break_side(Direction::Playback);
        self.settle();
    }

    /// Lets go of the streams that broke, and of a unit from before the
    /// system took the sound away.
    fn let_go_of_the_broken(&mut self) {
        let losses = self.maker.losses();
        if self.made.as_ref().is_some_and(|made| made.losses != losses) {
            self.break_all();
            return;
        }
        let mut broken = false;
        for direction in BOTH {
            if let Some(side) = self.side(direction)
                && side.health.status() != StreamStatus::Ok
            {
                self.take_out(direction);
                broken = true;
            }
        }
        if broken {
            self.settle();
        }
    }

    /// Brings the unit to what the streams that are left need: it is gone
    /// without one, stopped when none is started, and hears nothing without
    /// a microphone.
    fn settle(&mut self) {
        self.drop_the_unused();
        let hears_for_nobody = self.capture.is_none();
        let started = self.any_started();
        let Some(made) = &mut self.made else { return };
        if !started {
            made.stop();
        } else if made.input && hears_for_nobody {
            if self.set_up_again(false).is_err() {
                // Not back to a unit that listens.
                self.break_all();
            }
            // The speakers may have broken with their rate.
            self.drop_the_unused();
        }
    }

    /// Takes the unit down when it has no stream.
    fn drop_the_unused(&mut self) {
        if self.capture.is_none()
            && self.playback.is_none()
            && let Some(mut made) = self.made.take()
        {
            made.stop();
        }
    }

    /// Looks for what broke without telling. See the module documentation.
    /// `changes` are those of [`Surroundings`].
    pub(super) fn look(&mut self, now: Instant, changes: u64) {
        self.let_go_of_the_broken();
        let callbacks = [&self.capture, &self.playback]
            .into_iter()
            .flatten()
            .map(|side| side.health.callbacks())
            .sum();
        let Some(made) = &mut self.made else { return };
        let before = made.format.hardware_rate;
        if let Some(rate) = made.unit.hardware_rate()
            && rate != before
        {
            // A rate that follows from opening the streams would break them
            // for ever: the same change a second time is left to the unit,
            // which converts.
            if self.rate_change == Some((before, rate)) {
                made.format.hardware_rate = rate;
            } else {
                self.rate_change = Some((before, rate));
                self.break_all();
                return;
            }
        }
        if core::mem::replace(&mut made.callbacks, callbacks) != callbacks || !made.runs {
            made.silent_since = None;
            if made.runs {
                let since = *made.calls_since.get_or_insert(now);
                self.still.worked(now.saturating_duration_since(since));
            }
            return;
        }
        let since = *made.silent_since.get_or_insert(now);
        let too_long = now.saturating_duration_since(since) >= LONGEST_SILENCE;
        if too_long || made.unit.says_it_runs() == Some(false) {
            self.break_all();
            self.still.stood_still(now, changes);
        }
    }
}

#[cfg(test)]
mod tests;

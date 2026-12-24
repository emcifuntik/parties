//! Noise suppression: DeepFilterNet3, its verdict on speech, and what happens
//! while the network is not there.
//!
//! The suppressor takes one 10 ms block of 48 kHz mono and gives back the one
//! of [`DELAY`] samples ago, cleaned, and whether somebody speaks in it. The
//! gate and the automatic gain go by that verdict ([`judge`]): a key is as
//! loud as a word, but no voice.
//!
//! # Without the network
//!
//! The network is built and tried on a thread of its own
//! ([`Denoiser::load`]), about 0.2 s; a computer may be too slow for it; it
//! may fail. In all of these the microphone passes as it is, **as late as with
//! the network**, so that nothing is missing and nothing is heard twice when
//! one takes over from the other; the two are faded into each other within a
//! block. There is no verdict then: the gate and the gain judge by level.
//!
//! - **Too slow.** A network that does not keep up in its trial never reaches
//!   the audio thread. One that [falls behind](pace) there is taken off after
//!   [two blocks](pace::OVERRUNS) longer than a block lasts, which is all the
//!   speakers can run dry by. It is tried again, on the other thread, after
//!   each of [`RESTS`], because what was in its way may be over; after the
//!   last of them no more.
//! - **Broken.** When the network fails or gives back what is no sound, a new
//!   one is built, [`MAX_FAILURES`] times.
//!
//! A network that has worked for [`SETTLED_BLOCKS`] starts both counts over,
//! and so does the switch ([`Denoiser::try_again`]). [`SuppressionState`] says
//! which it is.
//!
//! # The feature `denoise`
//!
//! The network with its runtime is some 36 MB. Without the feature the
//! crate has none: the microphone passes as it is, and the state is
//! [`SuppressionState::Failed`].

pub mod judge;
pub mod pace;
mod workshop;

use std::sync::Arc;
use std::time::Instant;

use self::judge::SpeechJudge;
use self::pace::Pace;
use self::workshop::{Build, Delivery, Order};
use crate::constants::FRAME_SIZE;
#[cfg(feature = "denoise")]
use crate::deep_filter::{DeepFilter, DeepFilterError};

/// How many blocks later a sample leaves than it came.
pub const DELAY_BLOCKS: usize = 3;

/// [`DELAY_BLOCKS`] in samples: 30 ms.
pub const DELAY: usize = FRAME_SIZE * DELAY_BLOCKS;

/// Blocks the network hears before it is heard: 200 ms.
const WARM_UP_BLOCKS: u32 = 20;

/// How long a network that was too slow rests before each further try, in
/// blocks: 30 s, 2 min and 8 min.
pub const RESTS: [u32; 3] = [3_000, 12_000, 48_000];

/// How often a network that broke is built anew.
pub const MAX_FAILURES: u32 = 3;

/// After so many blocks of work, 10 min, what went wrong before is forgotten.
pub const SETTLED_BLOCKS: u32 = 60_000;

/// Whether noise is being suppressed, and if not, why.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum SuppressionState {
    /// It is switched off, or no microphone was heard yet.
    #[default]
    Off,
    /// The network is being built, or hears its first blocks.
    Starting,
    /// It works.
    Working,
    /// The computer is too slow for it: the microphone passes as it is.
    TooSlow,
    /// The network could not be built, or broke: the microphone passes as it
    /// is.
    Failed,
}

impl SuppressionState {
    /// The state with this number (`state as u8`); `Off` for any other.
    #[must_use]
    pub const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Starting,
            2 => Self::Working,
            3 => Self::TooSlow,
            4 => Self::Failed,
            _ => Self::Off,
        }
    }
}

/// What cleans a block: the network, or a stand-in of a test.
trait Cleaner: Send {
    /// Gives back the block of [`DELAY`] ago and its signal-to-noise
    /// ratio in dB, or `None` when it failed.
    fn clean(&mut self, block: &mut [f32; FRAME_SIZE]) -> Option<f32>;
    fn forget_sound(&mut self);
}

#[cfg(feature = "denoise")]
impl Cleaner for DeepFilter {
    fn clean(&mut self, block: &mut [f32; FRAME_SIZE]) -> Option<f32> {
        self.process(block).ok()
    }

    fn forget_sound(&mut self) {
        Self::forget_sound(self);
    }
}

#[cfg(feature = "denoise")]
fn build_network() -> Option<Box<dyn Cleaner>> {
    Some(Box::new(DeepFilter::new().ok()?))
}

#[cfg(not(feature = "denoise"))]
fn build_network() -> Option<Box<dyn Cleaner>> {
    None
}

/// Why there is no network, or was none until just now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reason {
    First,
    TooSlow,
    Broken,
}

enum Stage {
    /// Nobody asked for the network yet.
    Absent,
    /// It is being built and tried on its thread.
    Ordered(Order, Reason),
    /// It runs and is not heard.
    WarmingUp {
        blocks_left: u32,
        reason: Reason,
    },
    Cleaning {
        blocks: u32,
    },
    Resting {
        blocks_left: u32,
    },
    /// It is not tried again until somebody turns the switch.
    GivenUp(Reason),
}

/// The noise suppressor of the capture chain. See the
/// [module documentation](self).
pub struct Denoiser {
    stage: Stage,
    build: Build,
    /// Kept while it rests: it is taken apart on the other thread.
    network: Option<Box<dyn Cleaner>>,
    /// `None`: the network is waited for, however long it takes.
    pace: Option<Pace>,
    /// How often it was too slow, and how often it broke.
    rests: usize,
    failures: u32,
    /// The blocks of the last [`DELAY`], as the microphone gave them.
    held: [[f32; FRAME_SIZE]; DELAY_BLOCKS],
    oldest: usize,
    judge: SpeechJudge,
}

impl core::fmt::Debug for Denoiser {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Denoiser")
            .field("state", &self.state())
            .finish_non_exhaustive()
    }
}

impl Default for Denoiser {
    fn default() -> Self {
        Self::new()
    }
}

impl Denoiser {
    /// A suppressor without its network: [`load`](Self::load) gets it.
    #[must_use]
    pub fn new() -> Self {
        Self::with_build(Arc::new(build_network))
    }

    fn with_build(build: Build) -> Self {
        Self {
            stage: Stage::Absent,
            build,
            network: None,
            pace: Some(Pace::new()),
            rests: 0,
            failures: 0,
            held: [[0.0; FRAME_SIZE]; DELAY_BLOCKS],
            oldest: 0,
            judge: SpeechJudge::new(),
        }
    }

    /// A suppressor whose network is there from the first block and is
    /// waited for, however slow the computer. For tests and tools: it reads
    /// the network on this thread.
    #[cfg(feature = "denoise")]
    pub fn loaded() -> Result<Self, DeepFilterError> {
        Ok(Self {
            stage: Stage::Cleaning { blocks: 0 },
            network: Some(Box::new(DeepFilter::new()?)),
            pace: None,
            ..Self::new()
        })
    }

    /// Has the network built on a thread of its own, once: further calls do
    /// nothing. The first one allocates and starts the thread.
    pub fn load(&mut self) {
        if matches!(self.stage, Stage::Absent) {
            self.order(Reason::First);
        }
    }

    /// Tries once more what was too slow or broke, and counts anew.
    pub fn try_again(&mut self) {
        self.rests = 0;
        self.failures = 0;
        if matches!(self.stage, Stage::Resting { .. } | Stage::GivenUp(_)) {
            self.order(Reason::First);
        }
    }

    fn order(&mut self, reason: Reason) {
        self.stage = Order::place(&self.build, self.network.take())
            .map_or(Stage::GivenUp(Reason::Broken), |order| {
                Stage::Ordered(order, reason)
            });
    }

    /// What it does right now.
    #[must_use]
    pub const fn state(&self) -> SuppressionState {
        match self.stage {
            Stage::Absent => SuppressionState::Off,
            Stage::Cleaning { .. } => SuppressionState::Working,
            Stage::Resting { .. } => SuppressionState::TooSlow,
            Stage::Ordered(_, reason)
            | Stage::WarmingUp { reason, .. }
            | Stage::GivenUp(reason) => match reason {
                Reason::First => SuppressionState::Starting,
                Reason::TooSlow => SuppressionState::TooSlow,
                Reason::Broken => SuppressionState::Failed,
            },
        }
    }

    /// Forgets the sound of the last [`DELAY`]: the next blocks start from
    /// silence. For a microphone that was muted, switched or switched off.
    pub fn forget_sound(&mut self) {
        self.held = [[0.0; FRAME_SIZE]; DELAY_BLOCKS];
        self.judge.forget_sound();
        if let Some(network) = &mut self.network {
            network.forget_sound();
        }
    }

    /// Takes one block and puts the one of [`DELAY`] ago in its place,
    /// cleaned while the network works. Returns whether that one is speech,
    /// or `None` while nobody can say.
    pub fn process(&mut self, block: &mut [f32; FRAME_SIZE]) -> Option<bool> {
        let given = *block;
        core::mem::swap(block, &mut self.held[self.oldest]);
        self.oldest = (self.oldest + 1) % DELAY_BLOCKS;

        match &mut self.stage {
            Stage::Absent | Stage::GivenUp(_) => None,
            Stage::Ordered(order, reason) => {
                let reason = *reason;
                match order.poll()? {
                    Delivery::Network(network) => {
                        self.network = Some(network);
                        self.start(reason);
                        self.clean(given, block)
                    }
                    Delivery::TooSlow => {
                        self.rest();
                        None
                    }
                    Delivery::Failed => {
                        self.stage = Stage::GivenUp(Reason::Broken);
                        None
                    }
                }
            }
            Stage::Resting { blocks_left } => {
                *blocks_left -= 1;
                if *blocks_left == 0 {
                    self.order(Reason::TooSlow);
                }
                None
            }
            Stage::WarmingUp { .. } | Stage::Cleaning { .. } => self.clean(given, block),
        }
    }

    fn start(&mut self, reason: Reason) {
        self.pace = Some(Pace::new());
        self.judge.forget_sound();
        self.stage = Stage::WarmingUp {
            blocks_left: WARM_UP_BLOCKS,
            reason,
        };
    }

    /// The computer was too slow: a longer rest each time, then none.
    fn rest(&mut self) {
        self.stage = match RESTS.get(self.rests) {
            Some(&blocks_left) => Stage::Resting { blocks_left },
            None => Stage::GivenUp(Reason::TooSlow),
        };
        self.rests = (self.rests + 1).min(RESTS.len());
    }

    /// The network failed or gave back what is no sound. What it remembers
    /// may be spoiled as well, so another one takes its place.
    fn replace(&mut self) {
        self.failures += 1;
        if self.failures > MAX_FAILURES {
            self.stage = Stage::GivenUp(Reason::Broken);
        } else {
            self.order(Reason::Broken);
        }
    }

    /// Runs the network on the block that came. `block` holds the one of
    /// [`DELAY`] ago as the microphone gave it.
    fn clean(&mut self, given: [f32; FRAME_SIZE], block: &mut [f32; FRAME_SIZE]) -> Option<bool> {
        let mut cleaned = given;
        let started = Instant::now();
        let heard = self.network.as_mut()?.clean(&mut cleaned);
        let sound =
            |snr_db: &f32| snr_db.is_finite() && cleaned.iter().all(|sample| sample.is_finite());
        let Some(snr_db) = heard.filter(sound) else {
            self.replace();
            return None;
        };
        let speech = self.judge.is_speech(&given, block, &cleaned, snr_db);
        let too_slow = self
            .pace
            .as_mut()
            .is_some_and(|pace| pace.falls_behind(started.elapsed()));

        if too_slow {
            if matches!(self.stage, Stage::Cleaning { .. }) {
                fade(&cleaned, block);
            }
            self.rest();
            return None;
        }
        match &mut self.stage {
            Stage::WarmingUp { blocks_left, .. } if *blocks_left > 1 => {
                *blocks_left -= 1;
                return None;
            }
            Stage::Cleaning { blocks } => {
                *blocks = blocks.saturating_add(1);
                if *blocks == SETTLED_BLOCKS {
                    self.rests = 0;
                    self.failures = 0;
                }
                *block = cleaned;
            }
            _ => {
                self.stage = Stage::Cleaning { blocks: 0 };
                let raw = *block;
                *block = cleaned;
                fade(&raw, block);
            }
        }
        Some(speech)
    }
}

/// Lets `block` begin as `from` and end as itself.
fn fade(from: &[f32; FRAME_SIZE], block: &mut [f32; FRAME_SIZE]) {
    for (index, (sample, &before)) in block.iter_mut().zip(from).enumerate() {
        let share = (index + 1) as f32 / FRAME_SIZE as f32;
        *sample = before + (*sample - before) * share;
    }
}

#[cfg(test)]
mod tests;

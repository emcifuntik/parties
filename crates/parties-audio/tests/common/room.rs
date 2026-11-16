//! A simulated room for the tests of echo cancellation: a far end that
//! sounds like speech, loudspeakers, walls, a microphone with a clock of
//! its own, a talker in the room, and the measurements a canceller is
//! judged by.
//!
//! Nothing here plays or records anything: every signal is computed, and
//! every random choice comes from a seeded generator, so a run gives the
//! same numbers every time.
//!
//! ```text
//! far end (stereo) -> the canceller's reference
//!        |
//!        +-> delay (fixed, drifting or stepping) -> two rooms (left, right) --+
//! talker in the room ------------------------------------------------------+-> microphone -> canceller -> output
//! noise of the microphone ---------------------------------------------------+
//! ```
//!
//! The file depends on nothing but the standard library, so that the same
//! room can judge any canceller: [`run`] is given two closures, one that
//! takes the reference and one that processes the microphone.

#![allow(dead_code)]

/// The sample rate of everything here.
pub const RATE: usize = 48_000;

/// One block: 10 ms.
pub const BLOCK: usize = 480;

/// The longest delay between the loudspeaker and the microphone a
/// scenario may ask for, in samples: 400 ms.
pub const MAX_DELAY: usize = 19_200;

/// How far behind its input the output of a canceller is looked for, in
/// samples: 20 ms.
pub const MAX_PROCESSING_LAG: usize = 960;

/// A small deterministic generator of white noise.
#[derive(Clone, Debug)]
pub struct Noise(u32);

impl Noise {
    /// A generator; the same seed gives the same noise.
    pub const fn new(seed: u32) -> Self {
        Self(seed.wrapping_mul(2_654_435_761).wrapping_add(0x9e37_79b9))
    }

    /// The next 32 random bits.
    pub fn bits(&mut self) -> u32 {
        // xorshift32
        let mut x = self.0 | 1;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        x
    }

    /// A sample between -1 and 1.
    pub fn sample(&mut self) -> f32 {
        (self.bits() >> 8) as f32 / 8_388_608.0 - 1.0
    }

    /// A number between `low` and `high`.
    pub fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * ((self.bits() >> 8) as f32 / 16_777_216.0)
    }
}

/// A two-pole resonator: one formant of a voice.
#[derive(Clone, Copy, Debug, Default)]
struct Resonator {
    b0: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Resonator {
    fn tune(&mut self, frequency: f32, q: f32) {
        let w0 = 2.0 * std::f32::consts::PI * frequency / RATE as f32;
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha;
        self.b0 = alpha / a0;
        self.a1 = -2.0 * w0.cos() / a0;
        self.a2 = (1.0 - alpha) / a0;
    }

    fn run(&mut self, x: f32) -> f32 {
        // A band-pass: b1 is zero and b2 is -b0.
        let y = self.b0 * (x - self.x2) - self.a1 * self.y1 - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// A signal that sounds like speech as far as a canceller is concerned:
/// syllables of 120 to 350 ms with pauses between them, each a pulse train
/// with a pitch (or a hiss, for one in five) shaped by two formants that
/// move from syllable to syllable.
#[derive(Clone, Debug)]
pub struct Talker {
    random: Noise,
    gain: f32,
    pitch_range: (f32, f32),
    /// Samples left of the syllable, or of the pause.
    left: usize,
    speaking: bool,
    voiced: bool,
    envelope: f32,
    phase: f32,
    pitch: f32,
    pulse: f32,
    formants: [Resonator; 2],
}

impl Talker {
    /// A talker whose syllables have the root mean square `level`. The
    /// seed chooses the voice: its pitch and what it says.
    pub fn new(seed: u32, level: f32) -> Self {
        let mut random = Noise::new(seed);
        let low = random.between(90.0, 180.0);
        let mut talker = Self {
            random,
            gain: 1.0,
            pitch_range: (low, low * 1.4),
            left: 0,
            speaking: false,
            voiced: true,
            envelope: 0.0,
            phase: 0.0,
            pitch: low,
            pulse: 0.0,
            formants: [Resonator::default(); 2],
        };
        // Two seconds of the same voice say how loud it is without gain.
        let mut probe = talker.clone();
        let (mut energy, mut count) = (0.0_f64, 0usize);
        for _ in 0..2 * RATE {
            let sample = probe.sample();
            if probe.envelope > 0.5 {
                energy += f64::from(sample) * f64::from(sample);
                count += 1;
            }
        }
        let rms = (energy / count.max(1) as f64).sqrt() as f32;
        talker.gain = level / rms.max(1e-9);
        talker
    }

    /// Whether the talker is inside a syllable.
    pub const fn speaking(&self) -> bool {
        self.speaking
    }

    /// The next sample.
    pub fn sample(&mut self) -> f32 {
        if self.left == 0 {
            self.speaking = !self.speaking;
            if self.speaking {
                self.left = (self.random.between(0.12, 0.35) * RATE as f32) as usize;
                self.voiced = !self.random.bits().is_multiple_of(5);
                self.pitch = self.random.between(self.pitch_range.0, self.pitch_range.1);
                let (first, second) = if self.voiced {
                    (
                        self.random.between(300.0, 800.0),
                        self.random.between(900.0, 2_400.0),
                    )
                } else {
                    (
                        self.random.between(2_500.0, 4_000.0),
                        self.random.between(4_500.0, 7_000.0),
                    )
                };
                self.formants[0].tune(first, 4.0);
                self.formants[1].tune(second, 6.0);
            } else {
                // One pause in six is a breath between sentences.
                let long = self.random.bits().is_multiple_of(6);
                let seconds = if long {
                    self.random.between(0.4, 0.8)
                } else {
                    self.random.between(0.04, 0.25)
                };
                self.left = (seconds * RATE as f32) as usize;
            }
        }
        self.left -= 1;

        // 5 ms up, 20 ms down.
        let target = if self.speaking { 1.0 } else { 0.0 };
        let rate = if self.speaking {
            1.0 / 240.0
        } else {
            1.0 / 960.0
        };
        self.envelope += rate * (target - self.envelope);

        let excitation = if self.voiced {
            self.phase += self.pitch / RATE as f32;
            let mut pulse = 0.0;
            if self.phase >= 1.0 {
                self.phase -= 1.0;
                pulse = 1.0;
            }
            // The pulse is rounded off, as a glottis does, and breathes.
            self.pulse += 0.3 * (pulse * 40.0 - self.pulse);
            self.pulse + 0.2 * self.random.sample()
        } else {
            self.random.sample() * 2.0
        };
        let shaped = self.formants[0].run(excitation) + 0.7 * self.formants[1].run(excitation);
        shaped * self.envelope * self.gain
    }
}

/// The way from one loudspeaker to the microphone: a direct path and
/// reflections that die away, each a tap of a sparse impulse response,
/// behind a loudspeaker that rolls off the top.
#[derive(Clone, Debug)]
pub struct Room {
    taps: Vec<(usize, f32)>,
    history: Vec<f32>,
    position: usize,
    speaker: f32,
}

impl Room {
    /// How many reflections a room has.
    pub const REFLECTIONS: usize = 96;

    /// A room. The direct path has the gain `gain`; the reflections arrive
    /// within `tail_ms` after it and fall by 60 dB over that time. The seed
    /// chooses where the walls are.
    pub fn new(seed: u32, gain: f32, tail_ms: usize) -> Self {
        let mut random = Noise::new(seed);
        let tail = tail_ms * RATE / 1_000;
        let mut taps = vec![(0, gain)];
        for _ in 0..Self::REFLECTIONS {
            let delay = 24 + (random.bits() as usize) % tail.max(25);
            // 60 dB down at the end of the tail, and either sign.
            let decay = 10.0_f32.powf(-3.0 * delay as f32 / tail as f32);
            let sign = if random.bits() & 1 == 0 { 1.0 } else { -1.0 };
            taps.push((delay, sign * gain * 0.35 * decay * random.between(0.5, 1.0)));
        }
        Self {
            taps,
            history: vec![0.0; (tail + 64).next_power_of_two()],
            position: 0,
            speaker: 0.0,
        }
    }

    /// Takes the next sample the loudspeaker is given and returns what
    /// reaches the microphone at that moment.
    pub fn push(&mut self, sample: f32) -> f32 {
        // A small loudspeaker: one pole at about 6 kHz.
        self.speaker += 0.55 * (sample - self.speaker);
        let mask = self.history.len() - 1;
        self.position = (self.position + 1) & mask;
        self.history[self.position] = self.speaker;
        self.taps
            .iter()
            .map(|&(delay, gain)| gain * self.history[(self.position.wrapping_sub(delay)) & mask])
            .sum()
    }
}

/// A delay that may be a fraction of a sample and may change while it
/// runs: the time between handing a sample to the playback device and its
/// leaving the loudspeaker, seen from the clock of the microphone.
#[derive(Clone, Debug)]
pub struct Delay {
    history: Vec<f32>,
    position: usize,
}

impl Delay {
    /// A delay line for up to [`MAX_DELAY`] samples.
    pub fn new() -> Self {
        Self {
            history: vec![0.0; (MAX_DELAY + 8).next_power_of_two()],
            position: 0,
        }
    }

    /// Takes the next sample and returns the one `delay` samples before
    /// it, interpolated through four neighbours.
    pub fn push(&mut self, sample: f32, delay: f64) -> f32 {
        let mask = self.history.len() - 1;
        self.position = (self.position + 1) & mask;
        self.history[self.position] = sample;
        let delay = delay.clamp(1.0, MAX_DELAY as f64);
        let whole = delay.floor();
        let t = (delay - whole) as f32;
        let at = |offset: usize| self.history[self.position.wrapping_sub(offset) & mask];
        let whole = whole as usize;
        // Lagrange through the samples at whole - 1, whole, whole + 1 and
        // whole + 2 back from the newest.
        let (y0, y1, y2, y3) = (at(whole - 1), at(whole), at(whole + 1), at(whole + 2));
        let c0 = -t * (t - 1.0) * (t - 2.0) / 6.0;
        let c1 = (t + 1.0) * (t - 1.0) * (t - 2.0) / 2.0;
        let c2 = -(t + 1.0) * t * (t - 2.0) / 2.0;
        let c3 = (t + 1.0) * t * (t - 1.0) / 6.0;
        c0 * y0 + c1 * y1 + c2 * y2 + c3 * y3
    }
}

/// When the talker in the room speaks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearEnd {
    /// From this second on.
    pub from_s: f32,
    /// The root mean square of the talker's syllables at the microphone.
    pub level: f32,
}

/// One experiment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scenario {
    /// How long it runs, in seconds.
    pub seconds: f32,
    /// The root mean square of the far end's syllables.
    pub far_level: f32,
    /// Until this second the far end speaks; after it the far end is
    /// silent. `f32::INFINITY` for a far end that never stops.
    pub far_until_s: f32,
    /// Whether the two loudspeakers play different signals: a voice on
    /// both and a second source on the left only.
    pub stereo: bool,
    /// The gain of the direct path from each loudspeaker to the
    /// microphone.
    pub echo_gain: f32,
    /// The delay between handing a sample to the canceller as reference
    /// and its direct path reaching the microphone, in milliseconds.
    pub delay_ms: f32,
    /// How much faster the clock of the microphone runs than the clock of
    /// the loudspeakers, in parts per million: the delay shrinks by that
    /// much.
    pub drift_ppm: f32,
    /// A sudden change of the delay and of the room: at this second the
    /// delay becomes this many milliseconds and the walls move.
    pub step: Option<(f32, f32)>,
    /// The talker in the room.
    pub near: Option<NearEnd>,
    /// The root mean square of the microphone's own noise.
    pub noise_level: f32,
}

impl Scenario {
    /// A far end that speaks at -20 dB through loudspeakers that reach the
    /// microphone 10 dB down after 70 ms, into a microphone with noise at
    /// -66 dB, for `seconds`.
    pub const fn far_end_only(seconds: f32) -> Self {
        Self {
            seconds,
            far_level: 0.1,
            far_until_s: f32::INFINITY,
            stereo: false,
            echo_gain: 0.3,
            delay_ms: 70.0,
            drift_ppm: 0.0,
            step: None,
            near: None,
            noise_level: 0.000_5,
        }
    }
}

/// Everything a run produced, sample by sample.
#[derive(Clone, Debug, Default)]
pub struct Recording {
    /// What the microphone picked up: echo, talker and noise.
    pub microphone: Vec<f32>,
    /// The echo alone.
    pub echo: Vec<f32>,
    /// The talker in the room alone.
    pub near: Vec<f32>,
    /// What the canceller made of the microphone.
    pub output: Vec<f32>,
}

/// Runs a scenario. For every 10 ms, `reference` is given what the
/// loudspeakers are about to play (interleaved stereo, 960 samples), and
/// then `capture` is given the microphone's block to process in place.
pub fn run(
    scenario: &Scenario,
    mut reference: impl FnMut(&[f32; BLOCK * 2]),
    mut capture: impl FnMut(&mut [f32; BLOCK]),
) -> Recording {
    let total_blocks = (scenario.seconds * RATE as f32) as usize / BLOCK;
    let mut far = Talker::new(11, scenario.far_level);
    let mut second = Talker::new(12, scenario.far_level * 0.7);
    let mut near = scenario.near.map(|near| Talker::new(13, near.level));
    let mut noise = Noise::new(14);
    let mut rooms = [
        Room::new(21, scenario.echo_gain, 120),
        Room::new(22, scenario.echo_gain, 120),
    ];
    let mut delays = [Delay::new(), Delay::new()];
    let mut stepped = false;

    let mut recording = Recording::default();
    let mut stereo = [0.0_f32; BLOCK * 2];
    let mut block = [0.0_f32; BLOCK];
    for index in 0..total_blocks {
        let start_s = (index * BLOCK) as f32 / RATE as f32;
        let far_active = start_s < scenario.far_until_s;
        let mut base_delay = f64::from(scenario.delay_ms);
        if let Some((at_s, delay_ms)) = scenario.step
            && start_s >= at_s
        {
            base_delay = f64::from(delay_ms);
            if !stepped {
                stepped = true;
                rooms = [
                    Room::new(31, scenario.echo_gain, 120),
                    Room::new(32, scenario.echo_gain, 120),
                ];
            }
        }
        let near_active = scenario.near.is_some_and(|near| start_s >= near.from_s);

        for frame in stereo.chunks_exact_mut(2) {
            let (voice, other) = (far.sample(), second.sample());
            if far_active {
                frame[0] = voice + if scenario.stereo { other } else { 0.0 };
                frame[1] = voice;
            } else {
                frame.fill(0.0);
            }
        }
        reference(&stereo);

        for (i, sample) in block.iter_mut().enumerate() {
            let n = (index * BLOCK + i) as f64;
            // A faster microphone clock sees the delay shrink.
            let delay =
                base_delay * RATE as f64 / 1_000.0 - n * f64::from(scenario.drift_ppm) * 1e-6;
            let echo = rooms[0].push(delays[0].push(stereo[i * 2], delay))
                + rooms[1].push(delays[1].push(stereo[i * 2 + 1], delay));
            let talker = match (&mut near, near_active) {
                (Some(near), true) => near.sample(),
                _ => 0.0,
            };
            let hiss = noise.sample() * scenario.noise_level * 1.732;
            *sample = (echo + talker + hiss).clamp(-1.0, 1.0);
            recording.echo.push(echo);
            recording.near.push(talker);
        }
        recording.microphone.extend_from_slice(&block);
        capture(&mut block);
        recording.output.extend_from_slice(&block);
    }
    recording
}

/// The sample index of a time in seconds.
pub fn at(seconds: f32) -> usize {
    (seconds * RATE as f32) as usize
}

/// The mean power of a stretch of signal.
pub fn power(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples
        .iter()
        .map(|&sample| f64::from(sample) * f64::from(sample))
        .sum::<f64>()
        / samples.len() as f64
}

/// A power ratio in decibels.
pub fn db(ratio: f64) -> f64 {
    10.0 * ratio.max(1e-30).log10()
}

impl Recording {
    /// The echo return loss enhancement between two times, in dB: how far
    /// below the echo that reached the microphone the output is. Only
    /// meaningful while nobody speaks in the room.
    pub fn erle_db(&self, from_s: f32, to_s: f32) -> f64 {
        let range = at(from_s)..at(to_s).min(self.output.len());
        db(power(&self.echo[range.clone()]) / power(&self.output[range]))
    }

    /// The first second from which on the echo return loss enhancement,
    /// measured second by second, stays at or above `wanted_db`, counted
    /// from `from_s`. `None` when it never does.
    pub fn converged_after_s(&self, from_s: f32, wanted_db: f64) -> Option<f32> {
        let seconds = self.output.len() / RATE;
        let first = from_s.ceil() as usize;
        let mut answer = None;
        for second in first..seconds {
            let good = self.erle_db(second as f32, second as f32 + 1.0) >= wanted_db;
            if good && answer.is_none() {
                answer = Some(second as f32 - from_s);
            } else if !good {
                answer = None;
            }
        }
        answer
    }

    /// How a signal came through between two times. `clean` is what the
    /// output is compared with, sample for sample of the whole run: the
    /// talker in the room ([`Recording::near`]), or the output of a second
    /// run in which the same talker spoke and the far end never did, which
    /// takes out what a canceller's fixed filters do to any signal.
    pub fn near_end(&self, clean: &[f32], from_s: f32, to_s: f32) -> NearEndQuality {
        let range = at(from_s)..at(to_s).min(self.output.len());
        let clean = &clean[range.clone()];
        let clean_energy: f64 = clean.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
        let mut best = NearEndQuality {
            lag: 0,
            gain: 0.0,
            sdr_db: f64::NEG_INFINITY,
            level_db: f64::NEG_INFINITY,
        };
        let mut best_projection = f64::NEG_INFINITY;
        for lag in 0..=MAX_PROCESSING_LAG {
            let end = (range.end + lag).min(self.output.len());
            let output = &self.output[range.start + lag..end];
            let projection: f64 = output
                .iter()
                .zip(clean)
                .map(|(&o, &c)| f64::from(o) * f64::from(c))
                .sum();
            if projection > best_projection {
                best_projection = projection;
                let gain = projection / clean_energy.max(1e-30);
                let (mut rest, mut energy) = (0.0_f64, 0.0_f64);
                for (&o, &c) in output.iter().zip(clean) {
                    let error = f64::from(o) - gain * f64::from(c);
                    rest += error * error;
                    energy += f64::from(o) * f64::from(o);
                }
                best = NearEndQuality {
                    lag,
                    gain,
                    sdr_db: db(gain * gain * clean_energy / rest.max(1e-30)),
                    level_db: db(energy / clean_energy.max(1e-30)),
                };
            }
        }
        best
    }

    /// The ratio of the talker in the room to the echo at the microphone
    /// between two times, in dB: what the canceller started from.
    pub fn input_ser_db(&self, from_s: f32, to_s: f32) -> f64 {
        let range = at(from_s)..at(to_s).min(self.output.len());
        db(power(&self.near[range.clone()]) / power(&self.echo[range]))
    }
}

/// How the talker in the room came through a canceller
/// ([`Recording::near_end`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NearEndQuality {
    /// How many samples the output lags the microphone.
    pub lag: usize,
    /// The gain of the talker in the output: 1 is untouched.
    pub gain: f64,
    /// The talker against everything else in the output (what is left of
    /// the echo, noise, and what the canceller did to the talker), in dB.
    pub sdr_db: f64,
    /// The power of the output against the power of the talker, in dB.
    pub level_db: f64,
}

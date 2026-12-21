//! The audio worker: the one thread that runs the two chains between the
//! devices and the network (`docs/rust-rewrite/02-target-architecture.md`
//! section 6).
//!
//! In the C++ client everything from noise suppression to Opus ran inside
//! the capture callback, and the mixers inside the playback callback. Here
//! the callbacks only move samples through rings, and this worker does the
//! rest:
//!
//! ```text
//! capture ring -> [48 kHz] -> 10 ms blocks -> capture chain -> outgoing packets
//!                                                  ^ far end (echo cancellation)
//! incoming packets -> playback chain -> 10 ms blocks -> [device rate] -> playback ring
//! ```
//!
//! Both chains run here, so what the playback chain renders reaches echo
//! cancellation by a call, with no queue between threads
//! ([`crate::echo`]).
//!
//! [`WorkerCore`] is the worker without its thread: [`WorkerCore::step`]
//! does everything that is due, given the time, and returns. Tests drive
//! it step by step against the virtual devices. [`AudioWorker`] runs it on
//! a thread of high priority, one step every [`WORKER_TICK_MS`].
//!
//! # How it talks to the rest of the client
//!
//! Only through queues that never block ([`crate::ring`]):
//!
//! | Queue | Direction | Bound | When full |
//! |---|---|---|---|
//! | [`Command`] | to the worker | [`COMMAND_QUEUE_LEN`] | the sender gets the command back |
//! | [`IncomingPacket`] | network to worker | [`INCOMING_QUEUE_PACKETS`] | the newest packet is dropped and counted |
//! | [`AudioPacket`] | worker to network | [`OUTGOING_QUEUE_PACKETS`] | the newest packet is dropped and counted |
//! | [`WorkerEvent`] | from the worker | [`EVENT_QUEUE_LEN`] | the event is dropped and counted |
//!
//! and through [`WorkerShared`], a few atomics for what a meter reads many
//! times a second, and [`AudioDiagnostics`], where the counters of the
//! jitter buffers are copied four times a second while somebody looks at
//! them and not otherwise ([`crate::diagnostics`]).
//!
//! The worker does not sleep on its queues: a device callback may not make
//! the system call that would wake it. It polls, and after a step that
//! produced packets it calls the `wake` function it was given, so that the
//! network task need not poll.
//!
//! # Timing
//!
//! The playback device is the clock of the receive path, as in the C++:
//! the worker keeps the playback ring filled to [`PLAYBACK_TARGET_MS`], and
//! every 20 ms it renders is one tick of each jitter buffer. Without a
//! playback stream nothing is rendered and the jitter buffers stand still.
//!
//! The capture time in a packet counts the samples the microphone
//! delivered, at 48 kHz, including those a full ring had to drop.
//!
//! After a step that rendered, the worker says which moment of every
//! watched stream is heard, and when: the capture stamp of the sample
//! the stream mix renders next, and the time that sample is handed to
//! the device, which is now plus what the playback ring holds
//! ([`crate::stream_clock`], [`WorkerConfig::stream_clocks`]). The
//! pictures of a stream are shown by it. Without a playback stream, and
//! while deafened, no stream has such a clock.
//!
//! # Allocation
//!
//! A step does not allocate, except in four cases that are not steady
//! state: the first packet of a track creates its decoder and buffers
//! (the first packet of a microphone test is one, [`Command::SetLoopback`]);
//! taking a new device stream builds a sample-rate converter when the
//! device does not run at 48 kHz; dropping a replaced stream end frees
//! its ring; and echo cancellation builds its canceller when it is turned
//! on, builds it anew when a device stream is replaced, and frees it when
//! it is turned off.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use parties_proto::ids::TrackId;

use crate::capture::CaptureChain;
use crate::codec::{ChannelLayout, CodecError};
use crate::constants::{FRAME_SIZE, SAMPLE_RATE};
use crate::device::manager::{CaptureEnd, PlaybackEnd};
use crate::device::{DEVICE_RING_MS, Direction};
use crate::diagnostics::{AudioDiagnostics, PUBLISH_INTERVAL_US, SourceDiagnostics};
use crate::echo::{EchoFactory, EchoStage, default_factory};
use crate::playback::{MixKind, PlaybackChain};
use crate::resample::Resampler;
use crate::ring::{AudioPacket, QueueConsumer, QueueProducer, queue};
use crate::sounds::{Cue, SoundBank};
use crate::stream_clock::StreamClocks;

/// How long the worker thread sleeps between steps, in milliseconds.
pub const WORKER_TICK_MS: u64 = 2;

/// How much sound the worker keeps ahead of the playback device, in
/// milliseconds: one device period of 10 ms and as much again for the
/// jitter of the worker's own schedule. A device whose period is longer
/// gets two of its periods ([`playback_target_frames`]).
pub const PLAYBACK_TARGET_MS: u32 = 20;

/// How many frames the worker keeps ahead of a playback device at
/// `sample_rate` that takes `period_frames` per callback:
/// [`PLAYBACK_TARGET_MS`], or two periods when that is more. A callback
/// that asks for more than the ring holds plays silence for the rest. The
/// target leaves room in the ring ([`DEVICE_RING_MS`]) for two rendered
/// blocks more.
#[must_use]
pub fn playback_target_frames(sample_rate: u32, period_frames: Option<u32>) -> usize {
    let ms = |ms: u32| sample_rate as usize * ms as usize / 1_000;
    let periods = period_frames.map_or(0, |period| period as usize * 2);
    ms(PLAYBACK_TARGET_MS)
        .max(periods)
        .min(ms(DEVICE_RING_MS - 20))
}

/// How many commands can wait for the worker.
pub const COMMAND_QUEUE_LEN: usize = 64;

/// How many received packets can wait for the worker: more than a second
/// of two speakers, or 300 ms of eight.
pub const INCOMING_QUEUE_PACKETS: usize = 128;

/// How many encoded packets can wait for the network: 640 ms.
pub const OUTGOING_QUEUE_PACKETS: usize = 32;

/// How many events can wait for the client.
pub const EVENT_QUEUE_LEN: usize = 256;

/// The most capture blocks one step processes: 200 ms. What is beyond
/// waits for the next step, so that a step stays short after a stall.
const MAX_CAPTURE_BLOCKS_PER_STEP: usize = 20;

/// The most playback blocks one step renders, for the same reason.
const MAX_PLAYBACK_BLOCKS_PER_STEP: usize = 10;

/// Samples read from the capture ring at a time.
const CAPTURE_READ: usize = 480;

/// Room for what a sample-rate converter makes of [`CAPTURE_READ`]
/// samples at the lowest device rate (8 kHz to 48 kHz: six for one).
const CAPTURE_CONVERTED: usize = 4096;

/// Something the client tells the worker.
#[derive(Debug)]
pub enum Command {
    /// A capture stream was opened (or closed, with `None`): read this
    /// ring from now on.
    SetCapture(Option<CaptureEnd>),
    /// A playback stream was opened (or closed): write this ring from now
    /// on.
    SetPlayback(Option<PlaybackEnd>),
    /// The track the microphone is sent on.
    SetTrack(TrackId),
    /// Start the packet sequence over at 0: a new connection.
    ResetSequence,
    /// Mute or unmute the microphone. Push-to-talk is this.
    SetMuted(bool),
    /// Turn received sound off or on.
    SetDeafened(bool),
    /// The input gain, the user's microphone volume, as a factor: 1
    /// leaves the microphone as it is.
    SetInputGain(f32),
    /// Turn echo cancellation on or off. Off, the far end is not copied
    /// and no canceller exists.
    SetEchoCancellation(bool),
    /// Turn noise suppression on or off.
    SetDenoise(bool),
    /// Turn automatic gain control on or off.
    SetAutomaticGain(bool),
    /// Voice activation: on or off, and its threshold as a meter position.
    SetVoiceActivation {
        /// Whether the gate is used.
        enabled: bool,
        /// The threshold, 0 to 1.
        threshold: f32,
    },
    /// Normalisation of the voice mix.
    SetNormalize {
        /// On or off.
        enabled: bool,
        /// The target as a slider position, 0 to 1.
        target: f32,
    },
    /// The volume of one track.
    SetTrackVolume {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
        /// The slider position, 0 to 2.
        position: f32,
    },
    /// Compression of one track.
    SetTrackCompression {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
        /// On or off.
        enabled: bool,
        /// The target as a slider position, 0 to 1.
        target: f32,
    },
    /// The volume of a whole mix.
    SetMasterVolume {
        /// The mix.
        kind: MixKind,
        /// The slider position, 0 to 2.
        position: f32,
    },
    /// A member left: forget the track.
    RemoveTrack {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
    },
    /// The channel was left: forget every track.
    ClearTracks,
    /// Play a cue.
    PlayCue(Cue),
    /// The microphone test of the settings page: on, every packet the
    /// capture chain makes is also played back to the user, as a room
    /// would hear it ([`PlaybackChain::push_monitor`]). The packets go to
    /// the network queue as before. Off, what the test had queued is
    /// forgotten.
    SetLoopback(bool),
    /// Play the test sound of the settings page at this slider position,
    /// 0 to 2 ([`PlaybackChain::play_test_sound`]).
    PlayTestSound(f32),
    /// End the test sound where it is: nothing of it is left for a
    /// playback stream that is opened later.
    StopTestSound,
    /// The volume of the cues as a slider position, 0 to 2.
    SetCueVolume(f32),
}

/// A received audio packet on its way to the worker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IncomingPacket {
    /// The mix its track belongs to.
    pub kind: MixKind,
    /// The packet.
    pub packet: AudioPacket,
}

/// Something the worker tells the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerEvent {
    /// The first packet of a track arrived and its source was created:
    /// send the saved volume and compression of that member now.
    TrackCreated {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
    },
    /// A track became audible, or stopped being audible.
    Speaking {
        /// Its mix.
        kind: MixKind,
        /// The track.
        track: TrackId,
        /// Whether it is audible now.
        speaking: bool,
    },
    /// The microphone started or stopped being sent.
    Transmitting(bool),
    /// A device stream given to the worker cannot be used: its rate is
    /// outside what the converter takes.
    StreamRefused {
        /// The direction of the stream.
        direction: Direction,
        /// Its sample rate.
        sample_rate: u32,
    },
}

/// What the worker publishes for anyone to read: only atomics.
#[derive(Debug, Default)]
pub struct WorkerShared {
    input_level: AtomicU32,
    transmitting: AtomicBool,
    echo_active: AtomicBool,
    steps: AtomicU64,
    capture_blocks: AtomicU64,
    playback_blocks: AtomicU64,
    packets_sent: AtomicU64,
    test_sound: AtomicBool,
}

impl WorkerShared {
    /// The level of the microphone after suppression and automatic gain:
    /// the root mean square of the last 10 ms block. For the meter of the
    /// settings page; see
    /// [`InputLevel`](crate::level::InputLevel).
    #[must_use]
    pub fn input_level(&self) -> crate::level::InputLevel {
        crate::level::InputLevel {
            rms: f32::from_bits(self.input_level.load(Ordering::Relaxed)),
        }
    }

    /// Whether the microphone is being sent.
    #[must_use]
    pub fn transmitting(&self) -> bool {
        self.transmitting.load(Ordering::Relaxed)
    }

    /// Whether an echo canceller runs: echo cancellation is on and there
    /// is a canceller to do it. `false` with the switch on means that the
    /// crate was built without one.
    #[must_use]
    pub fn echo_active(&self) -> bool {
        self.echo_active.load(Ordering::Relaxed)
    }

    /// Steps the worker has made.
    #[must_use]
    pub fn steps(&self) -> u64 {
        self.steps.load(Ordering::Relaxed)
    }

    /// 10 ms blocks of the microphone processed.
    #[must_use]
    pub fn capture_blocks(&self) -> u64 {
        self.capture_blocks.load(Ordering::Relaxed)
    }

    /// 10 ms blocks rendered for the speakers.
    #[must_use]
    pub fn playback_blocks(&self) -> u64 {
        self.playback_blocks.load(Ordering::Relaxed)
    }

    /// Packets handed to the network queue.
    #[must_use]
    pub fn packets_sent(&self) -> u64 {
        self.packets_sent.load(Ordering::Relaxed)
    }

    /// Whether the test sound plays ([`Command::PlayTestSound`]): from the
    /// step that took the command to the step that rendered its last
    /// sample. Without a playback stream nothing renders, and it stays
    /// set.
    #[must_use]
    pub fn test_sound_playing(&self) -> bool {
        self.test_sound.load(Ordering::Relaxed)
    }
}

/// How a worker is set up.
pub struct WorkerConfig {
    /// The track the microphone is sent on.
    pub track: TrackId,
    /// The layout of the auxiliary mix.
    pub aux_channels: ChannelLayout,
    /// The cues to play, if any.
    pub cues: Option<Arc<SoundBank>>,
    /// Makes the echo canceller when echo cancellation is turned on
    /// ([`Command::SetEchoCancellation`]).
    pub echo: EchoFactory,
    /// Where the worker says which moment of each watched stream is
    /// heard. A client that shows the pictures of streams gives one table
    /// to every worker it makes and reads it.
    pub stream_clocks: Arc<StreamClocks>,
    /// Where the worker copies the counters of the jitter buffers while
    /// somebody looks at them ([`crate::diagnostics`]). A client that
    /// shows them gives one table to every worker it makes and reads it.
    pub diagnostics: Arc<AudioDiagnostics>,
    /// Called after a step that queued packets for the network, so that
    /// the network task can wait instead of polling. It runs on the
    /// worker: it must not block.
    pub wake: Option<Box<dyn Fn() + Send>>,
}

impl WorkerConfig {
    /// A worker for the microphone track `track`: mono auxiliary mix, no
    /// cues, the echo canceller of this crate
    /// ([`default_factory`]), a table of stream clocks and one of
    /// diagnostics of its own, nobody to wake.
    #[must_use]
    pub fn new(track: TrackId) -> Self {
        Self {
            track,
            aux_channels: ChannelLayout::Mono,
            cues: None,
            echo: default_factory(),
            stream_clocks: Arc::default(),
            diagnostics: Arc::default(),
            wake: None,
        }
    }
}

/// The ends of the worker's queues that the client holds.
pub struct WorkerHandles {
    /// Commands to the worker.
    pub commands: QueueProducer<Command>,
    /// Received packets to the worker.
    pub incoming: QueueProducer<IncomingPacket>,
    /// Encoded packets from the worker, for the network.
    pub outgoing: QueueConsumer<AudioPacket>,
    /// Events from the worker.
    pub events: QueueConsumer<WorkerEvent>,
    /// What the worker publishes.
    pub shared: Arc<WorkerShared>,
}

struct CaptureInput {
    end: CaptureEnd,
    resampler: Option<Resampler>,
    /// How much of the ring's overflow count the capture clock has taken.
    overflow_seen: u64,
}

struct PlaybackOutput {
    end: PlaybackEnd,
    resampler: Option<Resampler>,
    /// Room for one rendered block at the rate of the device.
    converted: Box<[f32]>,
    /// The fill the worker keeps, in samples of the ring.
    target_samples: usize,
    /// How much of the ring's underflow count echo cancellation has been
    /// told of.
    underflow_seen: u64,
}

/// The worker without its thread. See the module documentation.
pub struct WorkerCore {
    capture: CaptureChain,
    playback: PlaybackChain,
    echo: EchoStage,
    stream_clocks: Arc<StreamClocks>,
    diagnostics: Arc<AudioDiagnostics>,
    /// When the counters were last copied for a diagnostics view; `None`
    /// before the first time, and after nobody looked.
    diagnosed_at_us: Option<i64>,
    wake: Option<Box<dyn Fn() + Send>>,
    input: Option<CaptureInput>,
    output: Option<PlaybackOutput>,
    /// The 10 ms block being filled from the microphone.
    block: [f32; FRAME_SIZE],
    block_len: usize,
    /// The capture time of the first sample of `block`, in samples at
    /// 48 kHz.
    capture_clock: u32,
    converted_scratch: Box<[f32]>,
    render: [f32; FRAME_SIZE * 2],
    was_transmitting: bool,
    /// The microphone test is on: packets are also played back.
    loopback: bool,
    commands: QueueConsumer<Command>,
    incoming: QueueConsumer<IncomingPacket>,
    outgoing: QueueProducer<AudioPacket>,
    events: QueueProducer<WorkerEvent>,
    shared: Arc<WorkerShared>,
}

impl core::fmt::Debug for WorkerCore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("WorkerCore")
            .field("capture", &self.capture)
            .field("has_input", &self.input.is_some())
            .field("has_output", &self.output.is_some())
            .finish_non_exhaustive()
    }
}

impl WorkerCore {
    /// A worker and the client's ends of its queues. It has no device
    /// stream yet: send [`Command::SetCapture`] and
    /// [`Command::SetPlayback`].
    pub fn new(config: WorkerConfig) -> Result<(Self, WorkerHandles), CodecError> {
        let (command_tx, command_rx) = queue(COMMAND_QUEUE_LEN);
        let (incoming_tx, incoming_rx) = queue(INCOMING_QUEUE_PACKETS);
        let (outgoing_tx, outgoing_rx) = queue(OUTGOING_QUEUE_PACKETS);
        let (event_tx, event_rx) = queue(EVENT_QUEUE_LEN);
        let shared = Arc::new(WorkerShared::default());
        let mut playback = PlaybackChain::new(config.aux_channels);
        if let Some(bank) = config.cues {
            playback = playback.with_cues(bank);
        }
        let mut echo = EchoStage::new(config.echo);
        // No microphone yet: nothing to cancel anything from.
        echo.set_capturing(false);
        let core = Self {
            capture: CaptureChain::new(config.track)?,
            playback,
            echo,
            stream_clocks: config.stream_clocks,
            diagnostics: config.diagnostics,
            diagnosed_at_us: None,
            wake: config.wake,
            input: None,
            output: None,
            block: [0.0; FRAME_SIZE],
            block_len: 0,
            capture_clock: 0,
            converted_scratch: vec![0.0; CAPTURE_CONVERTED].into_boxed_slice(),
            render: [0.0; FRAME_SIZE * 2],
            was_transmitting: false,
            loopback: false,
            commands: command_rx,
            incoming: incoming_rx,
            outgoing: outgoing_tx,
            events: event_tx,
            shared: Arc::clone(&shared),
        };
        let handles = WorkerHandles {
            commands: command_tx,
            incoming: incoming_tx,
            outgoing: outgoing_rx,
            events: event_rx,
            shared,
        };
        Ok((core, handles))
    }

    /// The capture chain, for counters.
    #[must_use]
    pub const fn capture(&self) -> &CaptureChain {
        &self.capture
    }

    /// The playback chain, for levels and counters.
    #[must_use]
    pub const fn playback(&self) -> &PlaybackChain {
        &self.playback
    }

    /// The seam of echo cancellation, for counters and what the canceller
    /// knows.
    #[must_use]
    pub const fn echo(&self) -> &EchoStage {
        &self.echo
    }

    /// Where the worker says which moment of each watched stream is
    /// heard ([`WorkerConfig::stream_clocks`]).
    #[must_use]
    pub const fn stream_clocks(&self) -> &Arc<StreamClocks> {
        &self.stream_clocks
    }

    /// Where the worker copies the counters of the jitter buffers while
    /// somebody looks ([`WorkerConfig::diagnostics`]).
    #[must_use]
    pub const fn diagnostics(&self) -> &Arc<AudioDiagnostics> {
        &self.diagnostics
    }

    fn emit(&mut self, event: WorkerEvent) {
        // A full queue drops the event; the queue counts it.
        let _ = self.events.push(event);
    }

    /// Does everything that is due and returns: applies commands, takes
    /// received packets, processes what the microphone delivered, and
    /// fills the playback ring. `now_us` is a reading of a monotonic clock
    /// in microseconds.
    pub fn step(&mut self, now_us: i64) {
        self.shared.steps.fetch_add(1, Ordering::Relaxed);
        while let Some(command) = self.commands.pop() {
            self.apply(command);
        }
        while let Some(incoming) = self.incoming.pop() {
            let pushed = self.playback.push(
                incoming.kind,
                &incoming.packet.header,
                incoming.packet.payload(),
            );
            if pushed.created() {
                self.emit(WorkerEvent::TrackCreated {
                    kind: incoming.kind,
                    track: incoming.packet.header.track,
                });
            }
        }
        self.step_capture();
        self.step_playback(now_us);
        self.report_speaking(now_us);
        self.report_diagnostics(now_us);
    }

    /// Copies the counters of the jitter buffers for a diagnostics view,
    /// at most every [`PUBLISH_INTERVAL_US`] and only while somebody
    /// looks: otherwise this reads one flag.
    fn report_diagnostics(&mut self, now_us: i64) {
        if !self.diagnostics.wanted() {
            // The next look starts with a fresh copy.
            self.diagnosed_at_us = None;
            return;
        }
        if self
            .diagnosed_at_us
            .is_some_and(|last| now_us.saturating_sub(last) < PUBLISH_INTERVAL_US)
        {
            return;
        }
        self.diagnosed_at_us = Some(now_us);
        let playback = &self.playback;
        self.diagnostics
            .publish(MixKind::ALL.into_iter().flat_map(|kind| {
                playback
                    .mixer(kind)
                    .sources()
                    .map(move |stats| SourceDiagnostics::of(kind, &stats))
            }));
    }

    fn apply(&mut self, command: Command) {
        match command {
            Command::SetCapture(end) => {
                self.block_len = 0;
                self.input = None;
                // Without a microphone the far end is not looked at.
                self.echo.set_capturing(false);
                if let Some(end) = end {
                    let resampler = if end.sample_rate == SAMPLE_RATE {
                        None
                    } else {
                        match Resampler::new(end.sample_rate, SAMPLE_RATE, 1) {
                            Some(resampler) => Some(resampler),
                            None => {
                                self.emit(WorkerEvent::StreamRefused {
                                    direction: Direction::Capture,
                                    sample_rate: end.sample_rate,
                                });
                                return;
                            }
                        }
                    };
                    let overflow_seen = end.samples.stats().overflow();
                    self.input = Some(CaptureInput {
                        end,
                        resampler,
                        overflow_seen,
                    });
                    // Another microphone, another room: the canceller
                    // starts over.
                    self.echo.set_capturing(true);
                }
            }
            Command::SetPlayback(end) => {
                self.echo.reset();
                self.output = None;
                // Nothing was rendered without a device, and nothing is
                // from now on when this one goes: what the streams have
                // queued is old by the time something is.
                self.playback.forget_stream_sound();
                if let Some(end) = end {
                    let resampler = if end.sample_rate == SAMPLE_RATE {
                        None
                    } else {
                        match Resampler::new(SAMPLE_RATE, end.sample_rate, 2) {
                            Some(resampler) => Some(resampler),
                            None => {
                                self.emit(WorkerEvent::StreamRefused {
                                    direction: Direction::Playback,
                                    sample_rate: end.sample_rate,
                                });
                                return;
                            }
                        }
                    };
                    // One rendered block at the rate of the device, and
                    // what the converter may hold back from the block
                    // before.
                    let frames_per_block = (FRAME_SIZE as u64 * u64::from(end.sample_rate))
                        .div_ceil(u64::from(SAMPLE_RATE));
                    let converted = vec![0.0; (frames_per_block as usize + 64) * 2];
                    let target_samples =
                        playback_target_frames(end.sample_rate, end.period_frames) * 2;
                    let underflow_seen = end.samples.stats().underflow();
                    self.output = Some(PlaybackOutput {
                        end,
                        resampler,
                        converted: converted.into_boxed_slice(),
                        target_samples,
                        underflow_seen,
                    });
                }
            }
            Command::SetTrack(track) => self.capture.set_track(track),
            Command::ResetSequence => self.capture.reset_sequence(),
            Command::SetMuted(muted) => self.capture.set_muted(muted),
            Command::SetDeafened(deafened) => self.playback.set_deafened(deafened),
            Command::SetInputGain(gain) => self.capture.set_input_gain(gain),
            Command::SetEchoCancellation(enabled) => {
                let active = self.echo.set_enabled(enabled);
                self.shared.echo_active.store(active, Ordering::Relaxed);
            }
            Command::SetDenoise(enabled) => self.capture.set_denoise_enabled(enabled),
            Command::SetAutomaticGain(enabled) => self.capture.set_automatic_gain(enabled),
            Command::SetVoiceActivation { enabled, threshold } => {
                let gate = self.capture.gate_mut();
                gate.set_enabled(enabled);
                gate.set_threshold(threshold);
            }
            Command::SetNormalize { enabled, target } => {
                self.playback.set_normalize(enabled, target);
            }
            Command::SetTrackVolume {
                kind,
                track,
                position,
            } => self
                .playback
                .mixer_mut(kind)
                .set_track_volume(track, position),
            Command::SetTrackCompression {
                kind,
                track,
                enabled,
                target,
            } => self
                .playback
                .mixer_mut(kind)
                .set_track_compression(track, enabled, target),
            Command::SetMasterVolume { kind, position } => {
                self.playback.mixer_mut(kind).set_master_volume(position);
                // The tested microphone is as loud as the voices.
                if kind == MixKind::Voice {
                    self.playback.set_monitor_volume(position);
                }
            }
            Command::RemoveTrack { kind, track } => self.playback.mixer_mut(kind).remove(track),
            Command::ClearTracks => {
                for kind in MixKind::ALL {
                    self.playback.mixer_mut(kind).clear();
                }
            }
            Command::PlayCue(cue) => {
                if let Some(cues) = self.playback.cues_mut() {
                    cues.play(cue);
                }
            }
            Command::SetCueVolume(position) => {
                if let Some(cues) = self.playback.cues_mut() {
                    cues.set_volume(position);
                }
            }
            Command::SetLoopback(on) => {
                self.loopback = on;
                if !on {
                    self.playback.clear_monitor();
                }
            }
            Command::PlayTestSound(position) => {
                self.playback.play_test_sound(position);
                self.shared
                    .test_sound
                    .store(self.playback.test_sound_playing(), Ordering::Relaxed);
            }
            Command::StopTestSound => {
                self.playback.stop_test_sound();
                self.shared.test_sound.store(false, Ordering::Relaxed);
            }
        }
    }

    /// Runs one full block of the microphone through the capture chain.
    /// Returns whether a packet went to the network queue.
    fn process_block(&mut self) -> bool {
        let outcome = self
            .capture
            .process(&mut self.block, self.capture_clock, &mut self.echo);
        self.capture_clock = self.capture_clock.wrapping_add(FRAME_SIZE as u32);
        self.shared
            .input_level
            .store(outcome.level.rms.to_bits(), Ordering::Relaxed);
        self.shared
            .transmitting
            .store(outcome.transmitting, Ordering::Relaxed);
        self.shared.capture_blocks.fetch_add(1, Ordering::Relaxed);
        let transmitting = outcome.transmitting;
        let mut sent = false;
        if let Some(packet) = outcome.packet {
            // The microphone test: the user hears the packet a room gets.
            if self.loopback {
                self.playback.push_monitor(&packet.header, packet.payload);
            }
            // A full queue drops the packet; the queue counts it.
            if let Some(queued) = AudioPacket::new(packet.header, packet.payload)
                && self.outgoing.push(queued).is_ok()
            {
                self.shared.packets_sent.fetch_add(1, Ordering::Relaxed);
                sent = true;
            }
        }
        if transmitting != self.was_transmitting {
            self.was_transmitting = transmitting;
            self.emit(WorkerEvent::Transmitting(transmitting));
        }
        sent
    }

    /// Feeds samples at 48 kHz into the block being filled. Returns
    /// whether a packet was sent.
    fn feed(&mut self, mut samples: &[f32], blocks_left: &mut usize) -> bool {
        let mut sent = false;
        while !samples.is_empty() {
            let count = samples.len().min(FRAME_SIZE - self.block_len);
            self.block[self.block_len..self.block_len + count].copy_from_slice(&samples[..count]);
            self.block_len += count;
            samples = &samples[count..];
            if self.block_len == FRAME_SIZE {
                self.block_len = 0;
                sent |= self.process_block();
                *blocks_left = blocks_left.saturating_sub(1);
            }
        }
        sent
    }

    fn step_capture(&mut self) {
        let Some(mut input) = self.input.take() else {
            return;
        };
        // What a full ring dropped is newer than what the ring holds now:
        // it is accounted for after the ring has been read.
        let overflow = input.end.samples.stats().overflow();
        let dropped = overflow.wrapping_sub(input.overflow_seen);
        input.overflow_seen = overflow;

        let mut sent = false;
        let mut blocks_left = MAX_CAPTURE_BLOCKS_PER_STEP;
        while blocks_left > 0 {
            let mut read = [0.0_f32; CAPTURE_READ];
            let count = input.end.samples.read(&mut read);
            if count == 0 {
                break;
            }
            match &mut input.resampler {
                None => sent |= self.feed(&read[..count], &mut blocks_left),
                Some(resampler) => {
                    let mut rest = &read[..count];
                    loop {
                        let mut converted = core::mem::take(&mut self.converted_scratch);
                        let (consumed, produced) = resampler.process(rest, &mut converted);
                        sent |= self.feed(&converted[..produced], &mut blocks_left);
                        self.converted_scratch = converted;
                        rest = &rest[consumed..];
                        if rest.is_empty() && produced == 0 {
                            break;
                        }
                        if consumed == 0 && produced == 0 {
                            break;
                        }
                    }
                }
            }
        }
        // Samples a full ring dropped still passed in time.
        if dropped > 0 {
            let at_48k = dropped.saturating_mul(u64::from(SAMPLE_RATE))
                / u64::from(input.end.sample_rate.max(1));
            self.capture_clock = self.capture_clock.wrapping_add(at_48k as u32);
            self.diagnostics.note_capture_overrun(at_48k);
        }
        self.input = Some(input);

        if sent && let Some(wake) = &self.wake {
            wake();
        }
    }

    fn step_playback(&mut self, now_us: i64) {
        let Some(mut output) = self.output.take() else {
            // Nothing is played: no stream is heard.
            self.stream_clocks.clear();
            return;
        };
        // The device ran dry since the last step: it played silence that
        // was never rendered, and that silence stands in the room before
        // whatever is rendered now.
        let underflow = output.end.samples.stats().underflow();
        let missed = underflow.wrapping_sub(output.underflow_seen);
        output.underflow_seen = underflow;
        if missed > 0 {
            // The ring counts samples of two channels at the rate of the
            // device.
            let frames = (missed / 2).saturating_mul(u64::from(SAMPLE_RATE))
                / u64::from(output.end.sample_rate.max(1));
            // Heard as a click: counted for the log and the diagnostics.
            self.diagnostics.note_playback_dropout(frames);
            if self.echo.active() {
                self.echo
                    .far_end_gap(usize::try_from(frames).unwrap_or(usize::MAX));
            }
        }
        let mut rendered = false;
        for _ in 0..MAX_PLAYBACK_BLOCKS_PER_STEP {
            if output.end.samples.queued() >= output.target_samples {
                break;
            }
            rendered = true;
            self.playback
                .render(&mut self.render, now_us, &mut self.echo);
            self.shared.playback_blocks.fetch_add(1, Ordering::Relaxed);
            match &mut output.resampler {
                None => {
                    // The target leaves room for the block.
                    output.end.samples.write(&self.render);
                }
                Some(resampler) => {
                    let mut rest = &self.render[..];
                    loop {
                        let (consumed, produced) = resampler.process(rest, &mut output.converted);
                        output.end.samples.write(&output.converted[..produced * 2]);
                        rest = &rest[consumed * 2..];
                        if rest.is_empty() && produced == 0 {
                            break;
                        }
                        if consumed == 0 && produced == 0 {
                            break;
                        }
                    }
                }
            }
        }
        if rendered {
            // The sample each stream renders next is handed to the device
            // once everything in the ring has been: the ring holds two
            // channels at the rate of the device.
            let ahead_us = (output.end.samples.queued() / 2) as u64 * 1_000_000
                / u64::from(output.end.sample_rate.max(1));
            let at_us = now_us.saturating_add(i64::try_from(ahead_us).unwrap_or(i64::MAX));
            self.stream_clocks
                .publish(at_us, self.playback.stream_playheads());
            if !self.playback.test_sound_playing() {
                self.shared.test_sound.store(false, Ordering::Relaxed);
            }
        }
        self.output = Some(output);
    }

    fn report_speaking(&mut self, now_us: i64) {
        let events = &mut self.events;
        for kind in MixKind::ALL {
            self.playback
                .mixer_mut(kind)
                .activity_changes(now_us, |track, speaking| {
                    let _ = events.push(WorkerEvent::Speaking {
                        kind,
                        track,
                        speaking,
                    });
                });
        }
    }
}

/// The worker on its thread.
pub struct AudioWorker {
    thread: Option<JoinHandle<WorkerCore>>,
    stop: Arc<AtomicBool>,
}

impl core::fmt::Debug for AudioWorker {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("AudioWorker")
            .field("running", &self.thread.is_some())
            .finish_non_exhaustive()
    }
}

impl AudioWorker {
    /// Starts a thread named `parties-audio` that raises its priority and
    /// then steps `core` every [`WORKER_TICK_MS`] until it is stopped.
    /// The clock it gives the core is [`crate::clock`]: the same for
    /// every worker of the process, so that the times in
    /// [`WorkerConfig::stream_clocks`] can be read from outside.
    pub fn spawn(mut core: WorkerCore) -> std::io::Result<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("parties-audio".into())
            .spawn(move || {
                // As the C++ did for its audio threads. A refusal leaves
                // the thread at normal priority.
                let _ = thread_priority::set_current_thread_priority(
                    thread_priority::ThreadPriority::Max,
                );
                while !stop_flag.load(Ordering::Relaxed) {
                    core.step(crate::clock::now_us());
                    std::thread::sleep(Duration::from_millis(WORKER_TICK_MS));
                }
                core
            })?;
        Ok(Self {
            thread: Some(thread),
            stop,
        })
    }

    /// Stops the thread and gives the core back, with its counters. `None`
    /// when the thread panicked.
    pub fn stop(mut self) -> Option<WorkerCore> {
        self.stop.store(true, Ordering::Relaxed);
        self.thread.take().and_then(|thread| thread.join().ok())
    }
}

impl Drop for AudioWorker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

//! The client's voice path of Parties 2.0: from the microphone to audio
//! packets, and from audio packets to the speakers.
//!
//! Its shape is the one of `docs/architecture/08-client-design.md` section 4:
//!
//! ```text
//! capture callback -> ring -> audio worker:  echo cancellation -> noise suppression -> gain -> gate -> Opus -> packets out
//! packets in -> audio worker:  jitter buffer per track -> Opus decode or conceal -> mixers -> ring -> playback callback
//!                                                                         mixers -> far end of echo cancellation
//! ```
//!
//! | Module | What it holds |
//! |---|---|
//! | [`constants`] | Sample rate, frame sizes, bitrates, the volume and meter curves |
//! | [`level`] | Root mean square, the input meter, the level byte of the datagram, "recently audible" |
//! | [`codec`] | The Opus encoder and decoder, with their settings |
//! | [`denoise`] | Noise suppression, its verdict on speech, and what is heard while its network is not there |
//! | `deep_filter` | The network of the suppression: DeepFilterNet3, with the feature `denoise` |
//! | [`gate`] | Voice activity by level and by that verdict, with threshold and hold |
//! | [`echo`] | Echo cancellation: the seam between the two chains and the trait of a canceller |
//! | [`aec3`] | The canceller: AEC3 of WebRTC, through a port to Rust |
//! | [`gain`] | Automatic gain control of the microphone, with a limiter |
//! | [`jitter`] | The jitter buffer of one source, as pure sequence logic |
//! | [`mixer`] | One jitter buffer and decoder per source, mixed |
//! | [`capture`] | The capture chain: 10 ms blocks in, packets out |
//! | [`auxiliary`] | The sending side of the auxiliary (music) stream |
//! | [`playback`] | The playback chain: packets in, stereo frames out |
//! | [`sounds`] | The cues |
//! | [`ring`] | The lock-free queues between callbacks, worker and network |
//! | [`resample`] | Sample-rate conversion at the device edge |
//! | [`device`] | Devices behind a trait: `cpal`, AAudio on Android, the voice-processing unit on iOS, a null and a loopback device, switching |
//! | [`worker`] | The audio worker that drives the chains from the devices |
//! | [`stream_clock`] | Which moment of each watched stream is heard right now: what its pictures are timed by |
//! | [`diagnostics`] | What the jitter buffers did, per source, copied for a diagnostics view while somebody looks |
//! | [`clock`] | The monotonic clock the worker on its thread is stepped with |
//! | [`system_capture`] | The sound of the system, or of one process tree, for a shared screen or window: WASAPI process loopback |
//!
//! # Shape
//!
//! - **The chains are plain values.** [`capture::CaptureChain`] and
//!   [`playback::PlaybackChain`] own no device, thread or clock: blocks,
//!   packets and time are arguments. They run in tests exactly as they run
//!   in the client.
//! - **Device callbacks only move samples.** A callback copies between the
//!   device and a ring and bumps atomics: no allocation, no lock, no
//!   system call (`docs/architecture/02-target-architecture.md` section
//!   6). `device::cpal_backend` lists the two exceptions outside steady
//!   state.
//! - **One worker does the rest.** [`worker::AudioWorker`] is the only thread
//!   that touches the chains, so nothing in them is locked.
//! - **Per-frame work does not allocate** in this crate
//!   (`tests/no_alloc.rs`), with one exception: `tract`, which runs the
//!   network of the noise suppression ([`denoise`]). What else
//!   allocates, and when, is in the documentation of [`worker`], [`mixer`] and
//!   [`jitter`].
//! - **Everything is bounded**: the packets a source queues, the sources a
//!   mixer holds, every ring and queue, the cues that play at once. Each
//!   bound is a named constant next to what it bounds.
//! - **`unsafe` at the system's edge.** Devices, the codec and the rings come
//!   through safe interfaces of dependencies, and `unsafe` is an error
//!   everywhere but where no dependency wraps the system: the Windows and
//!   the macOS part of [`system_capture`], on macOS and iOS a thread of real
//!   time (`src/priority.rs`) and the permission for the microphone
//!   (`src/device/permission.rs`), on iOS the voice-processing unit and the
//!   audio session (`src/device/ios/`: `unit.rs`, `lanes.rs`,
//!   `av_session.rs`), and on Android the buffer AAudio gives a
//!   callback (`src/device/aaudio_backend.rs`). Every block there states the invariant
//!   it relies on.
//! - **Nothing from a peer, a file or the user panics.** Packets go
//!   through libopus, which may refuse them; sound files are parsed with
//!   every length checked; settings that are not numbers are ignored.
//!
//! # What a packet carries
//!
//! [`capture`] writes the capture timestamp, the end-of-talkspurt flag and the
//! level byte into every packet (`docs/architecture/03-protocol-v2.md` section
//! 6.1). The receive path does not read the end-of-talkspurt flag yet, and
//! reads the timestamp only where it says which clock it is on
//! (`AudioFlags::CAPTURE_CLOCK`, the sound of a shared screen): there it tells
//! which moment of the stream is heard ([`stream_clock`]), and the pictures
//! are shown by it. The jitter buffers decide nothing by it.
//!
//! # Not in this pass
//!
//! - **Echo cancellation that follows two clocks.** The canceller finds
//!   the delay between what is played and its echo and follows it, but a
//!   microphone and loudspeakers whose clocks differ (a USB microphone
//!   next to the sound card of the main board) make it let echo through
//!   in some seconds: `tests/echo.rs` measures how much. Nothing here
//!   measures the difference and corrects the reference for it.
//! - **A listening test.** Echo cancellation and automatic gain were
//!   tested on computed signals only (`tests/echo.rs`, [`gain`]), never
//!   on a microphone and loudspeakers in a room. Decision D-16
//!   (`docs/architecture/12-decisions.md`) is gated on that test, and
//!   D-32 records what was chosen until then.
//! - **A share's sound on a real device.** [`system_capture`] captures it,
//!   [`auxiliary`] with [`codec::EncoderConfig::STREAM`] sends it and the
//!   stream mix of [`playback`] ([`playback::MixKind::Stream`]) plays it. What
//!   a viewer's client hands to the speakers was measured on a real machine
//!   (`examples/capture_probe.rs`); how it sounds was judged by nobody.
//! - **iOS on a phone.** The backend for iOS (`device::ios`) was built and
//!   its rules were tested on computers. It has not run: no sound, echo,
//!   route or interruption of an iPhone was tried.
//! - **The voice-processing unit of macOS**, as an option instead of the
//!   software chain.
//! - **Discontinuous transmission** and jitter buffers that use
//!   timestamps.
//! - **What a device does after it took a sample.** The clock of a
//!   watched stream ([`stream_clock`]) says when a sample is handed to
//!   the output device. The device's own buffer and what lies behind it
//!   are not known here, so pictures timed by that clock lead the sound
//!   in the room by that much (a shared-mode device of Windows: about one
//!   of its periods, 10 ms).
//!
//! # Building
//!
//! libopus is built from C sources by a dependency of the `opus` crate:
//! that needs CMake and a C compiler. See [`codec`] for what the choice of
//! C compiler changes on Windows.
//!
//! The feature `aec3`, on by default, brings the echo canceller and its
//! dependency `sonora` (Rust only, nothing to build but Rust). Without it
//! the crate has no canceller, and turning echo cancellation on changes
//! nothing ([`echo::default_factory`]).
//!
//! The feature `denoise`, off by default, brings the network of the noise
//! suppression with its runtime, some 36 MB. The clients turn it on; a
//! program that links the crate and hears no microphone, such as
//! `partiesctl`, does not ([`mod@denoise`]).
//!
//! # Example
//!
//! One side talks, the other listens, with no device and no network:
//!
//! ```
//! use parties_audio::capture::CaptureChain;
//! use parties_audio::codec::ChannelLayout;
//! use parties_audio::constants::FRAME_SIZE;
//! use parties_audio::echo::EchoStage;
//! use parties_audio::playback::{MixKind, PlaybackChain};
//! use parties_proto::ids::TrackId;
//!
//! let mut talker = CaptureChain::new(TrackId(7))?;
//! // A loud tone opens the gate without help.
//! talker.set_denoise_enabled(false);
//! let mut listener = PlaybackChain::new(ChannelLayout::Mono);
//! // Echo cancellation is off: the seam between the chains carries nothing.
//! let mut echo = EchoStage::off();
//!
//! let mut heard = 0.0_f32;
//! let mut speakers = [0.0_f32; FRAME_SIZE * 2];
//! for block_index in 0..100u32 {
//!     // 10 ms of the microphone.
//!     let mut block = [0.0_f32; FRAME_SIZE];
//!     for (i, sample) in block.iter_mut().enumerate() {
//!         let n = (block_index as usize * FRAME_SIZE + i) as f32;
//!         *sample = 0.3 * (n * 0.04).sin();
//!     }
//!     let capture_time = block_index * FRAME_SIZE as u32;
//!     if let Some(packet) = talker.process(&mut block, capture_time, &mut echo).packet {
//!         // The network would carry `packet.header` and `packet.payload`.
//!         listener.push(MixKind::Voice, &packet.header, packet.payload);
//!     }
//!     // 10 ms for the speakers.
//!     let now_us = i64::from(block_index) * 10_000;
//!     listener.render(&mut speakers, now_us, &mut echo);
//!     heard += speakers.iter().map(|sample| sample * sample).sum::<f32>();
//! }
//! assert!(heard > 1.0);
//! # Ok::<(), parties_audio::codec::CodecError>(())
//! ```

#[cfg(feature = "aec3")]
pub mod aec3;
pub mod auxiliary;
pub mod capture;
pub mod clock;
pub mod codec;
pub mod constants;
#[cfg(feature = "denoise")]
pub mod deep_filter;
pub mod denoise;
pub mod device;
pub mod diagnostics;
pub mod echo;
pub mod gain;
pub mod gate;
pub mod jitter;
pub mod level;
pub mod mixer;
pub mod playback;
mod priority;
pub mod resample;
pub mod ring;
pub mod sounds;
pub mod stream_clock;
pub mod system_capture;
pub mod worker;

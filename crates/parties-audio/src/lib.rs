//! The client's voice path of Parties 2.0: from the microphone to audio
//! packets, and from audio packets to the speakers.
//!
//! This crate takes the place of `client/src/audio_engine.cpp`,
//! `voice_mixer.cpp` and `sound_player.cpp` of the C++ client
//! (`docs/rust-rewrite/10-migration-plan.md` section 4), in the shape
//! `docs/rust-rewrite/08-client-design.md` section 4 gives it:
//!
//! ```text
//! capture callback -> ring -> audio worker:  echo cancellation -> noise suppression -> gain -> gate -> Opus -> packets out
//! packets in -> audio worker:  jitter buffer per track -> Opus decode or conceal -> mixers -> ring -> playback callback
//!                                                                         mixers -> far end of echo cancellation
//! ```
//!
//! | Module | C++ unit | What it holds |
//! |---|---|---|
//! | [`constants`] | `common/include/parties/audio_common.h` | Sample rate, frame sizes, bitrates, the volume and meter curves |
//! | [`level`] | `audio_common.h`, `client/audio_activity.h` | Root mean square, the input meter, the level byte of the datagram, "recently audible" |
//! | [`codec`] | `common/src/codec.cpp` | The Opus encoder and decoder, set up as the C++ sets them up |
//! | [`denoise`] | RNNoise in `audio_engine.cpp` | Noise suppression with `nnnoiseless` |
//! | [`gate`] | the "VAD check" in `audio_engine.cpp` | Voice activity by level, with threshold and hold |
//! | [`echo`] | `client/echo_canceller.h` | Echo cancellation: the seam between the two chains and the trait of a canceller |
//! | [`aec3`] | speexdsp in `echo_canceller.cpp` | The canceller: AEC3 of WebRTC, through a port to Rust |
//! | [`gain`] | | Automatic gain control of the microphone, with a limiter |
//! | [`jitter`] | `VoiceMixer::push_packet`, `decode_frame` | The jitter buffer of one source, as pure sequence logic |
//! | [`mixer`] | `client/src/voice_mixer.cpp` | One jitter buffer and decoder per source, mixed |
//! | [`capture`] | `AudioEngine::process_capture` | The capture chain: 10 ms blocks in, packets out |
//! | [`auxiliary`] | `AudioEngine::push_secondary_pcm` | The sending side of the auxiliary (music) stream |
//! | [`playback`] | `AudioEngine::process_playback` | The playback chain: packets in, stereo frames out |
//! | [`sounds`] | `client/src/sound_player.cpp` | The cues |
//! | [`ring`] | | The lock-free queues between callbacks, worker and network |
//! | [`resample`] | (miniaudio did it) | Sample-rate conversion at the device edge |
//! | [`device`] | device handling in `audio_engine.cpp` | Devices behind a trait: `cpal`, a null and a loopback device, switching |
//! | [`worker`] | (the device callbacks did it) | The audio worker that drives the chains from the devices |
//! | [`stream_clock`] | | Which moment of each watched stream is heard right now: what its pictures are timed by |
//! | [`diagnostics`] | | What the jitter buffers did, per source, copied for a diagnostics view while somebody looks |
//! | [`clock`] | | The monotonic clock the worker on its thread is stepped with |
//! | [`system_capture`] | `client/src/windows/stream_audio_capture.cpp` | The sound of the system, or of one process tree, for a shared screen or window: WASAPI process loopback |
//!
//! # Shape
//!
//! - **The chains are plain values.** [`capture::CaptureChain`] and
//!   [`playback::PlaybackChain`] own no device, thread or clock: blocks,
//!   packets and time are arguments. They run in tests exactly as they run
//!   in the client.
//! - **Device callbacks only move samples.** A callback copies between the
//!   device and a ring and bumps atomics: no allocation, no lock, no
//!   system call (`docs/rust-rewrite/02-target-architecture.md` section
//!   6). [`device::cpal_backend`] lists the two exceptions outside steady
//!   state.
//! - **One worker does the rest.** [`worker::AudioWorker`] is the only
//!   thread that touches the chains, so nothing in them is locked. The C++
//!   ran all of it inside the callbacks, behind mutexes.
//! - **Per-frame work does not allocate** in this crate
//!   (`tests/no_alloc.rs`). What allocates, and when, is in the
//!   documentation of [`worker`], [`mixer`] and [`jitter`].
//! - **Everything is bounded**: the packets a source queues, the sources a
//!   mixer holds, every ring and queue, the cues that play at once. Each
//!   bound is a named constant next to what it bounds.
//! - **`unsafe` in two places.** Devices, the codec and the rings come
//!   through safe interfaces of dependencies, and `unsafe` is an error
//!   everywhere but in the Windows part of [`system_capture`]
//!   (`src/system_capture/windows.rs`), which calls WASAPI process
//!   loopback directly, and in the macOS part of `src/priority.rs`, which
//!   asks for a thread of real time: no dependency wraps either. Every
//!   block there states the invariant it relies on.
//! - **Nothing from a peer, a file or the user panics.** Packets go
//!   through libopus, which may refuse them; sound files are parsed with
//!   every length checked; settings that are not numbers are ignored.
//!
//! # What is ported and what is new
//!
//! The mixer with its jitter buffers, the gate, the Opus settings, the
//! volume curves, the levels and the cues are ports: the same constants
//! under their C++ names, the same decisions, and the C++ tests carried
//! over under the names of their functions (`tests/voice_loss.rs`,
//! `tests/aux_stream.rs`). Each module lists
//! where it leaves the C++, and why.
//!
//! New are the device layer, the worker, the rings, the sample-rate
//! converter, automatic gain control of the microphone, the echo canceller
//! (the C++ used the one of speexdsp; this one is AEC3), and what protocol
//! 2.0 adds to a packet
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.1): the capture
//! timestamp, the end-of-talkspurt flag and the level byte, all written by
//! [`capture`]. The receive path does not read the end-of-talkspurt flag
//! yet, and reads the timestamp only where it says which clock it is on
//! (`AudioFlags::CAPTURE_CLOCK`, the sound of a shared screen): there it
//! tells which moment of the stream is heard ([`stream_clock`]), and the
//! pictures are shown by it. The jitter buffers decide nothing by it.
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
//!   (`docs/rust-rewrite/12-decisions.md`) is gated on that test, and
//!   D-32 records what was chosen until then.
//! - **Voice detection by speech probability**
//!   (`docs/rust-rewrite/08-client-design.md` section 4). The gate works
//!   on the level, like the C++; the probability is reported next to it.
//! - **A share's sound on a real device.** [`system_capture`] captures it
//!   (`stream_audio_capture` in the C++), [`auxiliary`] with
//!   [`codec::EncoderConfig::STREAM`] sends it and the stream mix of
//!   [`playback`] ([`playback::MixKind::Stream`]) plays it. What a viewer's
//!   client hands to the speakers was measured on a real machine
//!   (`examples/capture_probe.rs`); how it sounds was judged by nobody.
//! - **iOS and macOS specifics**: the system voice-processing unit, the
//!   audio session, interruptions and routes. `cpal` builds for both, but
//!   only Windows was run.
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

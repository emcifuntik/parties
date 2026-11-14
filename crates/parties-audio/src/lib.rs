//! The client's voice path of Parties 2.0: from the microphone to audio
//! packets, and from audio packets to the speakers.
//!
//! This crate takes the place of `client/src/audio_engine.cpp`,
//! `voice_mixer.cpp` and `sound_player.cpp` of the C++ client
//! (`docs/rust-rewrite/10-migration-plan.md` section 4), in the shape
//! `docs/rust-rewrite/08-client-design.md` section 4 gives it:
//!
//! ```text
//! capture callback -> ring -> audio worker:  echo hook -> noise suppression -> gate -> Opus -> packets out
//! packets in -> audio worker:  jitter buffer per track -> Opus decode or conceal -> mixers -> ring -> playback callback
//! ```
//!
//! | Module | C++ unit | What it holds |
//! |---|---|---|
//! | [`constants`] | `common/include/parties/audio_common.h` | Sample rate, frame sizes, bitrates, the volume and meter curves |
//! | [`level`] | `audio_common.h`, `client/audio_activity.h` | Root mean square, the input meter, the level byte of the datagram, "recently audible" |
//! | [`codec`] | `common/src/codec.cpp` | The Opus encoder and decoder, set up as the C++ sets them up |
//! | [`denoise`] | RNNoise in `audio_engine.cpp` | Noise suppression with `nnnoiseless` |
//! | [`gate`] | the "VAD check" in `audio_engine.cpp` | Voice activity by level, with threshold and hold |
//! | [`echo`] | `client/echo_canceller.h` | The hook for echo cancellation; it does nothing yet |
//! | [`jitter`] | `VoiceMixer::push_packet`, `decode_frame` | The jitter buffer of one source, as pure sequence logic |
//! | [`mixer`] | `client/src/voice_mixer.cpp` | One jitter buffer and decoder per source, mixed |
//! | [`capture`] | `AudioEngine::process_capture` | The capture chain: 10 ms blocks in, packets out |
//! | [`auxiliary`] | `AudioEngine::push_secondary_pcm` | The sending side of the auxiliary (music) stream |
//! | [`playback`] | `AudioEngine::process_playback` | The playback chain: packets in, stereo frames out |
//! | [`sounds`] | `client/src/sound_player.cpp` | The cues |
//! | [`ring`] | | The lock-free queues between callbacks, worker and network |
//! | [`resample`] | (miniaudio did it) | Sample-rate conversion at the device edge |
//! | [`device`] | device handling in `audio_engine.cpp` | Devices behind a trait: `cpal`, a null and a loopback device, selection, switching |
//! | [`worker`] | (the device callbacks did it) | The audio worker that drives the chains from the devices |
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
//! - **No `unsafe`.** Devices, the codec, thread priority and the rings
//!   come through safe interfaces of dependencies.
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
//! `tests/aux_stream.rs`, `tests/device_selection.rs`). Each module lists
//! where it leaves the C++, and why.
//!
//! New are the device layer, the worker, the rings, the sample-rate
//! converter, and what protocol 2.0 adds to a packet
//! (`docs/rust-rewrite/03-protocol-v2.md` section 6.1): the capture
//! timestamp, the end-of-talkspurt flag and the level byte, all written by
//! [`capture`]. The receive path does not read the timestamp or the flag
//! yet.
//!
//! # Not in this pass
//!
//! - **Echo cancellation and automatic gain.** They wait for the listening
//!   test of decision D-16 (`docs/rust-rewrite/12-decisions.md`). The hook
//!   is [`echo`].
//! - **Voice detection by speech probability**
//!   (`docs/rust-rewrite/08-client-design.md` section 4). The gate works
//!   on the level, like the C++; the probability is reported next to it.
//! - **The sound of a shared window or screen**: capturing it and playing
//!   it (`stream_audio_*` in the C++) come with the video work.
//! - **iOS and macOS specifics**: the system voice-processing unit, the
//!   audio session, interruptions and routes. `cpal` builds for both, but
//!   only Windows was run.
//! - **Discontinuous transmission** and a receive path that uses
//!   timestamps.
//!
//! # Building
//!
//! libopus is built from C sources by a dependency of the `opus` crate:
//! that needs CMake and a C compiler. See [`codec`] for what the choice of
//! C compiler changes on Windows.
//!
//! # Example
//!
//! One side talks, the other listens, with no device and no network:
//!
//! ```
//! use parties_audio::capture::CaptureChain;
//! use parties_audio::codec::ChannelLayout;
//! use parties_audio::constants::FRAME_SIZE;
//! use parties_audio::echo::NoEchoCanceller;
//! use parties_audio::playback::{MixKind, PlaybackChain};
//! use parties_proto::ids::TrackId;
//!
//! let mut talker = CaptureChain::new(TrackId(7))?;
//! // A loud tone opens the gate without help.
//! talker.set_denoise_enabled(false);
//! let mut listener = PlaybackChain::new(ChannelLayout::Mono);
//! let mut echo = NoEchoCanceller;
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

pub mod auxiliary;
pub mod capture;
pub mod codec;
pub mod constants;
pub mod denoise;
pub mod device;
pub mod echo;
pub mod gate;
pub mod jitter;
pub mod level;
pub mod mixer;
pub mod playback;
pub mod resample;
pub mod ring;
pub mod sounds;
pub mod worker;

//! The per-frame path does not allocate
//! (`docs/architecture/02-target-architecture.md` section 10, memory rule
//! 2; `docs/architecture/08-client-design.md` section 9: "Allocations per
//! audio or video frame in steady state: zero").
//!
//! The allocator of this test binary is `assert_no_alloc`'s: inside
//! `assert_no_alloc(..)` it counts every allocation and every release the
//! thread makes. Each test warms its subject up (the first packet of a
//! track creates a decoder, for one), then runs the steady state inside
//! such a region and requires a count of zero.
//!
//! What this sees: every allocation made through Rust's global allocator,
//! which is all of this crate, `tract`, `rtrb` and the `opus`
//! wrapper. What it does not see: `malloc` calls inside libopus, which is
//! C. libopus allocates when an encoder or decoder is created and, in the
//! build described in `parties_audio::codec`, a scratch buffer on first
//! use. Whether its encode and decode calls allocate was not measured
//! here: its design keeps their temporaries on the stack or in that
//! scratch buffer.
//!
//! # The exception
//!
//! `tract`, which runs the network of the noise suppression, makes the
//! tensors between the operations of the model anew for every block and frees
//! them within it: on x86-64 260 allocations and as many releases of a few
//! hundred bytes to 24 KB, the same every time. Its interface has no way to give
//! it the memory. It is accepted because the time is part of what was measured
//! for the network (`docs/spikes/007-deep-filter-net.md`) and because this
//! runs on the audio worker, not in the callback of a device. The tests of the
//! other stages switch the suppression off;
//! [`with_noise_suppression_only_the_network_allocates`] holds the chain to
//! exactly what the network alone does.
//!
//! The echo canceller is Rust (`sonora`), so all of it is seen. It
//! allocates when it is built, and once more when the two loudspeakers
//! first play different things; the tests here warm it up past both.
//!
//! The counting needs debug assertions, which `cargo test` has.
#![cfg(debug_assertions)]

mod common;

use std::sync::Arc;

use assert_no_alloc::{AllocDisabler, assert_no_alloc, reset_violation_count, violation_count};
use common::{encode_all, make_reference};
use parties_audio::auxiliary::AuxSendChain;
use parties_audio::capture::CaptureChain;
use parties_audio::codec::ChannelLayout;
use parties_audio::constants::{FRAME_SIZE, OPUS_FRAME_SIZE};
use parties_audio::deep_filter::DeepFilter;
use parties_audio::denoise::Denoiser;
use parties_audio::device::manager::{CaptureEnd, PlaybackEnd};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{AudioBackend, DeviceChoice};
use parties_audio::echo::EchoStage;
use parties_audio::jitter::JitterBuffer;
use parties_audio::playback::{MixKind, PlaybackChain};
use parties_audio::resample::Resampler;
use parties_audio::ring::{AudioPacket, sample_ring};
use parties_audio::sounds::{Cue, SoundBank};
use parties_audio::worker::{Command, IncomingPacket, WorkerConfig, WorkerCore};
use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

/// Far more than the network allocates and releases for one block: that was
/// 520 on one processor with x86-64 and the version of `tract` of 2026-12.
/// `tract` chooses its kernels by the processor, so another one may count
/// otherwise; this only finds an operation that allocates in a loop.
const FAR_TOO_MANY_PER_BLOCK: u32 = 5_000;

#[global_allocator]
static ALLOCATOR: AllocDisabler = AllocDisabler;

/// Runs `steady` and returns how many allocations and releases it made.
fn allocations_in(steady: impl FnOnce()) -> u32 {
    reset_violation_count();
    assert_no_alloc(steady);
    violation_count()
}

fn header(track: u32, seq: u16) -> AudioHeader {
    AudioHeader {
        track: TrackId(track),
        seq,
        timestamp: u32::from(seq) * OPUS_FRAME_SIZE as u32,
        flags: AudioFlags::EMPTY,
        level: 20,
    }
}

/// The check checks: an allocation inside the region is counted.
#[test]
fn the_counter_sees_an_allocation() {
    let count = allocations_in(|| {
        let boxed = std::hint::black_box(Box::new([0u8; 64]));
        drop(boxed);
    });
    assert!(count >= 1, "an allocation and a release went unseen");
    assert_eq!(allocations_in(|| {}), 0);
}

#[test]
fn the_capture_chain_does_not_allocate_per_block() {
    let blocks: Vec<[f32; FRAME_SIZE]> = make_reference(120)
        .iter()
        .flat_map(|frame| {
            let (first, second) = frame.split_at(FRAME_SIZE);
            [
                <[f32; FRAME_SIZE]>::try_from(first).expect("half a frame"),
                <[f32; FRAME_SIZE]>::try_from(second).expect("half a frame"),
            ]
        })
        .collect();
    let mut chain = CaptureChain::new(TrackId(1)).expect("the capture chain");
    chain.set_denoise_enabled(false);
    let mut echo = EchoStage::off();
    let mut scratch = blocks.clone();
    // Warm up: the first blocks of the encoder.
    for (index, block) in scratch.iter_mut().take(20).enumerate() {
        chain.process(block, (index * FRAME_SIZE) as u32, &mut echo);
    }
    let mut packets = 0;
    let count = allocations_in(|| {
        for (index, block) in scratch.iter_mut().enumerate().skip(20) {
            // Mute for a while in the middle, and change settings: none
            // of it may allocate.
            if index == 100 {
                chain.set_muted(true);
            }
            if index == 120 {
                chain.set_muted(false);
                chain.gate_mut().set_threshold(0.2);
            }
            let outcome = chain.process(block, (index * FRAME_SIZE) as u32, &mut echo);
            packets += usize::from(outcome.packet.is_some());
        }
    });
    assert!(packets > 80, "{packets} packets");
    assert_eq!(count, 0, "the capture chain allocated");
}

/// The blocks of [`make_reference`], 10 ms each.
fn reference_blocks(frames: usize) -> Vec<[f32; FRAME_SIZE]> {
    let samples = make_reference(frames).concat();
    samples.as_chunks::<FRAME_SIZE>().0.to_vec()
}

/// What the network does for one block is always the same, and nothing else
/// in the chain allocates: not the filter around it, not the gate that
/// opens a packet back, not a mute or a switch.
#[test]
fn with_noise_suppression_only_the_network_allocates() {
    let blocks = reference_blocks(120);
    let mut network = DeepFilter::new().expect("the model");
    let mut of_the_network = |mut block: [f32; FRAME_SIZE]| {
        allocations_in(|| {
            network.process(&mut block).expect("a frame");
        })
    };
    // The first blocks make the state of the model.
    for &block in &blocks[..20] {
        of_the_network(block);
    }
    let per_block = of_the_network(blocks[20]);
    for &block in &blocks[21..] {
        assert_eq!(of_the_network(block), per_block);
    }
    assert!(
        per_block < FAR_TOO_MANY_PER_BLOCK,
        "{per_block} for one block"
    );

    let denoiser = Denoiser::loaded().expect("the model");
    let mut chain = CaptureChain::with_denoiser(TrackId(1), denoiser).expect("the chain");
    chain.set_automatic_gain(true);
    let mut echo = EchoStage::off();
    let mut step = |chain: &mut CaptureChain, index: usize| {
        let mut block = blocks[index];
        chain.process(&mut block, (index * FRAME_SIZE) as u32, &mut echo);
    };
    for index in 0..20 {
        step(&mut chain, index);
    }
    let count = allocations_in(|| {
        for index in 20..240 {
            match index {
                100 => chain.set_muted(true),
                120 => chain.set_muted(false),
                140 => chain.set_denoise_enabled(false),
                160 => chain.set_denoise_enabled(true),
                _ => {}
            }
            step(&mut chain, index);
        }
    });
    // Not while muted and not while switched off.
    assert_eq!(count, per_block * (220 - 20 - 20));
}

/// The two stages that are off in a new chain, switched on: automatic
/// gain in the capture chain, and the echo canceller between the chains,
/// fed with a far end whose two sides differ.
#[test]
fn automatic_gain_and_echo_cancellation_do_not_allocate_per_block() {
    let blocks: Vec<[f32; FRAME_SIZE]> = make_reference(700)
        .iter()
        .flat_map(|frame| {
            let (first, second) = frame.split_at(FRAME_SIZE);
            [
                <[f32; FRAME_SIZE]>::try_from(first).expect("half a frame"),
                <[f32; FRAME_SIZE]>::try_from(second).expect("half a frame"),
            ]
        })
        .collect();
    let mut chain = CaptureChain::new(TrackId(1)).expect("the capture chain");
    chain.set_denoise_enabled(false);
    chain.set_automatic_gain(true);
    chain.set_input_gain(0.8);
    // Everything is encoded, whatever the canceller leaves of it.
    chain.gate_mut().set_enabled(false);
    let mut echo = EchoStage::new(parties_audio::echo::default_factory());
    // Without the feature `aec3` there is no canceller, and the test
    // covers the gain alone.
    let cancelling = echo.set_enabled(true);
    assert_eq!(cancelling, cfg!(feature = "aec3"));

    let mut far = [0.0_f32; FRAME_SIZE * 2];
    let mut run = |range: core::ops::Range<usize>, chain: &mut CaptureChain| {
        let mut packets = 0;
        for index in range {
            // The far end: the signal on the left, half of it on the
            // right. The microphone: the far end of 30 ms ago, and the
            // talker.
            for (frame, &sample) in far.chunks_exact_mut(2).zip(&blocks[index]) {
                frame[0] = sample;
                frame[1] = 0.5 * sample;
            }
            echo.push_far_end(&far);
            let mut block = blocks[index - 3];
            for (sample, &talker) in block.iter_mut().zip(&blocks[(index * 7) % 1_000]) {
                *sample = 0.3 * *sample + 0.2 * talker;
            }
            let outcome = chain.process(&mut block, (index * FRAME_SIZE) as u32, &mut echo);
            packets += usize::from(outcome.packet.is_some());
        }
        packets
    };
    // Warm up for six seconds: the canceller rebuilds itself for two
    // channels when it hears that the sides differ, and lets go of a
    // buffer four seconds after that.
    run(3..603, &mut chain);
    let mut packets = 0;
    let count = allocations_in(|| {
        packets = run(603..1_400, &mut chain);
    });
    assert!(packets > 100, "{packets} packets");
    assert!(chain.automatic_gain_db().is_some());
    assert_eq!(count, 0, "automatic gain or the echo canceller allocated");
}

#[test]
fn the_playback_chain_does_not_allocate_per_block() {
    let (packets, _) = encode_all(&make_reference(300));
    let mut chain = PlaybackChain::new(ChannelLayout::Stereo);
    chain.set_normalize(true, 0.8);
    let mut echo = EchoStage::off();
    let mut output = [0.0_f32; FRAME_SIZE * 2];
    // Warm up: the first packet of each of three voice tracks and one
    // auxiliary track creates its decoder and buffers.
    for packet in packets.iter().take(10) {
        for track in 1..=3 {
            chain.push(MixKind::Voice, &header(track, packet.seq), &packet.bytes);
        }
        chain.push(MixKind::Aux, &header(9, packet.seq), &packet.bytes);
        chain.render(&mut output, 0, &mut echo);
        chain.render(&mut output, 0, &mut echo);
    }
    chain
        .voice_mut()
        .set_track_compression(TrackId(2), true, 0.7);

    let count = allocations_in(|| {
        for packet in packets.iter().skip(10) {
            let seq = packet.seq;
            // Track 1 is clean, track 2 loses every seventh packet, track
            // 3 gets every packet twice and loses bursts.
            chain.push(MixKind::Voice, &header(1, seq), &packet.bytes);
            if seq % 7 != 0 {
                chain.push(MixKind::Voice, &header(2, seq), &packet.bytes);
            }
            if !matches!(seq % 40, 10..=14) {
                chain.push(MixKind::Voice, &header(3, seq), &packet.bytes);
                chain.push(MixKind::Voice, &header(3, seq), &packet.bytes);
            }
            chain.push(MixKind::Aux, &header(9, seq), &packet.bytes);
            if seq == 150 {
                chain.set_deafened(true);
            }
            if seq == 170 {
                chain.set_deafened(false);
                chain.voice_mut().set_track_volume(TrackId(1), 1.5);
                chain.aux_mut().set_master_volume(0.5);
            }
            let now_us = i64::from(seq) * 20_000;
            chain.render(&mut output, now_us, &mut echo);
            chain.render(&mut output, now_us + 10_000, &mut echo);
            chain.voice_mut().activity_changes(now_us, |_, _| {});
        }
    });
    let stats = chain.voice().decode_stats();
    assert!(
        stats.normal > 500 && stats.fec > 10 && stats.plc > 10,
        "{stats:?}"
    );
    assert_eq!(count, 0, "the playback chain allocated");
}

#[test]
fn the_jitter_buffer_never_allocates_after_it_is_made() {
    let mut buffer = JitterBuffer::new();
    let payload = [7u8; 1000];
    let count = allocations_in(|| {
        let mut state = 99u32;
        for step in 0..20_000u32 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let seq = (step / 2).wrapping_add(state >> 28) as u16;
            buffer.push(seq, &payload[..(state >> 22) as usize % 1001]);
            if state & 0x100 != 0 {
                std::hint::black_box(buffer.next_frame());
            }
        }
    });
    assert!(buffer.stats().normal > 1_000);
    assert_eq!(count, 0, "the jitter buffer allocated");
}

#[test]
fn rings_and_the_converter_do_not_allocate() {
    let (mut producer, mut consumer) = sample_ring(4_800);
    let mut resampler = Resampler::new(44_100, 48_000, 1).expect("rates in range");
    let input = [0.25_f32; 441];
    let mut converted = [0.0_f32; 1_024];
    let mut read = [0.0_f32; 480];
    let count = allocations_in(|| {
        for _ in 0..500 {
            producer.write(&input);
            let got = consumer.read(&mut read);
            let (_, produced) = resampler.process(&read[..got], &mut converted);
            std::hint::black_box(produced);
            producer.write_from_iter(64, input.iter().copied());
            consumer.read_stereo_frames(32, |_, left, right| {
                std::hint::black_box(left + right);
            });
        }
    });
    assert_eq!(count, 0, "a ring or the converter allocated");
}

#[test]
fn cues_and_the_auxiliary_sender_do_not_allocate() {
    let bank = Arc::new(SoundBank::embedded().expect("the cues"));
    let mut chain = PlaybackChain::new(ChannelLayout::Mono).with_cues(bank);
    let mut aux = AuxSendChain::new(TrackId(3), ChannelLayout::Stereo).expect("the encoder");
    let mut echo = EchoStage::off();
    let mut output = [0.0_f32; FRAME_SIZE * 2];
    let music = [0.1_f32; 700];
    let mut sent = 0;
    let count = allocations_in(|| {
        for round in 0..300 {
            if round % 50 == 0
                && let Some(cues) = chain.cues_mut()
            {
                cues.play(Cue::UserJoined);
                cues.play(Cue::Mute);
            }
            chain.render(&mut output, 0, &mut echo);
            aux.push(&music, 0, |packet| sent += packet.payload.len());
        }
    });
    assert!(sent > 0);
    assert_eq!(count, 0, "the cues or the auxiliary sender allocated");
}

/// The worker between two virtual devices: a step in steady state does
/// not allocate, with packets going out and coming in.
#[test]
fn a_step_of_the_worker_does_not_allocate() {
    steady_steps_of_the_worker(false);
}

/// The same with echo cancellation and automatic gain switched on.
#[test]
fn a_step_of_the_worker_with_every_stage_on_does_not_allocate() {
    steady_steps_of_the_worker(true);
}

fn steady_steps_of_the_worker(every_stage: bool) {
    let mut backend = VirtualBackend::null();
    let mut capture = backend
        .open_capture(&DeviceChoice::Default)
        .expect("capture");
    let mut playback = backend
        .open_playback(&DeviceChoice::Default)
        .expect("playback");
    capture.stream.start().expect("start");
    playback.stream.start().expect("start");
    let speech: Vec<f32> = make_reference(700).concat();
    assert_eq!(backend.feed_capture(&speech), speech.len());

    let (mut core, mut handles) = WorkerCore::new(WorkerConfig::new(TrackId(1))).expect("worker");
    let suppression_off = Command::SetDenoise(false);
    handles
        .commands
        .push(suppression_off)
        .expect("room for a command");
    if every_stage {
        for command in [
            Command::SetEchoCancellation(true),
            Command::SetAutomaticGain(true),
            Command::SetInputGain(1.5),
        ] {
            handles.commands.push(command).expect("room for a command");
        }
    }
    handles
        .commands
        .push(Command::SetCapture(Some(CaptureEnd {
            samples: capture.samples,
            sample_rate: capture.sample_rate,
        })))
        .expect("room for a command");
    handles
        .commands
        .push(Command::SetPlayback(Some(PlaybackEnd {
            samples: playback.samples,
            sample_rate: playback.sample_rate,
            period_frames: playback.period_frames,
        })))
        .expect("room for a command");

    // Warm up: the devices are taken, the first packets come back in and
    // create their source.
    let mut now_us = 0;
    let mut round = |core: &mut WorkerCore, handles: &mut parties_audio::worker::WorkerHandles| {
        backend.advance(96);
        now_us += 2_000;
        // What was sent comes straight back as another member's voice.
        while let Some(packet) = handles.outgoing.pop() {
            let mut header = packet.header;
            header.track = TrackId(77);
            let echoed = AudioPacket::new(header, packet.payload()).expect("a packet");
            let _ = handles.incoming.push(IncomingPacket {
                kind: MixKind::Voice,
                packet: echoed,
            });
        }
        while handles.events.pop().is_some() {}
        reset_violation_count();
        assert_no_alloc(|| core.step(now_us));
        violation_count()
    };
    // With the canceller: six seconds, see the test of the chain above.
    for _ in 0..if every_stage { 3_000 } else { 500 } {
        round(&mut core, &mut handles);
    }
    assert_eq!(
        handles.shared.echo_active(),
        every_stage && cfg!(feature = "aec3")
    );
    let sent_before = handles.shared.packets_sent();
    let mut count = 0;
    for _ in 0..2_000 {
        count += round(&mut core, &mut handles);
    }
    assert!(
        handles.shared.packets_sent() > sent_before + 150,
        "packets kept going out"
    );
    assert!(core.playback().voice().decode_stats().normal > 150);
    assert_eq!(count, 0, "a step of the worker allocated");
}

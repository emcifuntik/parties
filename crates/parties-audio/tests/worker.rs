//! The audio worker against the virtual devices: step by step with
//! simulated time, and once on its own thread in real time.

mod common;

use std::time::{Duration, Instant};

use common::{Packet, encode_all, energy, make_reference};
use parties_audio::constants::{FRAME_SIZE, OPUS_FRAME_SIZE};
use parties_audio::denoise::DELAY;
use parties_audio::device::manager::{DeviceManager, Switch};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{DeviceChoice, Direction};
use parties_audio::playback::MixKind;
use parties_audio::ring::AudioPacket;
use parties_audio::sounds::{Cue, SoundBank};
use parties_audio::worker::{
    AudioWorker, Command, IncomingPacket, WorkerConfig, WorkerCore, WorkerEvent, WorkerHandles,
};
use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

const MIC: TrackId = TrackId(1);
const OTHER: TrackId = TrackId(50);

/// A worker with both streams of `backend` open and started.
fn connect(
    backend: &VirtualBackend,
    config: WorkerConfig,
) -> (WorkerCore, WorkerHandles, DeviceManager<VirtualBackend>) {
    let mut manager = DeviceManager::new(backend.clone());
    let Switch::Switched(capture) = manager.switch_capture(DeviceChoice::Default) else {
        panic!("the capture device opens");
    };
    let Switch::Switched(playback) = manager.switch_playback(DeviceChoice::Default) else {
        panic!("the playback device opens");
    };
    manager.start().expect("the streams start");
    let (core, mut handles) = WorkerCore::new(config).expect("the worker");
    tell(&mut handles, Command::SetCapture(Some(capture)));
    tell(&mut handles, Command::SetPlayback(Some(playback)));
    (core, handles, manager)
}

/// Lets `ms` milliseconds pass: the devices run at `rate` and the worker
/// steps every 2 ms. What the worker sends is taken off its queue as the
/// network would, and appended to `sent`.
fn run_for(
    backend: &VirtualBackend,
    core: &mut WorkerCore,
    handles: &mut WorkerHandles,
    sent: &mut Vec<AudioPacket>,
    now_us: &mut i64,
    ms: usize,
    rate: u32,
) {
    let mut advanced = 0;
    for step in 1..=ms / 2 {
        let due = step * 2 * rate as usize / 1_000;
        backend.advance(due - advanced);
        advanced = due;
        *now_us += 2_000;
        core.step(*now_us);
        while let Some(packet) = handles.outgoing.pop() {
            sent.push(packet);
        }
    }
}

fn tell(handles: &mut WorkerHandles, command: Command) {
    handles.commands.push(command).expect("room for a command");
}

fn speech(frames: usize) -> Vec<f32> {
    make_reference(frames).concat()
}

fn header(track: TrackId, seq: u16) -> AudioHeader {
    AudioHeader {
        track,
        seq,
        timestamp: u32::from(seq) * OPUS_FRAME_SIZE as u32,
        flags: AudioFlags::EMPTY,
        level: 20,
    }
}

fn incoming(track: TrackId, packet: &Packet) -> IncomingPacket {
    IncomingPacket {
        kind: MixKind::Voice,
        packet: AudioPacket::new(header(track, packet.seq), &packet.bytes).expect("a packet"),
    }
}

fn drain_events(handles: &mut WorkerHandles) -> Vec<WorkerEvent> {
    std::iter::from_fn(|| handles.events.pop()).collect()
}

#[test]
fn the_microphone_becomes_packets() {
    let backend = VirtualBackend::null();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    // This speech is a computed one, for a gate that goes by level.
    tell(&mut handles, Command::SetDenoise(false));
    backend.feed_capture(&speech(100));
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        2_000,
        48_000,
    );

    let packets = std::mem::take(&mut sent);
    // 2 s of speech: 100 packets, less what the gate needs to open, and
    // none after the speech and the hold of the gate.
    assert!(
        (95..=100).contains(&packets.len()),
        "{} packets",
        packets.len()
    );
    for (index, packet) in packets.iter().enumerate() {
        assert_eq!(packet.header.track, MIC);
        assert_eq!(usize::from(packet.header.seq), index);
        assert_eq!(packet.header.timestamp % FRAME_SIZE as u32, 0);
        assert!(!packet.payload().is_empty());
        assert!(packet.header.level < 60, "level {}", packet.header.level);
    }
    // Timestamps are capture time: 960 apart while speech runs.
    for pair in packets.windows(2) {
        assert_eq!(
            pair[1]
                .header
                .timestamp
                .wrapping_sub(pair[0].header.timestamp),
            OPUS_FRAME_SIZE as u32
        );
    }
    assert_eq!(handles.shared.packets_sent(), packets.len() as u64);
    assert_eq!(handles.shared.capture_blocks(), 200);
    assert_eq!(core.capture().stats().blocks, 200);
    let events = drain_events(&mut handles);
    assert_eq!(events.first(), Some(&WorkerEvent::Transmitting(true)));
    assert!(handles.shared.transmitting());
    assert!(handles.shared.input_level().rms > 0.0);

    // The speech is over; after the hold the worker stops sending.
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        1_000,
        48_000,
    );
    let after = std::mem::take(&mut sent);
    assert!(
        after.len() <= 16,
        "{} packets after the speech",
        after.len()
    );
    assert!(
        after
            .last()
            .is_some_and(|packet| packet.header.flags.contains(AudioFlags::END_OF_TALKSPURT))
    );
    assert!(!handles.shared.transmitting());
    assert_eq!(
        drain_events(&mut handles),
        [WorkerEvent::Transmitting(false)]
    );
    assert!(handles.shared.input_level().rms < 1e-4);
}

#[test]
fn packets_become_sound_at_the_speakers() {
    let backend = VirtualBackend::null();
    backend.record_playback(true);
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let (packets, _) = encode_all(&make_reference(100));
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    for packet in &packets {
        handles
            .incoming
            .push(incoming(OTHER, packet))
            .expect("room for a packet");
        run_for(
            &backend,
            &mut core,
            &mut handles,
            &mut sent,
            &mut now_us,
            20,
            48_000,
        );
    }
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        1_000,
        48_000,
    );

    let played = backend.take_played();
    // 3 s of device time, in stereo.
    assert_eq!(played.len(), 3 * 48_000 * 2);
    for frame in played.chunks_exact(2) {
        assert_eq!(frame[0], frame[1]);
    }
    let left: Vec<f32> = played.chunks_exact(2).map(|frame| frame[0]).collect();
    // The reference is 100 frames of a signal with an energy of about 24
    // per frame; the voice mix adds 6 dB.
    let total = energy(&left);
    assert!(
        (2_000.0..12_000.0).contains(&total),
        "played energy {total}"
    );
    // The end of the recording is silence: the stream is over.
    assert_eq!(energy(&left[left.len() - 24_000..]), 0.0);

    let stats = core.playback().voice().decode_stats();
    assert_eq!((stats.normal, stats.fec, stats.resync), (100, 0, 0));
    assert_eq!(
        drain_events(&mut handles),
        [
            WorkerEvent::TrackCreated {
                kind: MixKind::Voice,
                track: OTHER
            },
            WorkerEvent::Speaking {
                kind: MixKind::Voice,
                track: OTHER,
                speaking: true
            },
            WorkerEvent::Speaking {
                kind: MixKind::Voice,
                track: OTHER,
                speaking: false
            },
        ]
    );
    // Rendering follows the device: 3 s are 300 blocks, and the fill the
    // worker keeps ahead.
    let blocks = handles.shared.playback_blocks();
    assert!((300..=303).contains(&blocks), "{blocks} blocks rendered");
}

#[test]
fn commands_reach_the_chains() {
    let backend = VirtualBackend::null();
    backend.record_playback(true);
    let bank = std::sync::Arc::new(SoundBank::embedded().expect("the cues"));
    let mut config = WorkerConfig::new(MIC);
    config.cues = Some(bank);
    let (mut core, mut handles, _manager) = connect(&backend, config);
    backend.feed_capture(&speech(200));
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();

    // Muted: nothing is sent, the meter is at zero.
    handles
        .commands
        .push(Command::SetMuted(true))
        .expect("room");
    handles
        .commands
        .push(Command::SetTrack(TrackId(9)))
        .expect("room");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        500,
        48_000,
    );
    assert!(sent.is_empty());
    assert_eq!(handles.shared.input_level().rms, 0.0);

    // Unmuted, without the gate: everything is sent, on the new track.
    handles
        .commands
        .push(Command::SetMuted(false))
        .expect("room");
    handles
        .commands
        .push(Command::SetVoiceActivation {
            enabled: false,
            threshold: 0.4,
        })
        .expect("room");
    tell(&mut handles, Command::SetDenoise(false));
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        500,
        48_000,
    );
    let unmuted = std::mem::take(&mut sent);
    assert_eq!(unmuted.len(), 25);
    assert!(
        unmuted
            .iter()
            .all(|packet| packet.header.track == TrackId(9))
    );
    assert_eq!(unmuted[0].header.seq, 0);
    // The capture clock ran while muted.
    assert_eq!(unmuted[0].header.timestamp, 24_000);

    // A cue is heard; nothing else is playing.
    assert_eq!(energy(&backend.take_played()), 0.0);
    handles
        .commands
        .push(Command::PlayCue(Cue::Deafen))
        .expect("room");
    handles
        .commands
        .push(Command::SetCueVolume(1.0))
        .expect("room");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        200,
        48_000,
    );
    assert!(energy(&backend.take_played()) > 0.1);

    // Volumes, compression and removal find their track.
    let (packets, _) = encode_all(&make_reference(10));
    for packet in &packets {
        handles
            .incoming
            .push(incoming(OTHER, packet))
            .expect("room");
    }
    for command in [
        Command::SetTrackVolume {
            kind: MixKind::Voice,
            track: OTHER,
            position: 0.5,
        },
        Command::SetTrackCompression {
            kind: MixKind::Voice,
            track: OTHER,
            enabled: true,
            target: 0.6,
        },
        Command::SetMasterVolume {
            kind: MixKind::Aux,
            position: 1.5,
        },
        Command::SetNormalize {
            enabled: true,
            target: 0.7,
        },
        Command::SetDeafened(true),
    ] {
        handles.commands.push(command).expect("room");
    }
    // Commands are applied before packets in a step, so the track must
    // exist first.
    core.step(now_us);
    assert_eq!(core.playback().voice().source_count(), 1);
    assert_eq!(core.playback().voice().track_volume(OTHER), 1.0);
    for command in [
        Command::SetTrackVolume {
            kind: MixKind::Voice,
            track: OTHER,
            position: 0.5,
        },
        Command::SetTrackCompression {
            kind: MixKind::Voice,
            track: OTHER,
            enabled: true,
            target: 0.6,
        },
    ] {
        handles.commands.push(command).expect("room");
    }
    core.step(now_us);
    assert_eq!(core.playback().voice().track_volume(OTHER), 0.5);
    assert!(core.playback().voice().track_compression(OTHER));
    assert_eq!(core.playback().aux().master_volume(), 1.5);
    assert!(core.playback().deafened());

    handles
        .commands
        .push(Command::RemoveTrack {
            kind: MixKind::Voice,
            track: OTHER,
        })
        .expect("room");
    handles.commands.push(Command::ResetSequence).expect("room");
    handles.commands.push(Command::ClearTracks).expect("room");
    core.step(now_us);
    assert_eq!(core.playback().voice().source_count(), 0);
    assert_eq!(core.capture().next_seq(), 0);

    // The stages of the microphone that are off in a new worker.
    assert_eq!(core.capture().input_gain(), 1.0);
    assert!(!core.capture().automatic_gain());
    assert!(!core.echo().enabled());
    for command in [
        Command::SetInputGain(0.5),
        Command::SetAutomaticGain(true),
        Command::SetEchoCancellation(true),
    ] {
        handles.commands.push(command).expect("room");
    }
    core.step(now_us);
    assert_eq!(core.capture().input_gain(), 0.5);
    assert!(core.capture().automatic_gain());
    assert!(core.echo().enabled());
    // Whether a canceller runs depends on how the crate was built.
    assert_eq!(core.echo().active(), cfg!(feature = "aec3"));
    assert_eq!(handles.shared.echo_active(), cfg!(feature = "aec3"));
    for command in [
        Command::SetAutomaticGain(false),
        Command::SetEchoCancellation(false),
    ] {
        handles.commands.push(command).expect("room");
    }
    core.step(now_us);
    assert!(!core.capture().automatic_gain());
    assert!(!core.echo().active());
    assert!(!handles.shared.echo_active());
}

#[test]
fn devices_at_another_rate_are_converted() {
    let backend = VirtualBackend::null();
    backend.set_rates(44_100, 44_100);
    backend.record_playback(true);
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    handles
        .commands
        .push(Command::SetVoiceActivation {
            enabled: false,
            threshold: 0.4,
        })
        .expect("room");
    // A tone at 44.1 kHz for the microphone.
    let tone: Vec<f32> = (0..88_200)
        .map(|n| 0.3 * (n as f32 * 2.0 * std::f32::consts::PI * 300.0 / 44_100.0).sin())
        .collect();
    backend.feed_capture(&tone);
    let (packets, _) = encode_all(&make_reference(100));

    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    assert_eq!(packets.len(), 100);
    for packet in &packets {
        handles
            .incoming
            .push(incoming(OTHER, packet))
            .expect("room for a packet");
        run_for(
            &backend,
            &mut core,
            &mut handles,
            &mut sent,
            &mut now_us,
            20,
            44_100,
        );
    }

    // 2 s of the device are 2 s of packets, whatever its rate: 100, less
    // the delay of the converter.
    assert!((98..=100).contains(&sent.len()), "{} packets", sent.len());
    let blocks = handles.shared.capture_blocks();
    assert!((198..=200).contains(&blocks), "{blocks} capture blocks");

    // And 2 s of playback at 44.1 kHz were fed without running dry after
    // the start.
    let played = backend.take_played();
    assert_eq!(played.len(), 88_200 * 2);
    let left: Vec<f32> = played.chunks_exact(2).map(|frame| frame[0]).collect();
    assert!(energy(&left) > 1_000.0, "played energy {}", energy(&left));
    let rendered = handles.shared.playback_blocks();
    assert!(
        (200..=203).contains(&rendered),
        "{rendered} blocks rendered"
    );
}

#[test]
fn a_rate_the_converter_cannot_take_is_refused() {
    let backend = VirtualBackend::null();
    backend.set_rates(4_000, 1_000_000);
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    core.step(0);
    assert_eq!(
        drain_events(&mut handles),
        [
            WorkerEvent::StreamRefused {
                direction: Direction::Capture,
                sample_rate: 4_000
            },
            WorkerEvent::StreamRefused {
                direction: Direction::Playback,
                sample_rate: 1_000_000
            },
        ]
    );
}

#[test]
fn what_a_full_capture_ring_dropped_still_counts_as_time() {
    let backend = VirtualBackend::null();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let (enabled, threshold) = (false, 0.4);
    let push_to_talk = Command::SetVoiceActivation { enabled, threshold };
    tell(&mut handles, push_to_talk);
    core.step(0);
    // The worker stalls for 300 ms: the ring holds 100 ms, 200 ms are
    // dropped.
    backend.advance(14_400);
    let mut now_us = 300_000;
    let mut sent: Vec<AudioPacket> = Vec::new();
    core.step(now_us);
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        100,
        48_000,
    );
    let packets = std::mem::take(&mut sent);
    assert_eq!(packets.len(), 10);
    // The 100 ms the ring kept are stamped as captured; what follows is
    // stamped 200 ms later, the time of the 9600 samples that were
    // dropped. Noise suppression holds everything back by its delay, which the
    // timestamps say.
    let captured = |index: usize| packets[index].header.timestamp.wrapping_add(DELAY as u32);
    assert_eq!(captured(0), 0);
    assert_eq!(captured(4), 4 * 960);
    assert_eq!(captured(5), 4_800 + 9_600);
    assert_eq!(captured(9), 4_800 + 9_600 + 4 * 960);
}

#[test]
fn the_loopback_device_closes_the_loop() {
    // What is played is captured: the voice of another member comes back
    // out of the microphone, as it would without echo cancellation.
    let backend = VirtualBackend::loopback();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let (packets, _) = encode_all(&make_reference(150));
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    for packet in &packets {
        handles
            .incoming
            .push(incoming(OTHER, packet))
            .expect("room for a packet");
        run_for(
            &backend,
            &mut core,
            &mut handles,
            &mut sent,
            &mut now_us,
            20,
            48_000,
        );
    }
    assert!(sent.len() > 100, "{} packets came back", sent.len());
    assert!(sent.iter().all(|packet| packet.header.track == MIC));
    let loud = sent
        .iter()
        .filter(|packet| packet.header.level < 40)
        .count();
    assert!(loud > 80, "{loud} loud packets");
}

/// The same loop with echo cancellation: what the loudspeakers play is
/// taken out of the microphone, and the voice of the other member no
/// longer comes back to them.
#[cfg(feature = "aec3")]
#[test]
fn echo_cancellation_takes_the_loopback_out() {
    let backend = VirtualBackend::loopback();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let (packets, _) = encode_all(&make_reference(450));
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    let mut play = |range: std::ops::Range<usize>,
                    core: &mut WorkerCore,
                    handles: &mut WorkerHandles,
                    sent: &mut Vec<AudioPacket>| {
        for packet in &packets[range] {
            handles
                .incoming
                .push(incoming(OTHER, packet))
                .expect("room for a packet");
            run_for(&backend, core, handles, sent, &mut now_us, 20, 48_000);
        }
    };
    let loud = |sent: &[AudioPacket]| {
        sent.iter()
            .filter(|packet| packet.header.level < 40)
            .count()
    };

    // Three seconds without: the echo is sent back, loud.
    play(0..150, &mut core, &mut handles, &mut sent);
    let without = loud(&sent);
    assert!(without > 80, "{without} loud packets without cancellation");
    // Nothing was copied for a canceller that is off.
    assert_eq!(core.echo().stats().far_end_blocks, 0);
    assert_eq!(core.echo().stats().capture_blocks, 0);

    // On. The canceller gets a second to find the cable.
    handles
        .commands
        .push(Command::SetEchoCancellation(true))
        .expect("room");
    play(150..200, &mut core, &mut handles, &mut sent);
    assert!(handles.shared.echo_active());
    sent.clear();
    // Five seconds with: what is left of the echo stays under the gate.
    play(200..450, &mut core, &mut handles, &mut sent);
    let with = loud(&sent);
    println!(
        "loud packets in 3 s without: {without}; in 5 s with: {with} of {} sent; {:?}; {:?}",
        sent.len(),
        core.echo().metrics(),
        core.echo().stats()
    );
    assert!(with <= 5, "{with} loud packets with cancellation");
    let stats = core.echo().stats();
    // Six seconds of both streams went through the canceller.
    assert!((580..=620).contains(&stats.capture_blocks), "{stats:?}");
    assert!((580..=620).contains(&stats.far_end_blocks), "{stats:?}");

    // Off again: it comes back.
    handles
        .commands
        .push(Command::SetEchoCancellation(false))
        .expect("room");
    sent.clear();
    let (again, _) = encode_all(&make_reference(100));
    for packet in &again {
        let mut echoed = incoming(OTHER, packet);
        // The sequence goes on where it stopped.
        echoed.packet.header.seq = 450 + packet.seq;
        handles.incoming.push(echoed).expect("room for a packet");
        run_for(
            &backend,
            &mut core,
            &mut handles,
            &mut sent,
            &mut now_us,
            20,
            48_000,
        );
    }
    assert!(loud(&sent) > 50, "{} loud packets after", loud(&sent));
    assert!(!handles.shared.echo_active());
}

/// The far end reaches the canceller only while there is something to
/// cancel it from, and a playback device that ran dry is silence in it.
#[test]
fn the_far_end_is_fed_only_with_a_microphone_and_gaps_are_accounted_for() {
    use parties_audio::echo::{EchoCanceller, EchoMetrics, FAR_END_BLOCK};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Counts what it is given.
    struct Counter(std::sync::Arc<[AtomicUsize; 3]>);
    impl EchoCanceller for Counter {
        fn analyze_far_end(&mut self, _stereo: &[f32; FAR_END_BLOCK]) {
            self.0[0].fetch_add(1, Ordering::Relaxed);
        }
        fn process_capture(&mut self, _block: &mut [f32; FRAME_SIZE]) {
            self.0[1].fetch_add(1, Ordering::Relaxed);
        }
        fn reset(&mut self) {
            self.0[2].fetch_add(1, Ordering::Relaxed);
        }
        fn metrics(&self) -> EchoMetrics {
            EchoMetrics::default()
        }
    }

    let counts = std::sync::Arc::new([const { AtomicUsize::new(0) }; 3]);
    let made = std::sync::Arc::clone(&counts);
    let mut config = WorkerConfig::new(MIC);
    config.echo = Box::new(move || {
        Some(Box::new(Counter(std::sync::Arc::clone(&made))) as Box<dyn EchoCanceller>)
    });

    // Loudspeakers only.
    let backend = VirtualBackend::null();
    let mut manager = DeviceManager::new(backend.clone());
    let Switch::Switched(playback) = manager.switch_playback(DeviceChoice::Default) else {
        panic!("the playback device opens");
    };
    manager.start().expect("the stream starts");
    let (mut core, mut handles) = WorkerCore::new(config).expect("the worker");
    handles
        .commands
        .push(Command::SetPlayback(Some(playback)))
        .expect("room");
    handles
        .commands
        .push(Command::SetEchoCancellation(true))
        .expect("room");
    let mut now_us = 0;
    let mut sent = Vec::new();
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        500,
        48_000,
    );
    assert!(handles.shared.playback_blocks() >= 45);
    assert_eq!(core.echo().stats().far_end_blocks, 0, "no microphone");

    // A microphone: the canceller starts over and gets both streams.
    let Switch::Switched(capture) = manager.switch_capture(DeviceChoice::Default) else {
        panic!("the capture device opens");
    };
    manager.start().expect("the stream starts");
    handles
        .commands
        .push(Command::SetCapture(Some(capture)))
        .expect("room");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        500,
        48_000,
    );
    assert_eq!(counts[2].load(Ordering::Relaxed), 1, "one reset");
    let stats = core.echo().stats();
    assert!((48..=52).contains(&stats.far_end_blocks), "{stats:?}");
    assert!((48..=52).contains(&stats.capture_blocks), "{stats:?}");
    assert_eq!(stats.gap_frames, 0);

    // The worker is held up for 100 ms while the devices run on: the
    // playback device plays what it had (20 ms) and then silence.
    backend.advance(4_800);
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        100,
        48_000,
    );
    let gap = core.echo().stats().gap_frames;
    assert!(
        (3_600..=4_000).contains(&gap),
        "{gap} frames of silence for 80 ms of a dry device"
    );
    // That silence reached the canceller as blocks of the far end, on
    // top of the 100 ms that were rendered since.
    let far = core.echo().stats().far_end_blocks - stats.far_end_blocks;
    assert!((16..=20).contains(&far), "{far} blocks");

    // The loudspeakers are replaced: another reset. (Closed first: the
    // manager opens nothing anew for the device it has.)
    manager.close(Direction::Playback);
    let Switch::Switched(playback) = manager.switch_playback(DeviceChoice::Default) else {
        panic!("the playback device opens again");
    };
    handles
        .commands
        .push(Command::SetPlayback(Some(playback)))
        .expect("room");
    core.step(now_us);
    assert_eq!(counts[2].load(Ordering::Relaxed), 2);
}

/// The worker says which moment of a watched stream is heard, and when:
/// what the pictures of the stream are timed by. A stream is silent for a
/// second and then a tone starts; from every reading of its clock the
/// time the start of the tone will be handed to the device is worked
/// out, and compared with when the virtual device took it.
#[test]
fn the_worker_says_which_moment_of_a_stream_is_heard() {
    use parties_audio::auxiliary::AuxSendChain;
    use parties_audio::codec::EncoderConfig;
    use parties_audio::stream_clock::StreamClockReading;

    const STREAM: TrackId = TrackId(70);
    /// The capture time of the stream's first sample on its sender's
    /// clock, in samples: near the wrap of the 32 bits.
    const BASE: u32 = u32::MAX - 60_000;
    /// The tone starts a second into the stream.
    const ONSET: u32 = 48_000;
    const TICKS: usize = 125;

    // The stream as its sender makes it: each packet stamped with the
    // capture time of what a decoder makes of it.
    let mut sender = AuxSendChain::with_encoder(STREAM, EncoderConfig::STREAM).expect("encoder");
    let lookahead = sender.lookahead();
    assert!((100..=400).contains(&lookahead), "{lookahead} samples");
    let mut film = vec![0.0_f32; TICKS * OPUS_FRAME_SIZE * 2];
    for (n, frame) in film.chunks_exact_mut(2).enumerate().skip(ONSET as usize) {
        let tone = 0.25 * (n as f32 * core::f32::consts::TAU * 440.0 / 48_000.0).sin();
        frame.fill(tone);
    }
    let mut packets: Vec<AudioPacket> = Vec::new();
    sender.push(&film, 0, |packet| {
        let header = AudioHeader {
            timestamp: BASE
                .wrapping_add(packet.header.timestamp)
                .wrapping_sub(lookahead),
            flags: AudioFlags::CAPTURE_CLOCK,
            ..packet.header
        };
        packets.push(AudioPacket::new(header, packet.payload).expect("a packet"));
    });
    assert_eq!(packets.len(), TICKS);

    let backend = VirtualBackend::null();
    backend.record_playback(true);
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let clocks = std::sync::Arc::clone(core.stream_clocks());
    let mut now_us = 0;
    let mut sent = Vec::new();
    // Nothing of the stream arrived: it has no clock.
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        40,
        48_000,
    );
    assert_eq!(clocks.reading(STREAM), None);

    // A packet every 20 ms, and a reading after each.
    let mut readings: Vec<StreamClockReading> = Vec::new();
    for packet in &packets {
        handles
            .incoming
            .push(IncomingPacket {
                kind: MixKind::Stream,
                packet: *packet,
            })
            .expect("room for a packet");
        run_for(
            &backend,
            &mut core,
            &mut handles,
            &mut sent,
            &mut now_us,
            20,
            48_000,
        );
        readings.extend(clocks.reading(STREAM));
    }
    // The jitter buffer waits for three packets before it plays.
    assert!(readings.len() >= TICKS - 4, "{} readings", readings.len());

    // When the device took the start of the tone: the recording began at
    // time 0 and the device takes 48 frames a millisecond.
    let played = backend.take_played();
    let onset_frame = played
        .chunks_exact(2)
        .position(|frame| frame[0].abs() > 0.05)
        .expect("the tone is played");
    let heard_us = onset_frame as i64 * 1_000_000 / 48_000;
    // Every reading says the same of it, before it was played and after,
    // to within a millisecond and what the codec smears of an onset.
    for reading in &readings {
        let ahead = BASE
            .wrapping_add(ONSET)
            .wrapping_sub(reading.timestamp)
            .cast_signed();
        let said_us = reading.at_us + i64::from(ahead) * 1_000_000 / 48_000;
        assert!(
            (said_us - heard_us).abs() <= 2_000,
            "a reading says the tone starts at {said_us} us; it was handed over at {heard_us} us"
        );
    }
    // A reading is for a moment a little ahead: what the worker keeps in
    // front of the device.
    let last = readings.last().expect("readings");
    assert!(
        (0..=40_000).contains(&(last.at_us - now_us)),
        "{} us ahead",
        last.at_us - now_us
    );

    // Deafened, nothing of a stream is heard: no clock. And back.
    handles
        .commands
        .push(Command::SetDeafened(true))
        .expect("room");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        40,
        48_000,
    );
    assert_eq!(clocks.reading(STREAM), None);
    handles
        .commands
        .push(Command::SetDeafened(false))
        .expect("room");
    // The stream ran dry meanwhile: its last frames are concealed, then
    // it is silent and has no clock.
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        600,
        48_000,
    );
    assert_eq!(clocks.reading(STREAM), None);
    assert!(!clocks.is_empty(), "the source is in the mix, and silent");

    // Without a device nothing is played: the table is empty.
    handles
        .commands
        .push(Command::SetPlayback(None))
        .expect("room");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        10,
        48_000,
    );
    assert!(clocks.is_empty());
}

/// The amplitude of the component of `hz` on the left of interleaved
/// stereo at 48 kHz.
fn tone_level(stereo: &[f32], hz: f64) -> f64 {
    let frames = stereo.len() / 2;
    if frames == 0 {
        return 0.0;
    }
    let (mut sine, mut cosine) = (0.0_f64, 0.0_f64);
    for (n, frame) in stereo.chunks_exact(2).enumerate() {
        let phase = core::f64::consts::TAU * hz * n as f64 / 48_000.0;
        sine += f64::from(frame[0]) * phase.sin();
        cosine += f64::from(frame[0]) * phase.cos();
    }
    2.0 * sine.hypot(cosine) / frames as f64
}

/// A stream that is heard again after a pause (the listener was deafened,
/// the device was gone) plays nothing it had left from before the pause,
/// and its clock names no moment from before it. Seen in a client: a
/// viewer who undeafened heard a tenth of a second of the film from
/// before, and the pictures were timed by that old sound for as long.
#[test]
fn a_stream_heard_again_after_a_pause_has_nothing_from_before_it() {
    use parties_audio::auxiliary::AuxSendChain;
    use parties_audio::codec::EncoderConfig;

    const STREAM: TrackId = TrackId(71);
    /// Packets that arrive before the pause, are not delivered during it
    /// (a deafened session is sent none and drops what comes), and
    /// arrive after it.
    const BEFORE: usize = 40;
    const PAUSE: usize = 50;
    const AFTER: usize = 40;

    // The film: 440 Hz until the pause is over, 1 kHz after it.
    let mut sender = AuxSendChain::with_encoder(STREAM, EncoderConfig::STREAM).expect("encoder");
    let resumes_at = (BEFORE + PAUSE) * OPUS_FRAME_SIZE;
    let mut film = vec![0.0_f32; (BEFORE + PAUSE + AFTER) * OPUS_FRAME_SIZE * 2];
    for (n, frame) in film.chunks_exact_mut(2).enumerate() {
        let hz = if n < resumes_at { 440.0 } else { 1_000.0 };
        frame.fill(0.25 * (n as f32 * core::f32::consts::TAU * hz / 48_000.0).sin());
    }
    let mut packets: Vec<AudioPacket> = Vec::new();
    sender.push(&film, 0, |packet| {
        let header = AudioHeader {
            flags: AudioFlags::CAPTURE_CLOCK,
            ..packet.header
        };
        packets.push(AudioPacket::new(header, packet.payload).expect("a packet"));
    });

    for pause in ["deafened", "without a device"] {
        let backend = VirtualBackend::null();
        backend.record_playback(true);
        let (mut core, mut handles, mut manager) = connect(&backend, WorkerConfig::new(MIC));
        let clocks = std::sync::Arc::clone(core.stream_clocks());
        let mut now_us = 0;
        let mut sent = Vec::new();
        let mut arrive = |core: &mut WorkerCore,
                          handles: &mut WorkerHandles,
                          now_us: &mut i64,
                          packet: &AudioPacket| {
            handles
                .incoming
                .push(IncomingPacket {
                    kind: MixKind::Stream,
                    packet: *packet,
                })
                .expect("room for a packet");
            run_for(&backend, core, handles, &mut sent, now_us, 20, 48_000);
        };
        for packet in &packets[..BEFORE] {
            arrive(&mut core, &mut handles, &mut now_us, packet);
        }
        assert!(clocks.reading(STREAM).is_some(), "{pause}: it plays");
        // The source has sound left: packets in its jitter buffer and
        // the rest of a frame.
        assert!(core.playback().streams().longest_queue() >= 2);

        // The pause, a second long.
        match pause {
            "deafened" => handles
                .commands
                .push(Command::SetDeafened(true))
                .expect("room"),
            _ => handles
                .commands
                .push(Command::SetPlayback(None))
                .expect("room"),
        }
        let mut idle = Vec::new();
        run_for(
            &backend,
            &mut core,
            &mut handles,
            &mut idle,
            &mut now_us,
            PAUSE * 20,
            48_000,
        );
        assert_eq!(clocks.reading(STREAM), None, "{pause}: nothing is heard");
        assert_eq!(
            core.playback().streams().longest_queue(),
            0,
            "{pause}: what was queued is thrown away"
        );

        // Heard again. From here on every step is looked at.
        match pause {
            "deafened" => handles
                .commands
                .push(Command::SetDeafened(false))
                .expect("room"),
            _ => {
                manager.close(Direction::Playback);
                let Switch::Switched(playback) = manager.switch_playback(DeviceChoice::Default)
                else {
                    panic!("the playback device opens again");
                };
                handles
                    .commands
                    .push(Command::SetPlayback(Some(playback)))
                    .expect("room");
            }
        }
        let _ = backend.take_played();
        let resumed_stamp = (resumes_at as u32).wrapping_sub(400);
        let mut readings = 0;
        for packet in &packets[BEFORE + PAUSE..] {
            handles
                .incoming
                .push(IncomingPacket {
                    kind: MixKind::Stream,
                    packet: *packet,
                })
                .expect("room for a packet");
            for _ in 0..10 {
                run_for(
                    &backend,
                    &mut core,
                    &mut handles,
                    &mut idle,
                    &mut now_us,
                    2,
                    48_000,
                );
                if let Some(reading) = clocks.reading(STREAM) {
                    readings += 1;
                    assert!(
                        reading.timestamp >= resumed_stamp,
                        "{pause}: the clock names sample {} of the stream, from before the pause \
                         that ended at {resumes_at}",
                        reading.timestamp
                    );
                }
            }
        }
        assert!(readings > 200, "{pause}: {readings} readings");
        // What the device was handed after the pause is the film of now.
        let played = backend.take_played();
        let (old, new) = (tone_level(&played, 440.0), tone_level(&played, 1_000.0));
        assert!(
            old < 0.005 && new > 0.1,
            "{pause}: {old:.4} of the tone from before the pause, {new:.4} of the one after it"
        );
    }
}

/// The worker on its own thread, in real time, for half a second. The
/// devices are advanced by this thread every 2 ms.
#[test]
fn the_worker_runs_on_its_thread() {
    let backend = VirtualBackend::null();
    let (core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    backend.feed_capture(&speech(100));
    let worker = AudioWorker::spawn(core).expect("a thread");

    let start = Instant::now();
    let mut advanced = 0usize;
    let mut received = 0usize;
    while start.elapsed() < Duration::from_millis(500) {
        // As many frames as real time has passed.
        let due = (start.elapsed().as_micros() as usize * 48) / 1_000;
        backend.advance(due - advanced);
        advanced = due;
        while handles.outgoing.pop().is_some() {
            received += 1;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let core = worker.stop().expect("the worker thread ended well");
    while handles.outgoing.pop().is_some() {
        received += 1;
    }

    // Half a second of speech is 25 packets. The scheduler of a busy test
    // machine may hold either thread back, so the bounds are loose.
    assert!((10..=26).contains(&received), "{received} packets");
    assert!(
        handles.shared.steps() > 50,
        "{} steps",
        handles.shared.steps()
    );
    assert_eq!(core.capture().stats().packets as usize, received);
    assert!(handles.shared.playback_blocks() >= 20);
}

#[test]
fn the_jitter_counters_are_copied_only_while_somebody_looks() {
    use parties_audio::diagnostics::PUBLISH_INTERVAL_US;

    let backend = VirtualBackend::null();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let table = std::sync::Arc::clone(core.diagnostics());
    let (packets, _) = encode_all(&make_reference(150));
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    let mut feed = |core: &mut WorkerCore,
                    handles: &mut WorkerHandles,
                    now_us: &mut i64,
                    packets: &[Packet]| {
        for packet in packets {
            handles
                .incoming
                .push(incoming(OTHER, packet))
                .expect("room for a packet");
            run_for(&backend, core, handles, &mut sent, now_us, 20, 48_000);
        }
    };

    // A second of voice while nobody looks: the mixer counts, and nothing
    // is copied.
    feed(&mut core, &mut handles, &mut now_us, &packets[..50]);
    assert!(!table.wanted());
    assert_eq!(table.published(), 0);
    assert!(table.sources().is_empty());
    assert!(core.playback().voice().decode_stats().normal > 0);

    // Somebody looks: the next step copies, and then one in every
    // quarter of a second does.
    table.set_wanted(true);
    let started = now_us;
    feed(&mut core, &mut handles, &mut now_us, &packets[50..100]);
    let copies = table.published();
    let most = u64::try_from((now_us - started) / PUBLISH_INTERVAL_US).unwrap() + 1;
    assert!(
        (3..=most).contains(&copies),
        "{copies} copies in a second, at most {most}"
    );
    let sources = table.sources();
    assert_eq!(sources.len(), 1, "{sources:?}");
    let other = sources[0];
    assert_eq!((other.kind, other.track), (MixKind::Voice, OTHER));
    // What the copy says is what the mixer counted when it was made: a
    // quarter of a second ago at most.
    let counted = core.playback().voice().decode_stats();
    assert!(other.played <= counted.normal && other.played + 15 >= counted.normal);
    assert_eq!(other.concealed, counted.plc.min(other.concealed));
    assert_eq!(other.late, 0);
    assert!(other.level > 0.0);
    assert!(other.buffered_ms() <= 200, "{}", other.buffered_ms());

    // Nobody looks any more: the copy stays as it was, whatever plays.
    table.set_wanted(false);
    feed(&mut core, &mut handles, &mut now_us, &packets[100..]);
    assert_eq!(table.published(), copies);
    assert_eq!(table.sources(), sources);
    assert!(core.playback().voice().decode_stats().normal > counted.normal);
}

#[test]
fn a_device_that_ran_dry_is_counted_and_one_that_did_not_is_not() {
    let backend = VirtualBackend::null();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    let table = std::sync::Arc::clone(core.diagnostics());
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    // In step: the ring never runs dry.
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        500,
        48_000,
    );
    assert_eq!(table.dropouts().playback.count, 0);
    assert_eq!(table.dropouts().capture.count, 0);

    // The worker is held up for 50 ms: the 20 ms and more it kept ahead
    // play, and then up to 30 ms of silence nobody rendered.
    backend.advance(2_400);
    now_us += 50_000;
    core.step(now_us);
    let dropouts = table.dropouts();
    assert_eq!(dropouts.playback.count, 1, "{dropouts:?}");
    assert!(
        (20..=30).contains(&dropouts.playback.lost_ms()),
        "{dropouts:?}"
    );

    // Held up for 150 ms: the capture ring of 100 ms overran as well.
    backend.advance(7_200);
    now_us += 150_000;
    core.step(now_us);
    let dropouts = table.dropouts();
    assert_eq!(dropouts.playback.count, 2, "{dropouts:?}");
    assert_eq!(dropouts.capture.count, 1, "{dropouts:?}");
    assert_eq!(dropouts.capture.lost_ms(), 50, "{dropouts:?}");
}

#[test]
fn a_device_with_a_long_period_is_kept_further_ahead() {
    use parties_audio::worker::playback_target_frames;
    // 20 ms, the floor, for the usual period of 10 ms and for a device
    // that does not say.
    assert_eq!(playback_target_frames(48_000, Some(480)), 960);
    assert_eq!(playback_target_frames(48_000, None), 960);
    assert_eq!(playback_target_frames(44_100, None), 882);
    // Two periods of a device that takes more at a time.
    assert_eq!(playback_target_frames(48_000, Some(1_024)), 2_048);
    // Never so much that a rendered block does not fit in the ring.
    assert_eq!(playback_target_frames(48_000, Some(4_800)), 3_840);
}

#[test]
fn the_microphone_test_plays_the_microphone_back_and_stops() {
    let backend = VirtualBackend::null();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    backend.record_playback(true);
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    let mut run = |core: &mut WorkerCore, handles: &mut WorkerHandles, ms: usize| {
        run_for(&backend, core, handles, &mut sent, &mut now_us, ms, 48_000);
        sent.len()
    };

    // Without the test the user never hears their own microphone.
    backend.feed_capture(&speech(50));
    let packets = run(&mut core, &mut handles, 1_200);
    assert!(packets > 40, "{packets} packets");
    assert_eq!(energy(&backend.take_played()), 0.0);
    assert_eq!(core.playback().monitor().source_count(), 0);

    // With it they do, deafened or not: deafening is about the others.
    handles
        .commands
        .push(Command::SetDeafened(true))
        .expect("room for a command");
    handles
        .commands
        .push(Command::SetLoopback(true))
        .expect("room for a command");
    backend.feed_capture(&speech(50));
    let with_test = run(&mut core, &mut handles, 1_200) - packets;
    let heard = energy(&backend.take_played());
    assert!(heard > 1.0, "energy {heard}");
    assert_eq!(core.playback().monitor().source_count(), 1);
    // The packets still go where they went: a room hears the test too.
    assert!(with_test > 40, "{with_test} packets");
    // What is heard went through the codec, not past it.
    assert!(core.playback().monitor().decode_stats().normal > 40);

    // A quieter output volume is a quieter test.
    handles
        .commands
        .push(Command::SetMasterVolume {
            kind: MixKind::Voice,
            position: 0.5,
        })
        .expect("room for a command");
    backend.feed_capture(&speech(50));
    run(&mut core, &mut handles, 1_200);
    // Half the slider is 10 dB less (the volume curve): about a tenth of
    // the energy, give or take what the codec makes of the words.
    let quiet = energy(&backend.take_played());
    assert!(
        quiet > heard / 20.0 && quiet < heard / 5.0,
        "{quiet} of {heard}"
    );

    // Off, in the middle of a word: what the test had queued is gone with
    // it. The 20 ms that were on their way to the device are still
    // played; nothing after them, and none of the next words.
    backend.feed_capture(&speech(10));
    run(&mut core, &mut handles, 100);
    handles
        .commands
        .push(Command::SetLoopback(false))
        .expect("room for a command");
    run(&mut core, &mut handles, 40);
    let _ = backend.take_played();
    run(&mut core, &mut handles, 400);
    assert_eq!(energy(&backend.take_played()), 0.0);
    backend.feed_capture(&speech(50));
    run(&mut core, &mut handles, 1_200);
    assert_eq!(energy(&backend.take_played()), 0.0);
    assert_eq!(core.playback().monitor().source_count(), 0);
}

#[test]
fn the_test_sound_plays_once_at_the_volume_asked_for() {
    use parties_audio::playback::TEST_SOUND_MS;

    let backend = VirtualBackend::null();
    let (mut core, mut handles, _manager) = connect(&backend, WorkerConfig::new(MIC));
    backend.record_playback(true);
    let mut now_us = 0;
    let mut sent: Vec<AudioPacket> = Vec::new();
    let mut play = |core: &mut WorkerCore, handles: &mut WorkerHandles, position: f32| {
        handles
            .commands
            .push(Command::PlayTestSound(position))
            .expect("room for a command");
        // The sound, and what the worker keeps ahead of the device.
        let ms = TEST_SOUND_MS as usize + 100;
        run_for(&backend, core, handles, &mut sent, &mut now_us, 2, 48_000);
        let started = handles.shared.test_sound_playing();
        run_for(&backend, core, handles, &mut sent, &mut now_us, ms, 48_000);
        (started, backend.take_played())
    };

    // Deafened, as outside a voice room: the sound is the user's own.
    handles
        .commands
        .push(Command::SetDeafened(true))
        .expect("room for a command");
    let (started, played) = play(&mut core, &mut handles, 1.0);
    assert!(started);
    assert!(!handles.shared.test_sound_playing());
    let loud = energy(&played);
    assert!(loud > 10.0, "energy {loud}");
    assert!(played.iter().all(|sample| sample.abs() < 0.5));
    // Both channels carry it.
    assert!(played.chunks_exact(2).all(|frame| frame[0] == frame[1]));
    // It ends: the last tenth of a second is silence.
    let tail = &played[played.len() - 2 * 4_800..];
    assert_eq!(energy(tail), 0.0);

    // Half the slider is 10 dB less, a tenth of the energy (the volume
    // curve); nothing at all is silence.
    let (_, played) = play(&mut core, &mut handles, 0.5);
    let soft = energy(&played);
    assert!((loud / soft - 10.0).abs() < 0.5, "{loud} to {soft}");
    let (started, played) = play(&mut core, &mut handles, 0.0);
    assert!(started);
    assert_eq!(energy(&played), 0.0);
    // A volume that is not a number plays nothing.
    let (started, played) = play(&mut core, &mut handles, f32::NAN);
    assert!(!started);
    assert_eq!(energy(&played), 0.0);

    // Stopped in the middle, nothing of it is left for later.
    handles
        .commands
        .push(Command::PlayTestSound(1.0))
        .expect("room for a command");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        200,
        48_000,
    );
    assert!(handles.shared.test_sound_playing());
    handles
        .commands
        .push(Command::StopTestSound)
        .expect("room for a command");
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        40,
        48_000,
    );
    assert!(!handles.shared.test_sound_playing());
    assert!(energy(&backend.take_played()) > 1.0);
    run_for(
        &backend,
        &mut core,
        &mut handles,
        &mut sent,
        &mut now_us,
        400,
        48_000,
    );
    assert_eq!(energy(&backend.take_played()), 0.0);
}

//! What was set for a member holds from the first sample of theirs that is
//! played: the volume comes with the packet that creates their source.
//!
//! The packets come in a burst, as after a stall of the network: the worker
//! makes the source and renders it in one step, and no command could be in
//! time.

mod common;

use common::{Packet, encode_all, energy, make_reference};
use parties_audio::constants::OPUS_FRAME_SIZE;
use parties_audio::device::DeviceChoice;
use parties_audio::device::manager::{DeviceManager, Switch};
use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::playback::MixKind;
use parties_audio::ring::AudioPacket;
use parties_audio::worker::{Command, IncomingPacket, WorkerConfig, WorkerCore};
use parties_proto::ids::TrackId;
use parties_proto::media::{AudioFlags, AudioHeader};

const MEMBER: TrackId = TrackId(50);

/// How many packets come at once: 160 ms, twice what a source waits for
/// before it plays.
const BURST: usize = 8;

fn packet_of(kind: MixKind, packet: &Packet, volume: f32) -> IncomingPacket {
    let header = AudioHeader {
        track: MEMBER,
        seq: packet.seq,
        timestamp: u32::from(packet.seq) * OPUS_FRAME_SIZE as u32,
        flags: AudioFlags::EMPTY,
        level: 20,
    };
    let packet = AudioPacket::new(header, &packet.bytes).expect("a packet");
    IncomingPacket {
        volume,
        ..IncomingPacket::new(kind, packet)
    }
}

/// The energy of what the speakers play of a burst whose first packet has
/// the volume `first` and the others `rest`.
fn played(kind: MixKind, first: f32, rest: f32) -> f64 {
    let backend = VirtualBackend::null();
    backend.record_playback(true);
    let mut manager = DeviceManager::new(backend.clone());
    let Switch::Switched(playback) = manager.switch_playback(DeviceChoice::Default) else {
        panic!("the playback device opens");
    };
    manager.start().expect("the stream starts");
    let (mut core, mut handles) = WorkerCore::new(WorkerConfig::new(TrackId(1))).expect("a worker");
    handles
        .commands
        .push(Command::SetPlayback(Some(playback)))
        .expect("room for a command");
    let (packets, _) = encode_all(&make_reference(BURST));
    for (at, packet) in packets.iter().enumerate() {
        let volume = if at == 0 { first } else { rest };
        handles
            .incoming
            .push(packet_of(kind, packet, volume))
            .expect("room for a packet");
    }
    for step in 1..=250_i64 {
        backend.advance(96);
        core.step(step * 2_000);
    }
    energy(&backend.take_played())
}

#[test]
fn a_member_who_was_turned_down_is_quiet_from_the_first_sample() {
    for kind in MixKind::ALL {
        let full = played(kind, 1.0, 1.0);
        assert!(full > 10.0, "{kind:?} is heard: {full}");
        let none = played(kind, 0.0, 0.0);
        assert!(none == 0.0, "{kind:?} at no volume is played: {none}");
        let half = played(kind, 0.5, 0.5);
        assert!(
            half > 0.0 && half < full * 0.2,
            "{kind:?} at a half: {half} of {full}"
        );
    }
}

#[test]
fn a_source_that_is_there_keeps_its_volume_whatever_comes_with_a_packet() {
    assert!(played(MixKind::Voice, 0.0, 1.0) == 0.0);
    assert!(played(MixKind::Voice, 1.0, 0.0) > 10.0);
}

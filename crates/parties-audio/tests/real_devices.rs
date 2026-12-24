//! The real devices of the machine, for a second.
//!
//! Ignored by default: it needs a microphone and speakers, and the
//! microphone permission of the system. Run it with
//!
//! ```text
//! cargo test -p parties-audio --test real_devices -- --ignored --nocapture
//! ```
//!
//! It plays nothing but silence, and what the microphone picks up goes
//! nowhere: the packets are counted and dropped. Not for Android, where the
//! backend needs an activity, nor for iOS, where it needs an application.

#![cfg(not(any(target_os = "android", target_os = "ios")))]

use std::sync::Arc;
use std::time::{Duration, Instant};

use parties_audio::device::cpal_backend::CpalBackend;
use parties_audio::device::manager::{DeviceManager, Switch};
use parties_audio::device::{AudioBackend, DeviceChoice, Direction};
use parties_audio::worker::{AudioWorker, Command, WorkerConfig, WorkerCore};
use parties_proto::ids::TrackId;

#[test]
#[ignore = "needs a real microphone and real speakers"]
fn the_default_devices_run_for_a_second() {
    let backend = CpalBackend::new();
    for direction in [Direction::Capture, Direction::Playback] {
        let list = backend
            .devices(direction)
            .expect("the devices can be listed");
        println!(
            "{direction:?}: {} devices, default {:?}",
            list.devices.len(),
            list.default
        );
        for device in &list.devices {
            println!("  {} [{}]", device.name, device.id.0);
        }
        assert!(list.default.is_some(), "a default {direction:?} device");
        assert!(
            list.default.as_ref().is_some_and(|id| list.contains(id)),
            "the default device is in the list"
        );
    }

    let mut manager = DeviceManager::new(backend);
    let Switch::Switched(capture) = manager.switch_capture(DeviceChoice::Default) else {
        panic!("the default microphone opens");
    };
    let Switch::Switched(playback) = manager.switch_playback(DeviceChoice::Default) else {
        panic!("the default speakers open");
    };
    println!(
        "capture: {:?} at {} Hz; playback: {:?} at {} Hz",
        manager
            .device(Direction::Capture)
            .map(|device| &device.name),
        capture.sample_rate,
        manager
            .device(Direction::Playback)
            .map(|device| &device.name),
        playback.sample_rate
    );
    let capture_ring = Arc::clone(capture.samples.stats());
    let playback_ring = Arc::clone(playback.samples.stats());

    let (core, mut handles) = WorkerCore::new(WorkerConfig::new(TrackId(1))).expect("the worker");
    // Send everything, so that the count does not depend on how loud the
    // room is.
    handles
        .commands
        .push(Command::SetVoiceActivation {
            enabled: false,
            threshold: 0.0,
        })
        .expect("room for a command");
    handles
        .commands
        .push(Command::SetCapture(Some(capture)))
        .expect("room for a command");
    handles
        .commands
        .push(Command::SetPlayback(Some(playback)))
        .expect("room for a command");

    let worker = AudioWorker::spawn(core).expect("a thread");
    manager.start().expect("the streams start");
    let start = Instant::now();
    let mut packets = 0u32;
    let mut loudest = 0.0_f32;
    while start.elapsed() < Duration::from_secs(1) {
        while handles.outgoing.pop().is_some() {
            packets += 1;
        }
        loudest = loudest.max(handles.shared.input_level().rms);
        std::thread::sleep(Duration::from_millis(5));
    }
    manager.stop();
    let mut notices = Vec::new();
    manager.poll(&mut notices);
    let core = worker.stop().expect("the worker thread ended well");

    let shared = &handles.shared;
    println!(
        "worker: {} steps, {} capture blocks, {} playback blocks, {} packets, loudest input {:.5} ({:.1} dB)",
        shared.steps(),
        shared.capture_blocks(),
        shared.playback_blocks(),
        packets,
        loudest,
        parties_audio::level::InputLevel { rms: loudest }.db()
    );
    println!(
        "capture ring: {} samples dropped; playback ring: {} samples missed",
        capture_ring.overflow(),
        playback_ring.underflow()
    );
    println!("capture chain: {:?}", core.capture().stats());
    println!("notices: {notices:?}");

    // A second is 100 blocks each way; starting the devices takes a part
    // of it.
    assert!(
        (60..=105).contains(&shared.capture_blocks()),
        "{} capture blocks",
        shared.capture_blocks()
    );
    assert!(
        (60..=105).contains(&shared.playback_blocks()),
        "{} playback blocks",
        shared.playback_blocks()
    );
    assert!((30..=52).contains(&packets), "{packets} packets");
    assert_eq!(
        capture_ring.overflow(),
        0,
        "the worker kept up with the microphone"
    );
    // The speakers may ask before the worker has rendered its first
    // block; after that they must not run dry: less than 30 ms in all.
    assert!(
        playback_ring.underflow() < 2 * 48 * 30 * 4,
        "{} samples missed",
        playback_ring.underflow()
    );
    assert!(notices.is_empty(), "{notices:?}");
}

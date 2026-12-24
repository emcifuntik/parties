use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use parties_proto::ids::TrackId;

use crate::capture::CaptureChain;
use crate::codec::{ChannelLayout, Decoder};
use crate::constants::{FRAME_SIZE, OPUS_FRAME_SIZE};
use crate::denoise::pace::OVERRUNS;
use crate::denoise::{Denoiser, RESTS, SuppressionState};
use crate::device::manager::{CaptureEnd, DeviceManager, PlaybackEnd, Switch};
use crate::device::virtual_device::VirtualBackend;
use crate::device::{DeviceChoice, Direction};
use crate::level::rms;
use crate::ring::AudioPacket;
use crate::worker::{Command, PLAYBACK_TARGET_MS, WorkerConfig, WorkerCore, WorkerHandles};

const MIC: TrackId = TrackId(1);

/// A worker on virtual devices, stepped every 2 ms, with the network at work
/// from the first block and the gate open for everything.
struct Room {
    devices: VirtualBackend,
    manager: DeviceManager<VirtualBackend>,
    worker: WorkerCore,
    handles: WorkerHandles,
    now_us: i64,
}

impl Room {
    fn new(denoiser: Denoiser) -> Self {
        let devices = VirtualBackend::null();
        let mut manager = DeviceManager::new(devices.clone());
        let playback = open_playback(&mut manager);
        let (mut worker, handles) = WorkerCore::new(WorkerConfig::new(MIC)).expect("the worker");
        worker.capture = CaptureChain::with_denoiser(MIC, denoiser).expect("the chain");
        worker.capture.gate_mut().set_enabled(false);
        let mut room = Self {
            devices,
            manager,
            worker,
            handles,
            now_us: 0,
        };
        room.tell(Command::SetPlayback(Some(playback)));
        room
    }

    fn tell(&mut self, command: Command) {
        self.handles.commands.push(command).expect("room");
    }

    /// Opens the microphone (again), as another device would be.
    fn open_microphone(&mut self) {
        self.manager.close(Direction::Capture);
        let Switch::Switched(end) = self.manager.switch_capture(DeviceChoice::Default) else {
            panic!("the microphone opens");
        };
        self.manager.start().expect("the streams start");
        self.tell(Command::SetCapture(Some(end)));
    }

    /// Lets so much time pass and gives back what was sent.
    fn run(&mut self, ms: usize) -> Vec<AudioPacket> {
        let mut sent = Vec::new();
        for _ in 0..ms / 2 {
            self.devices.advance(96);
            self.now_us += 2_000;
            self.worker.step(self.now_us);
            sent.extend(std::iter::from_fn(|| self.handles.outgoing.pop()));
        }
        sent
    }
}

/// The microphone runs at this rate.
const CD_RATE: u32 = 44_100;

fn open_playback(manager: &mut DeviceManager<VirtualBackend>) -> PlaybackEnd {
    let Switch::Switched(end) = manager.switch_playback(DeviceChoice::Default) else {
        panic!("the speakers open");
    };
    end
}

fn tone(ms: usize) -> Vec<f32> {
    (0..ms * 48)
        .map(|n| 0.5 * (n as f32 * core::f32::consts::TAU * 300.0 / 48_000.0).sin())
        .collect()
}

/// The loudest that a listener who hears only these packets hears.
fn heard(packets: &[AudioPacket]) -> f32 {
    let mut decoder = Decoder::new(ChannelLayout::Mono).expect("a decoder");
    let mut pcm = [0.0; OPUS_FRAME_SIZE];
    packets
        .iter()
        .map(|packet| {
            decoder.decode(packet.payload(), &mut pcm).expect("decode");
            rms(&pcm)
        })
        .fold(0.0, f32::max)
}

/// The least the devices go on between two steps of a worker that is free.
const STEP_MS: u64 = 5;

/// -80 dB.
const SILENT: f32 = 1e-4;

/// A room in which somebody has just been heard for so long.
fn loud_room(ms: usize) -> Room {
    let mut room = Room::new(Denoiser::loaded().expect("the model"));
    room.open_microphone();
    room.devices.feed_capture(&tone(ms));
    assert!(heard(&room.run(ms)) > 0.01);
    room
}

/// One microphone hears somebody, it is closed, and another room is entered
/// with one that hears nothing.
#[test]
fn a_new_microphone_sends_nothing_of_the_one_before() {
    let mut room = loud_room(606);
    room.tell(Command::SetCapture(None::<CaptureEnd>));
    room.run(500);
    room.tell(Command::ResetSequence);
    room.tell(Command::SetTrack(TrackId(2)));
    room.open_microphone();
    let sent = room.run(400);
    assert!(sent.len() > 15, "{} packets", sent.len());
    assert!(heard(&sent) < SILENT, "{}", heard(&sent));
}

/// The same without the commands that say so otherwise.
#[test]
fn a_microphone_that_is_replaced_at_once_leaves_nothing() {
    let mut room = loud_room(606);
    room.open_microphone();
    let sent = room.run(400);
    assert!(sent.len() > 15, "{} packets", sent.len());
    assert!(heard(&sent) < SILENT, "{}", heard(&sent));
}

/// Sending ends and begins between two steps of the worker. The user goes on
/// speaking until then: the ring of the device, the block that is being
/// filled, the network and the encoder hold sound.
#[test]
fn what_was_heard_before_the_outlet_changed_does_not_go_there() {
    let mut room = loud_room(606);
    let outlet = Arc::clone(&room.worker.outlet);
    let before = outlet.number();
    // 30 ms more that the worker has not read.
    room.devices.feed_capture(&tone(30));
    room.devices.advance(30 * 48);
    outlet.change();
    outlet.change();
    let sent = room.run(400);
    assert!(sent.len() > 15, "{} packets", sent.len());
    assert!(heard(&sent) < SILENT, "{}", heard(&sent));
    assert!(sent.iter().all(|packet| packet.outlet() == before + 2));
}

/// The converter of a microphone at another rate holds the last 16 samples
/// for its filter. Without suppression and echo cancellation nothing after it
/// would hide them.
#[test]
fn what_the_rate_converter_held_does_not_go_to_the_next_outlet() {
    let mut room = Room::new(Denoiser::new());
    room.tell(Command::SetDenoise(false));
    room.devices.set_rates(CD_RATE, 48_000);
    room.open_microphone();
    // The worker has read all of it, and there is silence from then on.
    room.devices.feed_capture(&tone(500));
    assert!(heard(&room.run(500)) > 0.01);
    room.worker.outlet.change();
    let sent = room.run(400);
    assert!(sent.len() > 15, "{} packets", sent.len());
    assert!(heard(&sent) < SILENT, "{}", heard(&sent));
}

/// What is forgotten has passed in time: the voice stays in step with the
/// picture it belongs to.
#[test]
fn the_capture_clock_runs_on_over_what_was_forgotten() {
    let mut room = loud_room(606);
    room.devices.advance(30 * 48);
    room.worker.outlet.change();
    let sent = room.run(100);
    let first = sent[0].header.timestamp;
    // 606 ms and 30 ms had passed and the 2 ms of the step that saw it, and
    // the network is 30 ms late.
    assert_eq!(first, (606 + 30 + 2 - 30) * 48);
}

/// The computer is too slow for the network, for good, and only shows it in
/// the call. What the speakers miss is what two blocks take beyond what is
/// kept ahead for them, a few times in a call and not for ever.
#[test]
fn a_network_that_is_too_slow_takes_little_from_the_speakers() {
    for takes_ms in [12, 30] {
        let takes = Duration::from_millis(takes_ms);
        let (denoiser, slow_blocks) = Denoiser::slow_in_a_call(takes);
        let mut room = Room::new(denoiser);
        room.open_microphone();
        let table = Arc::clone(room.worker.diagnostics());
        // Twelve minutes of the devices, longer than all rests. While the
        // worker is at a step they go on by what the network took for it, and
        // not by what this machine took: it has other things to do as well.
        let mut device_ms = 0;
        let mut played = 0;
        let mut slow_before = 0;
        while device_ms < 720_000 {
            let deadline = Instant::now() + Duration::from_secs(60);
            while room.worker.capture.denoiser().waits_for_a_network() {
                // The other thread needs time that is no sound.
                assert!(Instant::now() < deadline, "no network");
                std::thread::sleep(Duration::from_micros(100));
            }
            room.worker.step(device_ms as i64 * 1_000);
            let slow = slow_blocks.load(Ordering::Relaxed);
            device_ms += (u64::from(slow - slow_before) * takes_ms).max(STEP_MS);
            slow_before = slow;
            let due = device_ms as usize * 48;
            room.devices.advance(due - played);
            played = due;
            while room.handles.outgoing.pop().is_some() {}
        }
        assert_eq!(room.worker.capture.suppression(), SuppressionState::TooSlow);
        let tries = RESTS.len() as u64 + 1;
        assert_eq!(u64::from(slow_before), u64::from(OVERRUNS) * tries);
        // Two slow blocks may come in one step.
        let a_try = u64::from(OVERRUNS) * takes_ms - u64::from(PLAYBACK_TARGET_MS);
        let most = tries * a_try;
        let lost = table.dropouts().playback.lost_ms();
        assert!(
            lost <= most,
            "{lost} ms of {most} with {takes_ms} ms a block"
        );
        assert_eq!(
            table.dropouts().capture.count,
            0,
            "the microphone lost nothing"
        );
        let blocks = room.handles.shared.capture_blocks();
        assert!(
            played / FRAME_SIZE - blocks as usize <= 1,
            "{blocks} blocks"
        );
    }
}

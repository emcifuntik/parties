//! The audio service of an engine without any server: devices, settings
//! and the input meter (`docs/rust-rewrite/08-client-design.md` sections 2
//! and 4).
//!
//! The devices are the virtual ones of `parties-audio`. A test plugs them
//! in and out, makes one refuse to open and changes the default, as an
//! operating system would; no device of the machine is opened.

mod support;

use core::time::Duration;

use parties_audio::device::virtual_device::VirtualBackend;
use parties_audio::device::{DeviceList, Direction, StreamStatus};
use parties_core::audio::MAX_VOLUME;
use parties_core::limits::{LEVEL_INTERVAL, TEST_SOUND, TEST_SOUND_TAIL};
use parties_core::{
    AudioControl, AudioSettings, AudioState, DeviceChoice, DeviceError, DeviceId, DeviceInfo,
    DeviceProblem, InputMode,
};
use parties_store::settings::VoiceSettings;
use support::sound::{HEARD, amplitude, peak, tone};
use support::{Client, config, soon};

fn device(id: &str, name: &str) -> DeviceInfo {
    DeviceInfo::new(id, name)
}

fn list(devices: &[DeviceInfo], default: &str) -> DeviceList {
    DeviceList {
        devices: devices.to_vec(),
        default: Some(DeviceId::new(default)),
    }
}

fn specific(id: &str) -> DeviceChoice {
    DeviceChoice::Specific(DeviceId::new(id))
}

/// An engine on virtual devices: two microphones and two outputs.
fn engine() -> (Client, VirtualBackend, AudioControl) {
    let devices = two_of_each();
    let client = Client::with_audio(31, config(), devices.clone());
    let audio = client.engine.audio();
    (client, devices, audio)
}

/// Virtual devices: two microphones and two outputs.
fn two_of_each() -> VirtualBackend {
    let devices = VirtualBackend::null();
    devices.set_devices(
        Direction::Capture,
        list(
            &[
                device("desk", "Desk microphone"),
                device("headset", "Headset"),
            ],
            "desk",
        ),
    );
    devices.set_devices(
        Direction::Playback,
        list(
            &[
                device("speakers", "Speakers"),
                device("phones", "Headphones"),
            ],
            "speakers",
        ),
    );
    devices
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_devices_of_the_last_run_are_found_by_name() {
    // The client database remembers two devices by name. One of them is
    // there; the other was unplugged since.
    let saved = VoiceSettings {
        input_device: Some("Headset".to_owned()),
        output_device: Some("Studio monitors".to_owned()),
        output_volume: 60,
        ..VoiceSettings::default()
    };
    let devices = two_of_each();
    let client = Client::with_saved_audio(32, devices.clone(), &saved);
    let mut audio = client.engine.audio();
    assert!((audio.state().settings.output_volume - 0.6).abs() < 1e-6);

    // Listed: the name that is there stands for its device, the other is
    // still wanted.
    let state = until(&mut audio, |state| state.input.devices.len() == 2).await;
    assert_eq!(state.input.choice, specific("headset"));
    assert_eq!(state.input.wanted_name, None);
    assert_eq!(state.output.choice, DeviceChoice::Default);
    assert_eq!(state.output.wanted_name.as_deref(), Some("Studio monitors"));

    // Running: the headset, and the default output with the reason.
    audio.set_monitoring(true);
    let state = until(&mut audio, |state| {
        state.running && state.output.active.is_some()
    })
    .await;
    assert_eq!(active(&state), (Some("Headset"), Some("Speakers")));
    assert_eq!(state.input.problem, None);
    assert_eq!(
        state.output.problem,
        Some(DeviceProblem::FellBack {
            wanted: "Studio monitors".to_owned(),
            error: None,
        })
    );

    // The monitors are plugged in: they are used, and the row is as it
    // was.
    devices.set_devices(
        Direction::Playback,
        list(
            &[
                device("speakers", "Speakers"),
                device("monitors", "Studio monitors"),
            ],
            "speakers",
        ),
    );
    let state = until(&mut audio, |state| {
        active(state).1 == Some("Studio monitors")
    })
    .await;
    assert_eq!(state.output.problem, None);
    assert_eq!(state.output.choice, specific("monitors"));
    let stored = client
        .store(|store| store.voice_settings())
        .await
        .expect("the row is read");
    assert_eq!(stored, saved);
}

async fn until(audio: &mut AudioControl, wanted: impl FnMut(&AudioState) -> bool) -> AudioState {
    let state = soon(audio.wait_for(wanted)).await;
    AudioState::clone(&state)
}

fn active(state: &AudioState) -> (Option<&str>, Option<&str>) {
    (
        state
            .input
            .active
            .as_ref()
            .map(|device| device.name.as_str()),
        state
            .output
            .active
            .as_ref()
            .map(|device| device.name.as_str()),
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn devices_are_listed_chosen_followed_and_fall_back() {
    let (_client, devices, mut audio) = engine();

    // The first use of the audio lists the devices. Nothing is open.
    let state = until(&mut audio, |state| {
        state.input.devices.len() == 2 && state.output.devices.len() == 2
    })
    .await;
    assert_eq!(state.input.default, Some(DeviceId::new("desk")));
    assert_eq!(state.output.devices[1].name, "Headphones");
    assert_eq!(state.input.choice, DeviceChoice::Default);
    assert!(!state.running);
    assert_eq!(active(&state), (None, None));
    assert_eq!(devices.opened(Direction::Capture), 0);

    // A choice opens nothing either. The input meter does: the chosen
    // microphone and the default output run.
    audio.set_input_device(specific("headset"));
    let state = until(&mut audio, |state| {
        state.input.choice == specific("headset")
    })
    .await;
    assert!(!state.running);
    audio.set_monitoring(true);
    let state = until(&mut audio, |state| {
        state.running && active(state) == (Some("Headset"), Some("Speakers"))
    })
    .await;
    assert!(state.monitoring);
    assert_eq!(
        (&state.input.problem, &state.output.problem),
        (&None, &None)
    );

    // The headset is unplugged: the default microphone takes over, and
    // the state says what happened. The choice stays the user's.
    devices.set_devices(
        Direction::Capture,
        list(&[device("desk", "Desk microphone")], "desk"),
    );
    let state = until(&mut audio, |state| {
        active(state).0 == Some("Desk microphone") && state.input.problem.is_some()
    })
    .await;
    assert_eq!(
        state.input.problem,
        Some(DeviceProblem::FellBack {
            wanted: "Headset".to_owned(),
            error: None,
        })
    );
    assert_eq!(state.input.choice, specific("headset"));
    assert_eq!(state.input.devices.len(), 1);

    // Plugged in again: it is used again, by itself.
    devices.set_devices(
        Direction::Capture,
        list(
            &[
                device("desk", "Desk microphone"),
                device("headset", "Headset"),
            ],
            "desk",
        ),
    );
    until(&mut audio, |state| {
        active(state).0 == Some("Headset") && state.input.problem.is_none()
    })
    .await;

    // The system's default output changes: it is followed.
    devices.set_devices(
        Direction::Playback,
        list(
            &[
                device("speakers", "Speakers"),
                device("phones", "Headphones"),
            ],
            "phones",
        ),
    );
    devices.set_stream_status(Direction::Playback, StreamStatus::Invalidated);
    let state = until(&mut audio, |state| active(state).1 == Some("Headphones")).await;
    assert_eq!(state.output.choice, DeviceChoice::Default);
    assert_eq!(state.output.default, Some(DeviceId::new("phones")));
    assert_eq!(state.output.problem, None);

    // A device that is there and does not open: the default instead, with
    // the reason.
    devices.set_failing(&DeviceId::new("speakers"), true);
    audio.set_output_device(specific("speakers"));
    let state = until(&mut audio, |state| state.output.problem.is_some()).await;
    assert_eq!(active(&state).1, Some("Headphones"));
    assert!(matches!(
        &state.output.problem,
        Some(DeviceProblem::FellBack { wanted, error: Some(DeviceError::Backend(_)) })
            if wanted == "Speakers"
    ));
    devices.set_failing(&DeviceId::new("speakers"), false);
    audio.set_output_device(DeviceChoice::Default);
    until(&mut audio, |state| {
        state.output.problem.is_none() && active(state).1 == Some("Headphones")
    })
    .await;

    // No microphone at all: nothing is captured, and the state says so.
    devices.set_devices(Direction::Capture, DeviceList::default());
    let state = until(&mut audio, |state| state.input.active.is_none()).await;
    assert_eq!(
        state.input.problem,
        Some(DeviceProblem::Unavailable(DeviceError::NoDevice(
            Direction::Capture
        )))
    );
    assert!(state.running, "the output runs on");

    // The meter is turned off: everything closes.
    audio.set_monitoring(false);
    let state = until(&mut audio, |state| !state.running).await;
    assert_eq!(active(&state), (None, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_microphone_the_user_allows_later_opens_by_itself() {
    let (_client, devices, mut audio) = engine();
    devices.withhold_microphone(Some(DeviceError::NotAnswered));
    audio.set_monitoring(true);
    let problem = |error| Some(DeviceProblem::Unavailable(error));
    let state = until(&mut audio, |state| state.input.problem.is_some()).await;
    assert_eq!(state.input.problem, problem(DeviceError::NotAnswered));
    assert!(state.input.active.is_none());
    // The microphone is listed all the same.
    assert!(!state.input.devices.is_empty());

    // "Don't allow", and then the switch in the settings of the system.
    // Nothing is chosen again in the client meanwhile.
    devices.withhold_microphone(Some(DeviceError::NotAllowed));
    until(&mut audio, |state| {
        state.input.problem == problem(DeviceError::NotAllowed)
    })
    .await;
    devices.withhold_microphone(None);
    let state = until(&mut audio, |state| state.input.active.is_some()).await;
    assert_eq!(state.input.problem, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_input_meter_follows_the_microphone_at_a_bounded_rate() {
    let (_client, devices, mut audio) = engine();
    audio.update_settings(|settings| settings.noise_suppression = false);
    assert_eq!(audio.levels().input, 0.0);
    devices.feed_capture(&tone(440.0, 30.0));
    audio.set_monitoring(true);

    // The tone shows on the meter, and the gate is open for it.
    let loud = soon(async {
        loop {
            let levels = audio.levels_changed().await;
            if levels.input > 0.7 && levels.gate_open {
                break levels;
            }
        }
    })
    .await;
    assert!(loud.input < 0.85, "a tone of -13 dB reads {}", loud.input);

    // The meter is not told more often than its interval: over a second
    // of a microphone whose volume is turned up and down all the time.
    let started = tokio::time::Instant::now();
    let mut updates = 0u32;
    let mut volume = 0.2;
    while started.elapsed() < Duration::from_secs(1) {
        volume = if volume > 1.0 { 0.2 } else { volume + 0.07 };
        audio.update_settings(|settings| settings.input_volume = volume);
        if tokio::time::timeout(Duration::from_millis(5), audio.levels_changed())
            .await
            .is_ok()
        {
            updates += 1;
        }
    }
    let most = (Duration::from_secs(1).as_millis() / LEVEL_INTERVAL.as_millis()) as u32 + 2;
    assert!(
        (2..=most).contains(&updates),
        "{updates} updates in a second"
    );

    // The input volume is in front of the meter: all the way down, the
    // meter is at rest and the gate is closed.
    audio.update_settings(|settings| settings.input_volume = 0.0);
    soon(async {
        loop {
            let levels = audio.levels_changed().await;
            if levels.input == 0.0 && !levels.gate_open {
                break;
            }
        }
    })
    .await;
    // Push-to-talk with the key up: the level shows, the gate is closed.
    audio.update_settings(|settings| {
        settings.input_volume = 1.0;
        settings.input_mode = InputMode::PushToTalk;
    });
    soon(async {
        loop {
            let levels = audio.levels_changed().await;
            if levels.input > 0.7 && !levels.gate_open {
                break;
            }
        }
    })
    .await;
    audio.set_talking(true);
    soon(async {
        loop {
            if audio.levels_changed().await.gate_open {
                break;
            }
        }
    })
    .await;

    // Off: the meter falls back to nothing.
    audio.set_monitoring(false);
    soon(audio.wait_for(|state| !state.running)).await;
    assert_eq!(audio.levels().input, 0.0);
    assert!(!audio.levels().gate_open);
}

/// Words of 300 ms and pauses of 200 ms: a tone of `amplitude`, and next
/// to nothing between.
fn words(amplitude: f32, seconds: usize) -> Vec<f32> {
    (0..seconds * 48_000)
        .map(|n| {
            let word = (n / 4_800) % 5 < 3;
            let level = if word { amplitude } else { amplitude * 0.01 };
            level * (n as f32 * core::f32::consts::TAU * 400.0 / 48_000.0).sin()
        })
        .collect()
}

/// The highest reading of the input meter over `time`.
async fn highest_level(audio: &mut AudioControl, time: Duration) -> f32 {
    let until = tokio::time::Instant::now() + time;
    let mut highest = 0.0_f32;
    while tokio::time::Instant::now() < until {
        if let Ok(levels) =
            tokio::time::timeout(Duration::from_millis(50), audio.levels_changed()).await
        {
            highest = highest.max(levels.input);
        }
    }
    highest
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn automatic_gain_brings_a_quiet_microphone_up_on_the_meter() {
    let (_client, devices, mut audio) = engine();
    // Judged by level: a tone is noise to the suppressor.
    audio.update_settings(|settings| settings.noise_suppression = false);
    // A quiet talker: words at -43 dB, where the meter reads 0.28.
    devices.feed_capture(&words(0.01, 40));
    audio.set_monitoring(true);
    soon(audio.wait_for(|state| state.running)).await;

    // Off, as in a new installation: the words stay where they are.
    let quiet = highest_level(&mut audio, Duration::from_secs(2)).await;
    assert!((0.2..0.36).contains(&quiet), "the words read {quiet}");

    // On: they rise to the target of the gain, -23 dB, where the meter
    // reads 0.62. 20 dB at 10 dB a second of speech.
    audio.update_settings(|settings| settings.automatic_gain = true);
    soon(async {
        loop {
            let levels = audio.levels_changed().await;
            if levels.input > 0.58 {
                break;
            }
        }
    })
    .await;
    // And they stay there: no higher than the target.
    let levelled = highest_level(&mut audio, Duration::from_secs(1)).await;
    assert!(levelled < 0.66, "the words read {levelled}");

    // Off again: back to the level of the microphone.
    audio.update_settings(|settings| settings.automatic_gain = false);
    tokio::time::sleep(Duration::from_millis(300)).await;
    let back = highest_level(&mut audio, Duration::from_secs(1)).await;
    assert!((0.2..0.36).contains(&back), "the words read {back}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn echo_cancellation_and_automatic_gain_are_followed_at_once_and_kept() {
    let (client, devices, mut audio) = engine();
    audio.update_settings(|settings| settings.noise_suppression = false);
    devices.feed_capture(&words(0.01, 40));
    audio.set_monitoring(true);
    soon(audio.wait_for(|state| state.running)).await;
    assert!(!audio.state().settings.automatic_gain);

    // The two switches of the page are settings of the engine's audio
    // like the others.
    audio.update_settings(|settings| {
        settings.automatic_gain = true;
        settings.echo_cancellation = true;
    });
    // The engine's settings say so, and the microphone is levelled.
    let state = until(&mut audio, |state| state.settings.automatic_gain).await;
    assert!(state.settings.echo_cancellation);
    soon(async {
        loop {
            let levels = audio.levels_changed().await;
            if levels.input > 0.58 {
                break;
            }
        }
    })
    .await;

    // Another setting is changed and written a moment later: the two
    // switches are in the row, and the other change too.
    audio.update_settings(|settings| settings.output_volume = 0.5);
    let stored = soon(async {
        loop {
            let voice = client
                .store(|store| store.voice_settings())
                .await
                .expect("the row is read");
            if voice.output_volume == 50 {
                break voice;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert!(stored.automatic_gain && stored.echo_cancellation);

    // One is turned off again.
    audio.update_settings(|settings| settings.automatic_gain = false);
    let state = until(&mut audio, |state| !state.settings.automatic_gain).await;
    assert!(state.settings.echo_cancellation);
    assert!((state.settings.output_volume - 0.5).abs() < 1e-6);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn settings_are_reported_and_kept_in_the_client_database() {
    let (client, _devices, mut audio) = engine();
    // The defaults of the client database.
    let defaults = audio.state().settings;
    assert_eq!(defaults, AudioSettings::default());
    assert_eq!(defaults.input_mode, InputMode::VoiceActivity);
    assert!(defaults.noise_suppression);
    assert!(!defaults.echo_cancellation && !defaults.automatic_gain);

    let wanted = AudioSettings {
        input_mode: InputMode::PushToTalk,
        sensitivity: 0.5,
        noise_suppression: false,
        echo_cancellation: true,
        automatic_gain: true,
        input_volume: 1.5,
        output_volume: 0.8,
    };
    audio.set_settings(wanted);
    let state = until(&mut audio, |state| state.settings != defaults).await;
    assert_eq!(state.settings, wanted);

    // A number out of range is brought into it; one that is none keeps
    // what was set.
    audio.update_settings(|settings| {
        settings.sensitivity = f32::NAN;
        settings.output_volume = 9.0;
        settings.input_volume = -3.0;
    });
    let settings = audio.state().settings;
    assert_eq!(
        (
            settings.sensitivity,
            settings.output_volume,
            settings.input_volume
        ),
        (0.5, MAX_VOLUME, 0.0)
    );

    // The devices, once the lists are there.
    until(&mut audio, |state| state.input.devices.len() == 2).await;
    audio.set_input_device(specific("headset"));
    audio.set_output_device(specific("phones"));

    // The row of the client database follows, a moment later.
    let stored = soon(async {
        loop {
            let voice = client
                .store(|store| store.voice_settings())
                .await
                .expect("the row is read");
            if voice.input_device.is_some() && voice.output_volume == 200 {
                break voice;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    assert_eq!(stored.input_mode, InputMode::PushToTalk);
    assert_eq!(stored.sensitivity_db, -30);
    assert!(!stored.noise_suppression);
    assert!(stored.echo_cancellation && stored.automatic_gain);
    // Devices are kept by name.
    assert_eq!(stored.input_device.as_deref(), Some("Headset"));
    assert_eq!(stored.output_device.as_deref(), Some("Headphones"));

    // Back to the default device: the row forgets the name.
    audio.set_input_device(DeviceChoice::Default);
    soon(async {
        loop {
            let voice = client
                .store(|store| store.voice_settings())
                .await
                .expect("the row is read");
            if voice.input_device.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_changed_right_before_the_end_is_kept() {
    let (client, _devices, audio) = engine();
    audio.update_settings(|settings| {
        settings.input_mode = InputMode::PushToTalk;
        settings.output_volume = 0.5;
    });
    // Closed at once, long before the write that follows a change.
    soon(client.engine.close()).await;
    let stored = client
        .store(|store| store.voice_settings())
        .await
        .expect("the row is read");
    assert_eq!(stored.input_mode, InputMode::PushToTalk);
    assert_eq!(stored.output_volume, 50);
}

/// Waits until the virtual output plays a tone of `hz`.
async fn hears(devices: &VirtualBackend, hz: f64) {
    soon(async {
        loop {
            let _ = devices.take_played();
            tokio::time::sleep(Duration::from_millis(300)).await;
            if amplitude(&devices.take_played(), hz) > HEARD {
                break;
            }
        }
    })
    .await;
}

/// A peak below which nothing is heard: -60 dB, a three-hundredth of the
/// tone a test feeds.
const FAINT: f32 = 0.001;

/// What the virtual output plays in the next `time`, as its largest
/// sample, after what was on its way to it has been played.
async fn loudest(devices: &VirtualBackend, time: Duration) -> f32 {
    tokio::time::sleep(Duration::from_millis(400)).await;
    let _ = devices.take_played();
    tokio::time::sleep(time).await;
    peak(&devices.take_played())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_microphone_test_plays_the_microphone_on_the_chosen_output() {
    const HZ: f64 = 440.0;
    let (_client, devices, mut audio) = engine();
    devices.record_playback(true);
    // A sine is noise to the suppressor: it would be taken out.
    audio.update_settings(|settings| settings.noise_suppression = false);
    devices.feed_capture(&tone(HZ, 120.0));

    // The input meter alone plays nothing: the microphone is measured.
    audio.set_monitoring(true);
    let state = until(&mut audio, |state| state.running).await;
    assert!(!state.microphone_test);
    assert_eq!(loudest(&devices, Duration::from_millis(500)).await, 0.0);

    // The test: the microphone is heard on the output, with no session.
    audio.set_microphone_test(true);
    let state = until(&mut audio, |state| state.microphone_test).await;
    assert_eq!(active(&state), (Some("Desk microphone"), Some("Speakers")));
    hears(&devices, HZ).await;

    // Another output and another microphone are chosen while it runs:
    // they take over, and the test goes on.
    audio.set_output_device(specific("phones"));
    audio.set_input_device(specific("headset"));
    let state = until(&mut audio, |state| {
        active(state) == (Some("Headset"), Some("Headphones"))
    })
    .await;
    assert!(state.microphone_test && state.running);
    hears(&devices, HZ).await;

    // The chain is the one of a call. With the input volume all the way
    // down nothing is heard, but what the codec makes of silence;
    // push-to-talk does not ask for its key.
    audio.update_settings(|settings| settings.input_volume = 0.0);
    let left = loudest(&devices, Duration::from_millis(500)).await;
    assert!(left < FAINT, "a peak of {left}");
    audio.update_settings(|settings| {
        settings.input_volume = 1.0;
        settings.input_mode = InputMode::PushToTalk;
    });
    hears(&devices, HZ).await;

    // The output volume is the volume of the test.
    audio.update_settings(|settings| settings.output_volume = 0.0);
    let left = loudest(&devices, Duration::from_millis(500)).await;
    assert!(left < FAINT, "a peak of {left}");
    audio.update_settings(|settings| settings.output_volume = 1.0);
    hears(&devices, HZ).await;

    // The meter is turned off: the test alone keeps the devices open.
    audio.set_monitoring(false);
    until(&mut audio, |state| !state.monitoring).await;
    hears(&devices, HZ).await;
    assert!(audio.state().running);

    // Off: everything closes, and nothing more is heard.
    audio.set_microphone_test(false);
    let state = until(&mut audio, |state| !state.running).await;
    assert!(!state.microphone_test);
    assert_eq!(active(&state), (None, None));
    assert_eq!(loudest(&devices, Duration::from_millis(500)).await, 0.0);

    // The meter again, after a test: the microphone is not heard.
    audio.set_monitoring(true);
    until(&mut audio, |state| state.running).await;
    assert_eq!(loudest(&devices, Duration::from_millis(500)).await, 0.0);
}

/// Asks for the test sound and waits until it has been played. Returns
/// the state while it played and what the output was given.
async fn test_sound(devices: &VirtualBackend, audio: &mut AudioControl) -> (AudioState, Vec<f32>) {
    let _ = devices.take_played();
    audio.play_test_sound();
    let playing = until(audio, |state| state.output_test).await;
    until(audio, |state| !state.output_test).await;
    (playing, devices.take_played())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_test_sound_plays_on_the_chosen_output_at_its_volume() {
    let (_client, devices, mut audio) = engine();
    devices.record_playback(true);
    audio.set_output_device(specific("phones"));

    // Nothing runs: the output is opened for the sound, the microphone is
    // not, and everything closes after it.
    let started = tokio::time::Instant::now();
    let (playing, played) = test_sound(&devices, &mut audio).await;
    assert!(playing.running);
    assert_eq!(active(&playing), (None, Some("Headphones")));
    assert!(started.elapsed() >= TEST_SOUND + TEST_SOUND_TAIL);
    let state = until(&mut audio, |state| !state.running).await;
    assert_eq!(active(&state), (None, None));
    assert_eq!(devices.opened(Direction::Capture), 0);
    assert_eq!(devices.opened(Direction::Playback), 1);
    // The sound is read by its loudest sample, the start of a note: how
    // much of its tail is heard depends on when the threads that play it
    // ran, on a busy machine, and its notes always start.
    let loud = peak(&played);
    assert!((0.1..0.5).contains(&loud), "peak {loud}");

    // Half the output volume is 10 dB less (the volume curve): a third
    // of the amplitude.
    audio.update_settings(|settings| settings.output_volume = 0.5);
    let (_, played) = test_sound(&devices, &mut audio).await;
    let soft = peak(&played);
    assert!((0.22..0.45).contains(&(soft / loud)), "{loud} to {soft}");
    until(&mut audio, |state| !state.running).await;

    // With the meter on, as on the settings page: the microphone runs, the
    // sound plays, and the devices stay open after it.
    audio.update_settings(|settings| settings.output_volume = 1.0);
    audio.set_monitoring(true);
    let both = |state: &AudioState| state.input.active.is_some() && state.output.active.is_some();
    until(&mut audio, both).await;
    let opened = devices.opened(Direction::Playback);
    let (playing, played) = test_sound(&devices, &mut audio).await;
    assert_eq!(
        active(&playing),
        (Some("Desk microphone"), Some("Headphones"))
    );
    assert!(peak(&played) > loud * 0.7, "{loud} to {}", peak(&played));
    let state = audio.state();
    assert!(state.running && state.input.active.is_some());
    assert_eq!(devices.opened(Direction::Playback), opened);
    audio.set_monitoring(false);
    until(&mut audio, |state| !state.running).await;

    // No output at all: nothing is played, the state says why, and the
    // sound is not kept for later.
    devices.set_devices(Direction::Playback, DeviceList::default());
    let _ = devices.take_played();
    audio.play_test_sound();
    let state = until(&mut audio, |state| {
        !state.running
            && state.output.problem
                == Some(DeviceProblem::Unavailable(DeviceError::NoDevice(
                    Direction::Playback,
                )))
    })
    .await;
    assert!(!state.output_test);
    devices.set_devices(
        Direction::Playback,
        list(&[device("speakers", "Speakers")], "speakers"),
    );
    audio.set_monitoring(true);
    until(&mut audio, |state| state.output.active.is_some()).await;
    assert_eq!(loudest(&devices, Duration::from_millis(500)).await, 0.0);
    assert!(!audio.state().output_test);
}

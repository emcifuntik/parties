//! What the window says when a telephone call, or anything else, takes the
//! sound of a phone, or its microphone alone.

use parties_core::{DeviceError, DeviceInfo, DeviceProblem};

use super::super::limits::{MICROPHONE_AWAY_AFTER, TOAST_LIFETIME};
use super::super::source::AudioData;
use super::super::testing::{NOW, one_party};
use super::*;
use crate::model::ToastKind;

const PAUSED: &str = "The sound is paused. Parties keeps trying to bring it back.";
const MICROPHONE_OFF: &str =
    "Your microphone is off for now, and nobody hears you. Parties keeps trying to turn it on.";

/// The sound of a user in a room, whose devices run or were taken.
fn audio(microphone_taken: bool, speakers_taken: bool) -> AudioData {
    let interrupted = Some(DeviceProblem::Unavailable(DeviceError::Interrupted));
    let mut audio = one_party().audio;
    for (device, taken) in [
        (&mut audio.input, microphone_taken),
        (&mut audio.output, speakers_taken),
    ] {
        if taken {
            device.problem = interrupted.clone();
        } else {
            device.active = Some(DeviceInfo::new("device", "Device"));
        }
    }
    audio
}

/// The window, and the sound it was told of last.
struct Window {
    view: ViewState,
    audio: AudioData,
    now: i64,
}

impl Window {
    fn new() -> Self {
        Self {
            view: ViewState::new(true, "Mila"),
            audio: audio(false, false),
            now: NOW,
        }
    }

    fn told(&mut self, after: AudioData) {
        let before = core::mem::replace(&mut self.audio, after);
        audio_changed(&mut self.view, &before, &self.audio, self.now);
    }

    /// Lets time pass, with the turns the window asks for itself.
    fn wait(&mut self, ms: i64) {
        let until = self.now + ms;
        while let Some(next) = self.view.next_expiry().filter(|&next| next <= until) {
            self.now = next;
            assert!(self.view.expire_toasts(next), "a turn for nothing");
        }
        self.now = until;
    }

    fn says(&self) -> Vec<&str> {
        let toasts = self.view.toasts.iter();
        toasts
            .map(|entry| {
                assert_eq!(entry.toast.kind, ToastKind::Failed);
                entry.toast.text.as_str()
            })
            .collect()
    }
}

fn ms(time: core::time::Duration) -> i64 {
    i64::try_from(time.as_millis()).expect("a short time")
}

#[test]
fn an_interruption_of_both_directions_is_said_once_and_its_end_is_not() {
    let mut window = Window::new();
    // The engine closes the microphone first, and then the speakers.
    window.told(audio(true, false));
    assert!(window.says().is_empty());
    window.wait(500);
    assert!(window.says().is_empty());
    window.told(audio(true, true));
    assert_eq!(window.says(), [PAUSED]);
    window.wait(ms(TOAST_LIFETIME) * 10);
    assert!(window.says().is_empty(), "the microphone is not said too");
    // They come back one after the other, too, whichever is first.
    window.told(audio(true, false));
    window.wait(500);
    assert!(window.says().is_empty());
    window.told(audio(false, false));
    window.wait(ms(MICROPHONE_AWAY_AFTER) * 10);
    assert!(window.says().is_empty());
}

#[test]
fn a_sound_the_system_gives_in_a_moment_is_not_said() {
    let mut window = Window::new();
    let awaited = Some(DeviceProblem::Unavailable(DeviceError::Awaited));
    let mut waits = audio(false, false);
    for device in [&mut waits.input, &mut waits.output] {
        device.problem.clone_from(&awaited);
        device.active = None;
    }
    // On the way into the room, and after a telephone call.
    window.told(waits.clone());
    window.wait(ms(MICROPHONE_AWAY_AFTER) * 10);
    window.told(audio(false, false));
    assert!(window.says().is_empty());
    window.told(audio(true, true));
    window.wait(ms(TOAST_LIFETIME) * 10);
    window.told(waits);
    window.wait(ms(MICROPHONE_AWAY_AFTER) * 10);
    assert!(window.says().is_empty());
}

#[test]
fn a_microphone_that_alone_is_off_is_said_once_until_it_is_back() {
    let mut window = Window::new();
    window.told(audio(true, false));
    // The engine tries once a second, and tells its state each time.
    for _ in 0..60 {
        window.wait(1_000);
        window.told(audio(true, false));
    }
    assert_eq!(window.says(), [MICROPHONE_OFF]);
    assert_eq!(window.view.next_expiry(), None, "it stays");
    window.told(audio(false, false));
    assert!(window.says().is_empty());
    window.wait(60_000);
    assert!(window.says().is_empty());
}

#[test]
fn a_notice_about_the_microphone_leaves_with_what_it_is_about() {
    // The speakers stop as well: that is another notice.
    let mut window = Window::new();
    window.told(audio(true, false));
    window.wait(ms(MICROPHONE_AWAY_AFTER));
    window.told(audio(true, true));
    assert_eq!(window.says(), [PAUSED]);

    // The user leaves the room. The engine closes the devices and keeps
    // the last problem.
    let mut window = Window::new();
    window.told(audio(true, false));
    window.wait(ms(MICROPHONE_AWAY_AFTER));
    assert_eq!(window.says(), [MICROPHONE_OFF]);
    let mut left = audio(true, false);
    left.output.active = None;
    window.told(left);
    assert!(window.says().is_empty());

    // The user puts it away, and it does not come back.
    let mut window = Window::new();
    window.told(audio(true, false));
    window.wait(ms(MICROPHONE_AWAY_AFTER));
    window.view.toasts.clear();
    window.told(audio(true, false));
    window.wait(60_000);
    assert!(window.says().is_empty());
}

#[test]
fn a_microphone_that_does_not_open_for_good_is_said_as_before() {
    // On a desktop nothing is ever paused.
    let mut window = Window::new();
    let mut broken = audio(false, false);
    let error = DeviceError::Backend("unplugged".to_owned());
    broken.input.problem = Some(DeviceProblem::Unavailable(error));
    window.told(broken);
    assert_eq!(window.says(), ["The microphone cannot be used."]);
    window.wait(ms(TOAST_LIFETIME) * 10);
    assert!(window.says().is_empty());
}

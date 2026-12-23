//! What the window says when a telephone call takes the sound of a phone.

use parties_core::{DeviceError, DeviceProblem};

use super::super::testing::{NOW, one_party};
use super::*;
use crate::model::ToastKind;

#[test]
fn an_interruption_of_both_directions_is_said_once_and_its_end_is_not() {
    let before = one_party().audio;
    let interrupted = Some(DeviceProblem::Unavailable(DeviceError::Interrupted));
    let mut view = ViewState::new(true, "Mila");

    // The engine closes the microphone first, and then the speakers.
    let mut microphone = before.clone();
    microphone.input.problem = interrupted.clone();
    audio_changed(&mut view, &before, &microphone, NOW);
    let mut both = microphone.clone();
    both.output.problem = interrupted;
    audio_changed(&mut view, &microphone, &both, NOW);

    let said: Vec<(&str, ToastKind)> = view
        .toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect();
    assert_eq!(said, [("Paused during a phone call.", ToastKind::Failed)]);

    audio_changed(&mut view, &both, &before, NOW);
    assert_eq!(view.toasts.len(), 1);
}

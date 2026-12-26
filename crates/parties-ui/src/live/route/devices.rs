//! The devices outside a room: the two tests of the Voice and audio page,
//! and the camera of the Video and sharing page. And what the window says
//! of a sound device that is not as the user chose ([`audio_changed`]).
//!
//! - **The microphone test** is the engine's: the user hears their own
//!   microphone on the output device, through the chain a room hears.
//!   The window turns it on and off, and turns it off when the page
//!   leaves the view ([`devices_upkeep`]). A room the user is in hears
//!   them as before meanwhile.
//! - **The test sound** plays once, on the output device, at the output
//!   volume. A press while it plays starts it again.
//! - **The cameras** are listed when the Video and sharing page comes
//!   into view and when its list of cameras opens; the page forgets them
//!   when it leaves the view. The camera the page is about is the one the
//!   client database names, while it is there, else the first.
//! - **The preview** opens that camera in the engine, outside a room, in
//!   the size and at the rate the page shows ([`cameras::preview_format`]).
//!   It follows the three lists while it runs, ends when the page leaves
//!   the view, and is refused while the user's camera is shared into a
//!   room: the room has the camera then. What the engine says of it is
//!   the truth ([`camera_preview_changed`]): the page shows the preview
//!   as on at once, and takes the engine's word when it comes.

use parties_core::{
    Camera, CameraPreviewState, DeviceError, DeviceProblem, ShareKind as VideoKind,
};
use parties_store::Settings;

use super::video::shown;
use crate::live::cameras;
use crate::live::effect::Effect;
use crate::live::project::meter_in_view;
use crate::live::source::{AudioData, Sources};
use crate::live::text;
use crate::live::view::{CameraList, ViewState};
use crate::model::{ListField, SettingsPage};
use crate::msg;

/// Whether the Video and sharing page is in view: its cameras are listed
/// and its preview may run only then.
pub fn video_page_in_view(view: &ViewState) -> bool {
    view.shows_settings(SettingsPage::VideoAndSharing)
}

/// The camera the Video and sharing page is about, once the engine has
/// listed the cameras: the one `settings` name, while it is there, else
/// the first.
pub fn chosen_camera<'a>(view: &'a ViewState, settings: &Settings) -> Option<&'a Camera> {
    view.cameras
        .as_ref()?
        .chosen(settings.video.camera_device.as_deref())
}

/// The preview of the camera the page is about, as the effect that
/// starts it. `None` without a camera.
pub fn start_preview(view: &ViewState, settings: &Settings) -> Option<Effect> {
    let camera = chosen_camera(view, settings)?;
    Some(Effect::StartCameraPreview {
        format: cameras::preview_format(camera, &settings.video),
        camera: Box::new(camera.clone()),
    })
}

/// The preview follows a change of the camera, its size or its rate:
/// `settings` are the settings after the change. Nothing while no preview
/// is asked for.
pub fn follow_preview(view: &ViewState, settings: &Settings) -> Option<Effect> {
    if view.camera_preview && video_page_in_view(view) {
        start_preview(view, settings)
    } else {
        None
    }
}

/// Whether the user's camera is shared into a room: the room has the
/// camera, and a preview would take it away.
fn camera_shared(sources: &Sources) -> bool {
    sources
        .sessions
        .iter()
        .any(|session| session.data.shares.contains(VideoKind::Camera))
}

/// What every turn keeps true of the tests and the camera: the microphone
/// test ends when its page leaves the view, the cameras are asked for when
/// the Video and sharing page comes into view, and the preview and the
/// list end when it leaves.
pub fn devices_upkeep(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    let mut effects = Vec::new();
    if sources.audio.microphone_test && !meter_in_view(view) {
        effects.push(Effect::SetMicrophoneTest(false));
    }
    if video_page_in_view(view) {
        if view.cameras.is_none() {
            view.cameras = Some(CameraList::default());
            effects.push(Effect::ListCameras);
        }
    } else {
        view.cameras = None;
        if view.camera_preview {
            view.camera_preview = false;
            effects.push(Effect::StopCameraPreview);
        }
    }
    effects
}

/// "Test microphone": on, or off again.
pub(super) fn test_microphone(view: &ViewState, sources: &Sources) -> Vec<Effect> {
    let on = !sources.audio.microphone_test;
    // The test belongs to its page: a command from anywhere else turns
    // nothing on.
    if on && !meter_in_view(view) {
        return Vec::new();
    }
    vec![Effect::SetMicrophoneTest(on)]
}

/// "Start preview" and "Stop preview".
pub(super) fn set_camera_preview(
    view: &mut ViewState,
    sources: &Sources,
    on: bool,
    now_ms: i64,
) -> Vec<Effect> {
    if !on {
        view.camera_preview = false;
        return vec![Effect::StopCameraPreview];
    }
    if !video_page_in_view(view) {
        return Vec::new();
    }
    if camera_shared(sources) {
        view.failed(msg::camera_in_use_in_room(), now_ms);
        return Vec::new();
    }
    match &view.cameras {
        // The engine has not answered yet: the preview starts when it
        // has ([`cameras_listed`]).
        Some(list) if !list.listed => {
            view.camera_preview = true;
            Vec::new()
        }
        _ => match start_preview(view, &sources.client.settings) {
            Some(start) => {
                view.camera_preview = true;
                vec![start]
            }
            None => {
                view.failed(msg::camera_not_found(), now_ms);
                Vec::new()
            }
        },
    }
}

/// The list of cameras opens: the engine is asked again, so that a camera
/// that was plugged in since shows up.
pub(super) fn camera_list_opened(view: &ViewState) -> Vec<Effect> {
    if video_page_in_view(view) {
        vec![Effect::ListCameras]
    } else {
        Vec::new()
    }
}

/// The engine listed the cameras. A preview that waited for the list
/// starts; a list of cameras that is open and has nothing to offer any
/// more closes.
pub(super) fn cameras_listed(
    view: &mut ViewState,
    sources: &Sources,
    cameras: Vec<Camera>,
    now_ms: i64,
) -> Vec<Effect> {
    // The page left the view meanwhile: nobody asked.
    let Some(list) = &mut view.cameras else {
        return Vec::new();
    };
    let waited = !list.listed;
    list.listed = true;
    list.cameras = cameras
        .into_iter()
        .map(|camera| Camera {
            // A name is text of the system: shown, never interpreted.
            name: shown(&camera.name),
            ..camera
        })
        .collect();
    if list.cameras.is_empty() && view.open_list == Some(ListField::Camera) {
        view.open_list = None;
    }
    if !(waited && view.camera_preview) {
        return Vec::new();
    }
    match start_preview(view, &sources.client.settings) {
        Some(start) => vec![start],
        None => {
            view.camera_preview = false;
            view.failed(msg::camera_not_found(), now_ms);
            Vec::new()
        }
    }
}

/// What a change of the engine's camera preview makes of the page: the
/// engine's word is the truth. A camera that did not open, or broke, is
/// said once; a preview that ended because the camera went to a room is
/// shown as off; a preview that runs with its page out of view is ended.
pub fn camera_preview_changed(
    view: &mut ViewState,
    before: &CameraPreviewState,
    after: &CameraPreviewState,
    now_ms: i64,
) -> Vec<Effect> {
    if before == after {
        return Vec::new();
    }
    if !video_page_in_view(view) {
        view.camera_preview = false;
        return if after.active() {
            vec![Effect::StopCameraPreview]
        } else {
            Vec::new()
        };
    }
    // A preview that waits for the list of cameras has not been started
    // yet: the engine says nothing of it.
    let waiting = view.cameras.as_ref().is_some_and(|list| !list.listed);
    if !waiting {
        view.camera_preview = after.active();
    }
    if let CameraPreviewState::Failed(error) = after {
        view.failed(text::camera_preview_failed(error), now_ms);
    }
    Vec::new()
}

/// What a change of the engine's audio makes the window say: a device the
/// user chose that is not there any more, a direction that does not open.
pub fn audio_changed(view: &mut ViewState, before: &AudioData, after: &AudioData, now_ms: i64) {
    for (microphone, before, after) in [
        (true, &before.input, &after.input),
        (false, &before.output, &after.output),
    ] {
        if after.problem == before.problem {
            continue;
        }
        match &after.problem {
            Some(DeviceProblem::FellBack { wanted, .. }) => view.failed(
                if microphone {
                    msg::microphone_fell_back(wanted)
                } else {
                    msg::speakers_fell_back(wanted)
                },
                now_ms,
            ),
            // The system asks by itself, in a window of its own, or gives the
            // sound in a moment.
            Some(DeviceProblem::Unavailable(DeviceError::NotAnswered | DeviceError::Awaited)) => {}
            Some(DeviceProblem::Unavailable(DeviceError::NotAllowed)) if microphone => {
                view.failed(
                    if crate::ON_A_MAC {
                        msg::microphone_not_allowed_mac()
                    } else {
                        msg::microphone_not_allowed()
                    },
                    now_ms,
                );
            }
            // Both directions stop at once, and one word is enough. A
            // microphone that stops alone is said below.
            Some(DeviceProblem::Unavailable(DeviceError::Interrupted)) => {
                if !microphone {
                    view.failed(msg::sound_interrupted(), now_ms);
                }
            }
            Some(DeviceProblem::Unavailable(_) | DeviceProblem::UnsupportedRate(_)) => {
                view.failed(
                    if microphone {
                        msg::microphone_unusable()
                    } else {
                        msg::speakers_unusable()
                    },
                    now_ms,
                );
            }
            Some(DeviceProblem::ListFailed(_)) => {
                view.failed(
                    if microphone {
                        msg::microphone_not_listed()
                    } else {
                        msg::speakers_not_listed()
                    },
                    now_ms,
                );
            }
            None => {}
        }
    }
    // Speakers that were taken too are not open.
    let interrupted = Some(DeviceProblem::Unavailable(DeviceError::Interrupted));
    let microphone_alone = after.input.problem == interrupted && after.output.active.is_some();
    view.microphone_is_away(microphone_alone, now_ms);
}

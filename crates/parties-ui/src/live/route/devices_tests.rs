//! The tests of the Voice and audio page, the camera of the Video and
//! sharing page and the encoder it names, on sources made by hand.

use std::sync::Arc;

use parties_core::video::{Backend, CameraMode, CameraPixelFormat, Codec, SourceError};
use parties_core::{
    Camera, CameraFormat, CameraPreviewState, EncoderSurvey, ProbedEncoder, ShareKind as VideoKind,
    ShareSource,
};
use parties_store::settings as stored;

use super::super::effect::Outcome;
use super::super::lists::{choose, listed};
use super::super::project::project;
use super::super::testing::{NOW, data, in_lobby, one_party};
use super::super::text;
use super::*;
use crate::model::{CodecChoice, ListField, SettingsPage, ShellState, ToastKind, VideoSettings};

/// One turn of the driver, as far as these tests go: the command, what
/// the window writes through, and the upkeep of the devices.
fn turn(view: &mut ViewState, sources: &mut Sources, command: Command) -> Vec<Effect> {
    let mut effects = route(view, sources, command, NOW);
    write_through(sources, &effects);
    let kept = devices_upkeep(view, sources);
    write_through(sources, &kept);
    effects.extend(kept);
    effects
}

/// What an effect led to, as a turn of its own.
fn outcome(view: &mut ViewState, sources: &mut Sources, outcome: Outcome) -> Vec<Effect> {
    let mut effects = settle(view, sources, outcome, NOW);
    write_through(sources, &effects);
    let kept = devices_upkeep(view, sources);
    write_through(sources, &kept);
    effects.extend(kept);
    effects
}

/// The engine says where its preview stands, as a turn of its own.
fn preview_says(
    view: &mut ViewState,
    sources: &mut Sources,
    state: CameraPreviewState,
) -> Vec<Effect> {
    let before = core::mem::replace(&mut sources.camera_preview, state);
    camera_preview_changed(view, &before, &sources.camera_preview, NOW)
}

fn on_page(page: SettingsPage) -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Settings;
    view.settings_page = page;
    view
}

fn shown(view: &ViewState, sources: &Sources) -> ShellState {
    project(sources, view, NOW)
}

fn notices(view: &ViewState) -> Vec<(&str, ToastKind)> {
    view.toasts
        .iter()
        .map(|entry| (entry.toast.text.as_str(), entry.toast.kind.clone()))
        .collect()
}

fn mode(width: u32, height: u32, fps: u32) -> CameraMode {
    CameraMode {
        width,
        height,
        rate_num: fps,
        rate_den: 1,
        format: CameraPixelFormat::Nv12,
    }
}

fn camera(id: &str, name: &str, modes: Vec<CameraMode>) -> Camera {
    Camera {
        name: name.to_owned(),
        source: ShareSource::Camera { id: id.into() },
        modes,
    }
}

/// A camera for a desk, Full HD at 30 and 720p at 60, and a small one
/// that stops at 720p and 30.
fn two_cameras() -> Vec<Camera> {
    vec![
        camera(
            "desk",
            "Desk camera",
            vec![mode(1920, 1080, 30), mode(1280, 720, 60)],
        ),
        camera("lid", "Lid camera", vec![mode(1280, 720, 30)]),
    ]
}

/// The Video and sharing page in view, with the cameras listed.
fn video_page(sources: &mut Sources, cameras: Vec<Camera>) -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    turn(&mut view, sources, Command::ShowView(View::Settings));
    let effects = turn(
        &mut view,
        sources,
        Command::ShowSettingsPage(SettingsPage::VideoAndSharing),
    );
    assert_eq!(effects, [Effect::ListCameras]);
    assert!(outcome(&mut view, sources, Outcome::Cameras(cameras)).is_empty());
    view
}

fn labels(field: ListField, view: &ViewState, sources: &Sources) -> (Vec<String>, String) {
    let listed = listed(field, sources, view).expect("the list has something to offer");
    (listed.options, listed.current)
}

// --- Voice and audio ---

#[test]
fn echo_cancellation_and_automatic_gain_are_settings_of_the_engine() {
    let mut sources = one_party();
    let mut view = on_page(SettingsPage::VoiceAndAudio);
    for (command, set) in [
        (
            Command::SetEchoCancellation(true),
            (|audio| audio.echo_cancellation) as fn(&AudioSettings) -> bool,
        ),
        (Command::SetAutomaticGain(true), |audio| {
            audio.automatic_gain
        }),
    ] {
        let effects = turn(&mut view, &mut sources, command.clone());
        let [Effect::SetAudio(audio)] = &effects[..] else {
            panic!("the engine's settings were expected, not {effects:?}");
        };
        assert!(set(audio), "{command:?}");
        assert!(effects.iter().all(Effect::in_order));
        // The same again sets nothing.
        assert!(turn(&mut view, &mut sources, command).is_empty());
    }
    let voice = shown(&view, &sources).voice;
    assert!(voice.echo_cancellation && voice.automatic_gain);
    // The row of the database is the engine's to write.
    assert_eq!(
        sources.client.settings.voice,
        stored::Settings::default().voice
    );
}

#[test]
fn the_test_of_the_microphone_is_on_until_pressed_again_or_its_page_is_left() {
    let mut sources = one_party();
    let mut view = on_page(SettingsPage::VoiceAndAudio);
    assert!(!shown(&view, &sources).voice.microphone_test);

    let effects = turn(&mut view, &mut sources, Command::TestMicrophone);
    assert_eq!(effects, [Effect::SetMicrophoneTest(true)]);
    // What is set of the engine's audio is done in the order it was
    // asked for, and the window keeps it until the engine has it.
    assert!(effects[0].in_order() && effects[0].sets_audio());
    assert!(shown(&view, &sources).voice.microphone_test);

    let effects = turn(&mut view, &mut sources, Command::TestMicrophone);
    assert_eq!(effects, [Effect::SetMicrophoneTest(false)]);
    assert!(!shown(&view, &sources).voice.microphone_test);

    // On again, and another page comes into view: the test ends with it.
    turn(&mut view, &mut sources, Command::TestMicrophone);
    let effects = turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::Keys),
    );
    assert_eq!(effects, [Effect::SetMicrophoneTest(false)]);
    assert!(!sources.audio.microphone_test);
    // And once: the next turn has nothing to end.
    assert!(devices_upkeep(&mut view, &sources).is_empty());

    // Away from its page nothing turns it on.
    assert!(turn(&mut view, &mut sources, Command::TestMicrophone).is_empty());
    assert!(!sources.audio.microphone_test);

    // Leaving Settings ends it as well.
    turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::VoiceAndAudio),
    );
    turn(&mut view, &mut sources, Command::TestMicrophone);
    assert!(sources.audio.microphone_test);
    let effects = turn(&mut view, &mut sources, Command::ShowView(View::Home));
    assert!(effects.contains(&Effect::SetMicrophoneTest(false)));

    // What the engine says of the test does not undo what the window set
    // and the engine has not been told yet.
    let mut set = sources.audio.clone();
    set.microphone_test = true;
    let engine = sources.audio.clone().keeping_what_was_set(&set);
    assert!(engine.microphone_test);
}

#[test]
fn the_test_sound_is_asked_of_the_engine_and_its_button_follows_the_engine() {
    let mut sources = one_party();
    let mut view = on_page(SettingsPage::VoiceAndAudio);
    let effects = turn(&mut view, &mut sources, Command::TestOutput);
    assert_eq!(effects, [Effect::PlayTestSound]);
    assert!(effects[0].in_order());
    // Whether it plays is the engine's to say.
    assert!(!shown(&view, &sources).voice.output_test);
    sources.audio.output_test = true;
    assert!(shown(&view, &sources).voice.output_test);
    // A press while it plays starts it again.
    assert_eq!(
        turn(&mut view, &mut sources, Command::TestOutput),
        [Effect::PlayTestSound]
    );
}

// --- Video and sharing: the cameras ---

#[test]
fn the_cameras_are_listed_for_the_page_and_forgotten_with_it() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    turn(&mut view, &mut sources, Command::ShowView(View::Settings));
    assert_eq!(view.cameras, None, "another page");

    // The page comes into view: the engine is asked, once.
    let effects = turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::VideoAndSharing),
    );
    assert_eq!(effects, [Effect::ListCameras]);
    assert!(devices_upkeep(&mut view, &sources).is_empty());
    assert_eq!(
        shown(&view, &sources).video.camera,
        VideoSettings::looking_for_cameras()
    );
    // Nothing to open before the engine has answered.
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::Camera),
    );
    assert_eq!(view.open_list, None);

    // The answer: the first camera is the one the page is about.
    assert!(outcome(&mut view, &mut sources, Outcome::Cameras(two_cameras())).is_empty());
    assert_eq!(shown(&view, &sources).video.camera, "Desk camera");

    // The list opens with the cameras, and asks the engine again: a
    // camera that was plugged in since shows up while the list is open.
    let effects = turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::Camera),
    );
    assert_eq!(effects, [Effect::ListCameras]);
    assert_eq!(view.open_list, Some(ListField::Camera));
    let mut more = two_cameras();
    more.push(camera("usb", "USB\u{7} camera", Vec::new()));
    outcome(&mut view, &mut sources, Outcome::Cameras(more));
    let open = shown(&view, &sources).open_list.expect("the list is open");
    let offered: Vec<_> = open
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.selected))
        .collect();
    // A name is text of the system: its control characters are not kept.
    assert_eq!(
        offered,
        [
            ("Desk camera", true),
            ("Lid camera", false),
            ("USB camera", false)
        ]
    );

    // A choice is remembered by name, and the page is about it.
    let effects = turn(&mut view, &mut sources, Command::ChooseListOption(1));
    let [Effect::SaveSettings(saved)] = &effects[..] else {
        panic!("the settings are saved, not {effects:?}");
    };
    assert_eq!(saved.video.camera_device.as_deref(), Some("Lid camera"));
    assert_eq!(view.open_list, None);
    assert_eq!(shown(&view, &sources).video.camera, "Lid camera");

    // The camera that was chosen is unplugged: the page is about the
    // first one there is, and the choice counts again when it is back.
    let mut view = video_page(&mut sources, vec![two_cameras().remove(0)]);
    assert_eq!(shown(&view, &sources).video.camera, "Desk camera");
    outcome(&mut view, &mut sources, Outcome::Cameras(two_cameras()));
    assert_eq!(shown(&view, &sources).video.camera, "Lid camera");

    // No camera at all: the page says so, and its list does not open.
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::Camera),
    );
    assert_eq!(view.open_list, Some(ListField::Camera));
    outcome(&mut view, &mut sources, Outcome::Cameras(Vec::new()));
    assert_eq!(view.open_list, None, "nothing left to choose from");
    assert_eq!(
        shown(&view, &sources).video.camera,
        VideoSettings::no_camera()
    );
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::Camera),
    );
    assert_eq!(view.open_list, None);

    // The page leaves the view: the list is forgotten, and an answer
    // that comes late is nobody's.
    turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::Keys),
    );
    assert_eq!(view.cameras, None);
    outcome(&mut view, &mut sources, Outcome::Cameras(two_cameras()));
    assert_eq!(view.cameras, None);
    // Until then the page names the camera that was chosen last.
    assert_eq!(shown(&view, &sources).video.camera, "Lid camera");
}

#[test]
fn the_two_lists_offer_what_the_camera_reaches() {
    let mut sources = one_party();
    let mut view = video_page(&mut sources, two_cameras());
    // The wish of the database: 720p at 30, on the desk camera.
    let video = shown(&view, &sources).video;
    assert_eq!(
        (
            video.camera_resolution.as_str(),
            video.camera_frame_rate.as_str()
        ),
        ("1280 \u{d7} 720 (720p)", "30 fps")
    );
    assert_eq!(
        labels(ListField::CameraResolution, &view, &sources),
        (
            vec![
                "640 \u{d7} 480 (480p)".to_owned(),
                "1280 \u{d7} 720 (720p)".to_owned(),
                "1920 \u{d7} 1080 (1080p)".to_owned()
            ],
            "1280 \u{d7} 720 (720p)".to_owned()
        )
    );
    assert_eq!(
        labels(ListField::CameraFrameRate, &view, &sources),
        (
            vec![
                "15 fps".to_owned(),
                "30 fps".to_owned(),
                "60 fps".to_owned()
            ],
            "30 fps".to_owned()
        )
    );

    // 60 at 720p, then Full HD: the camera gives 30 there, the page says
    // so, and the wish for 60 is kept for a size that reaches it.
    view.open_list = Some(ListField::CameraFrameRate);
    let effects = choose(&mut view, &sources, 2);
    write_through(&mut sources, &effects);
    assert_eq!(
        sources.client.settings.video.camera_frame_rate,
        stored::FrameRate::Fps60
    );
    view.open_list = Some(ListField::CameraResolution);
    let effects = choose(&mut view, &sources, 2);
    write_through(&mut sources, &effects);
    let video = shown(&view, &sources).video;
    assert_eq!(
        (
            video.camera_resolution.as_str(),
            video.camera_frame_rate.as_str()
        ),
        ("1920 \u{d7} 1080 (1080p)", "30 fps")
    );
    assert_eq!(
        labels(ListField::CameraFrameRate, &view, &sources),
        (
            vec!["15 fps".to_owned(), "30 fps".to_owned()],
            "30 fps".to_owned()
        )
    );
    assert_eq!(
        sources.client.settings.video.camera_frame_rate,
        stored::FrameRate::Fps60,
        "the wish stays"
    );

    // The small camera: no Full HD in its list, and the page shows what
    // it gives for the wish. A place in the list is a place among what
    // is offered.
    view.open_list = Some(ListField::Camera);
    let effects = choose(&mut view, &sources, 1);
    write_through(&mut sources, &effects);
    let video = shown(&view, &sources).video;
    assert_eq!(
        (
            video.camera.as_str(),
            video.camera_resolution.as_str(),
            video.camera_frame_rate.as_str()
        ),
        ("Lid camera", "1280 \u{d7} 720 (720p)", "30 fps")
    );
    let (sizes, current) = labels(ListField::CameraResolution, &view, &sources);
    assert_eq!(sizes.len(), 2);
    assert_eq!(current, "1280 \u{d7} 720 (720p)");
    view.open_list = Some(ListField::CameraResolution);
    assert!(
        choose(&mut view, &sources, 2).is_empty(),
        "no third size in this list"
    );
    view.open_list = Some(ListField::CameraResolution);
    let effects = choose(&mut view, &sources, 0);
    write_through(&mut sources, &effects);
    assert_eq!(
        sources.client.settings.video.camera_resolution,
        stored::CameraResolution::P480
    );

    // The lists of the camera menu offer every size and rate: the menu
    // has no camera of the page to ask.
    view.camera = Some(crate::live::view::CameraPick::default());
    assert_eq!(
        labels(ListField::MenuCameraResolution, &view, &sources)
            .0
            .len(),
        stored::CameraResolution::ALL.len()
    );
    assert_eq!(
        labels(ListField::MenuCameraFrameRate, &view, &sources)
            .0
            .len(),
        stored::FrameRate::ALL.len()
    );
}

// --- Video and sharing: the preview ---

#[test]
fn the_preview_starts_follows_the_lists_and_ends_with_the_page() {
    let mut sources = one_party();
    let mut view = video_page(&mut sources, two_cameras());
    let desk = two_cameras().remove(0);

    let effects = turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    assert_eq!(
        effects,
        [Effect::StartCameraPreview {
            camera: Box::new(desk.clone()),
            format: CameraFormat {
                max_height: Some(720),
                fps: 30
            },
        }]
    );
    // The camera is opened and released in the order it was asked for.
    assert!(effects[0].in_order());
    assert!(shown(&view, &sources).video.camera_preview, "shown at once");
    preview_says(&mut view, &mut sources, CameraPreviewState::Starting);
    preview_says(&mut view, &mut sources, CameraPreviewState::Running);
    assert!(view.camera_preview);

    // Another size: remembered, and the preview is started again in it.
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::CameraResolution),
    );
    let effects = turn(&mut view, &mut sources, Command::ChooseListOption(2));
    let [
        Effect::SaveSettings(saved),
        Effect::StartCameraPreview { camera, format },
    ] = &effects[..]
    else {
        panic!("the size is saved and the preview follows, not {effects:?}");
    };
    assert_eq!(
        saved.video.camera_resolution,
        stored::CameraResolution::P1080
    );
    assert_eq!(**camera, desk);
    assert_eq!(
        *format,
        CameraFormat {
            max_height: Some(1080),
            fps: 30
        }
    );
    // The same size again changes nothing and starts nothing.
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::CameraResolution),
    );
    assert!(turn(&mut view, &mut sources, Command::ChooseListOption(2)).is_empty());

    // Another camera: the preview goes to it, in what it gives.
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::Camera),
    );
    let effects = turn(&mut view, &mut sources, Command::ChooseListOption(1));
    let Some(Effect::StartCameraPreview { camera, format }) = effects.last() else {
        panic!("the preview follows the camera, not {effects:?}");
    };
    assert_eq!(camera.name, "Lid camera");
    assert_eq!(
        *format,
        CameraFormat {
            max_height: Some(720),
            fps: 30
        }
    );

    // "Stop preview".
    let effects = turn(&mut view, &mut sources, Command::SetCameraPreview(false));
    assert_eq!(effects, [Effect::StopCameraPreview]);
    assert!(!shown(&view, &sources).video.camera_preview);
    preview_says(&mut view, &mut sources, CameraPreviewState::Off);
    // Without a preview a choice starts none.
    turn(
        &mut view,
        &mut sources,
        Command::OpenList(ListField::CameraFrameRate),
    );
    let effects = turn(&mut view, &mut sources, Command::ChooseListOption(0));
    assert!(matches!(&effects[..], [Effect::SaveSettings(_)]));

    // On again, and the page leaves the view: the camera is released.
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    preview_says(&mut view, &mut sources, CameraPreviewState::Running);
    let effects = turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::Keys),
    );
    assert_eq!(effects, [Effect::StopCameraPreview]);
    assert!(!view.camera_preview);
    // Once: the next turn has nothing to end.
    assert!(devices_upkeep(&mut view, &sources).is_empty());
    // Away from its page nothing starts it.
    assert!(turn(&mut view, &mut sources, Command::SetCameraPreview(true)).is_empty());
    assert!(!view.camera_preview);
}

#[test]
fn a_preview_asked_for_before_the_cameras_are_listed_waits_for_them() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    turn(&mut view, &mut sources, Command::ShowView(View::Settings));
    turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::VideoAndSharing),
    );
    // The engine has not answered yet.
    assert!(turn(&mut view, &mut sources, Command::SetCameraPreview(true)).is_empty());
    assert!(view.camera_preview);
    let effects = outcome(&mut view, &mut sources, Outcome::Cameras(two_cameras()));
    assert!(
        matches!(&effects[..], [Effect::StartCameraPreview { camera, .. }] if camera.name == "Desk camera"),
        "{effects:?}"
    );
    // A list that comes again starts nothing again.
    assert!(outcome(&mut view, &mut sources, Outcome::Cameras(two_cameras())).is_empty());

    // The same with no camera to be had: the preview is off again, and
    // the window says why.
    let mut view = ViewState::new(true, "Mila");
    turn(&mut view, &mut sources, Command::ShowView(View::Settings));
    turn(
        &mut view,
        &mut sources,
        Command::ShowSettingsPage(SettingsPage::VideoAndSharing),
    );
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    assert!(outcome(&mut view, &mut sources, Outcome::Cameras(Vec::new())).is_empty());
    assert!(!view.camera_preview);
    assert_eq!(
        notices(&view),
        [("No camera was found.", ToastKind::Failed)]
    );
    // And when the list is there and empty.
    view.toasts.clear();
    assert!(turn(&mut view, &mut sources, Command::SetCameraPreview(true)).is_empty());
    assert!(!view.camera_preview);
    assert_eq!(
        notices(&view),
        [("No camera was found.", ToastKind::Failed)]
    );
}

#[test]
fn what_the_engine_says_of_the_preview_is_what_the_page_shows() {
    let mut sources = one_party();
    let mut view = video_page(&mut sources, two_cameras());
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    preview_says(&mut view, &mut sources, CameraPreviewState::Starting);
    assert!(view.camera_preview && view.toasts.is_empty());

    // The camera does not open: off, and said once.
    let busy = CameraPreviewState::Failed(SourceError::Platform {
        operation: "open",
        code: -1,
    });
    assert!(preview_says(&mut view, &mut sources, busy.clone()).is_empty());
    assert!(!view.camera_preview);
    assert_eq!(
        notices(&view),
        [(
            "The camera could not be opened. Another app may be using it.",
            ToastKind::Failed
        )]
    );
    assert!(preview_says(&mut view, &mut sources, busy).is_empty());
    assert_eq!(view.toasts.len(), 1, "the same word again says nothing");

    // It runs, and the camera is pulled out.
    view.toasts.clear();
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    preview_says(&mut view, &mut sources, CameraPreviewState::Running);
    assert!(view.camera_preview);
    preview_says(
        &mut view,
        &mut sources,
        CameraPreviewState::Failed(SourceError::DeviceLost),
    );
    assert!(!view.camera_preview);
    assert_eq!(
        notices(&view),
        [(
            "The camera is not there any more. The preview has stopped.",
            ToastKind::Failed
        )]
    );

    // It runs, and the engine ends it because the camera went to a
    // room: off, and nothing to say.
    view.toasts.clear();
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    preview_says(&mut view, &mut sources, CameraPreviewState::Running);
    assert!(preview_says(&mut view, &mut sources, CameraPreviewState::Off).is_empty());
    assert!(!view.camera_preview && view.toasts.is_empty());

    // A stop and a start in quick succession: the word of the stop comes
    // after the press, the word of the start after that, and the page
    // ends on what the engine does.
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    preview_says(&mut view, &mut sources, CameraPreviewState::Running);
    turn(&mut view, &mut sources, Command::SetCameraPreview(false));
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    preview_says(&mut view, &mut sources, CameraPreviewState::Off);
    preview_says(&mut view, &mut sources, CameraPreviewState::Starting);
    assert!(view.camera_preview);

    // A preview that runs with its page out of view is ended.
    turn(&mut view, &mut sources, Command::ShowView(View::Home));
    assert!(!view.camera_preview);
    sources.camera_preview = CameraPreviewState::Off;
    assert_eq!(
        preview_says(&mut view, &mut sources, CameraPreviewState::Running),
        [Effect::StopCameraPreview]
    );
    assert!(!view.camera_preview);
    assert!(preview_says(&mut view, &mut sources, CameraPreviewState::Off).is_empty());

    // The engine refused to start one: off, and said.
    let mut view = video_page(&mut sources, two_cameras());
    turn(&mut view, &mut sources, Command::SetCameraPreview(true));
    outcome(
        &mut view,
        &mut sources,
        Outcome::CameraPreviewRefused(SourceError::Unavailable("only a camera is previewed")),
    );
    assert!(!view.camera_preview);
    assert_eq!(view.toasts.len(), 1);
}

#[test]
fn a_camera_that_is_on_in_a_room_is_not_previewed() {
    let mut sources = one_party();
    in_lobby(data(&mut sources), vec![(VideoKind::Camera, 6)], Vec::new());
    let mut view = video_page(&mut sources, two_cameras());
    assert!(turn(&mut view, &mut sources, Command::SetCameraPreview(true)).is_empty());
    assert!(!view.camera_preview);
    assert_eq!(
        notices(&view),
        [(
            "Your camera is on in a room. Turn it off there to preview it here.",
            ToastKind::Failed
        )]
    );
    // A screen that is shared holds no camera.
    let mut sources = one_party();
    in_lobby(data(&mut sources), vec![(VideoKind::Screen, 7)], Vec::new());
    let mut view = video_page(&mut sources, two_cameras());
    assert_eq!(
        turn(&mut view, &mut sources, Command::SetCameraPreview(true)).len(),
        1
    );
    assert!(view.camera_preview);
}

// --- Video and sharing: the encoder ---

fn probed(preferred: Codec, codec: Codec, backend: Backend, device: Option<&str>) -> ProbedEncoder {
    ProbedEncoder {
        preferred,
        codec,
        backend,
        device: device.map(str::to_owned),
    }
}

#[test]
fn the_page_names_the_encoder_a_share_would_get() {
    let mut sources = one_party();
    let mut view = video_page(&mut sources, Vec::new());
    let encoder = |view: &ViewState, sources: &Sources| shown(view, sources).video.encoder;
    // The engine still looks.
    assert_eq!(
        encoder(&view, &sources),
        VideoSettings::looking_for_encoder()
    );

    // A machine with a graphics card that encodes AV1 and H.264, and no
    // H.265: a share that prefers H.265 runs on H.264.
    let card = Some("NVIDIA GeForce RTX 5090");
    sources.encoders = Some(Arc::new(EncoderSurvey {
        encoders: vec![
            probed(Codec::Av1, Codec::Av1, Backend::Nvenc, card),
            probed(Codec::H265, Codec::H264, Backend::Nvenc, card),
            probed(Codec::H264, Codec::H264, Backend::Nvenc, card),
        ],
    }));
    // "Automatic" is what the database starts with: it says what it
    // picks.
    assert_eq!(
        encoder(&view, &sources),
        "AV1 with NVENC (GeForce RTX 5090), hardware"
    );
    for (choice, said) in [
        (CodecChoice::Av1, "NVENC (GeForce RTX 5090), hardware"),
        (CodecChoice::H264, "NVENC (GeForce RTX 5090), hardware"),
        (
            CodecChoice::H265,
            "H.264 with NVENC (GeForce RTX 5090), hardware",
        ),
    ] {
        let effects = turn(&mut view, &mut sources, Command::SetPreferredCodec(choice));
        assert_eq!(effects.len(), 1);
        assert_eq!(encoder(&view, &sources), said, "{choice:?}");
    }

    // A machine with the software encoder alone.
    sources.encoders = Some(Arc::new(EncoderSurvey {
        encoders: EncoderSurvey::CODECS
            .into_iter()
            .map(|codec| probed(codec, Codec::H264, Backend::OpenH264, None))
            .collect(),
    }));
    assert_eq!(
        encoder(&view, &sources),
        "H.264 with OpenH264, software",
        "H.265 was chosen"
    );
    turn(
        &mut view,
        &mut sources,
        Command::SetPreferredCodec(CodecChoice::H264),
    );
    assert_eq!(encoder(&view, &sources), "OpenH264, software");
    turn(
        &mut view,
        &mut sources,
        Command::SetPreferredCodec(CodecChoice::Automatic),
    );
    assert_eq!(encoder(&view, &sources), "H.264 with OpenH264, software");

    // A machine that encodes nothing.
    sources.encoders = Some(Arc::new(EncoderSurvey::default()));
    assert_eq!(encoder(&view, &sources), VideoSettings::no_encoder());
}

#[test]
fn an_encoder_is_named_with_its_card_and_its_kind() {
    assert_eq!(
        text::encoder(Backend::Nvenc, Some("NVIDIA GeForce RTX 5090"), true),
        "NVENC (GeForce RTX 5090), hardware"
    );
    assert_eq!(
        text::encoder(Backend::Amf, Some("AMD Radeon RX 7900 XT"), true),
        "AMF (Radeon RX 7900 XT), hardware"
    );
    // The system's own encoders say nothing of the maker: its name stays.
    assert_eq!(
        text::encoder(
            Backend::MediaFoundation,
            Some("Intel(R) Arc(TM) A770 Graphics"),
            true
        ),
        "Media Foundation (Intel(R) Arc(TM) A770 Graphics), hardware"
    );
    assert_eq!(
        text::encoder(Backend::MediaFoundation, None, true),
        "Media Foundation, hardware"
    );
    // A card without a name is not named.
    assert_eq!(
        text::encoder(Backend::Nvenc, Some("NVIDIA "), true),
        "NVENC, hardware"
    );
    assert_eq!(
        text::encoder(Backend::OpenH264, None, false),
        "OpenH264, software"
    );
}

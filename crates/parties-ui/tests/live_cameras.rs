//! The Video and sharing page behind the window, end to end: the cameras
//! of the machine in its list, what each offers in the two lists under
//! it, the preview of a camera outside a room, and the encoder the page
//! names.
//!
//! Nothing here opens a camera or a graphics card. The cameras are a desk
//! of the test's: a video host that lists cameras with scripted modes and
//! opens each as a test pattern, counting what is opened and let go of.
//! The encoders are found by a probe of the test's.
//!
//! These run in real time, in debug builds and next to each other: the
//! bounds are generous.

#![cfg(feature = "live")]

mod live_support;

use core::time::Duration;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use live_support::{Live, POLL, Setup, soon};
use parties_core::video::{
    Backend, CameraMode, CameraPixelFormat, Codec, OpenedSource, SourceError, SyntheticSources,
    VideoSources,
};
use parties_core::{Camera, EncoderSurvey, ProbedEncoder, ShareSource, ShareTargets, VideoHost};
use parties_encdec::CodecSet;
use parties_ui::Command;
use parties_ui::model::{ListField, SettingsPage, ShellState, ToastKind, VideoSettings, View};
use parties_video::source::synthetic::SyntheticSource;
use parties_video::{CapturedFrame, Codecs, SourceKind, SourceRequest, VideoSource};

/// The size of the pictures the cameras of the desk deliver.
const PICTURE: (u32, u32) = (320, 180);

/// What became of the cameras of the desk.
#[derive(Default)]
struct Desk {
    /// The cameras that are plugged in.
    plugged: Mutex<Vec<Camera>>,
    /// How many cameras were opened so far.
    opened: AtomicUsize,
    /// How many are open now, and the most that were at once.
    open_now: AtomicUsize,
    most_open: AtomicUsize,
    /// How many were stopped.
    stopped: AtomicUsize,
    /// What each was started with.
    requests: Mutex<Vec<(String, SourceRequest)>>,
}

impl Desk {
    fn plug(&self, cameras: Vec<Camera>) {
        *self.plugged.lock().expect("the cameras") = cameras;
    }

    fn opened(&self) -> usize {
        self.opened.load(Ordering::Acquire)
    }

    fn requests(&self) -> Vec<(String, SourceRequest)> {
        self.requests.lock().expect("the requests").clone()
    }

    /// Every camera that was opened is stopped and let go of.
    fn released(&self) -> bool {
        self.open_now.load(Ordering::Acquire) == 0
            && self.stopped.load(Ordering::Acquire) == self.opened()
    }
}

#[derive(Clone)]
struct DeskSources(Arc<Desk>);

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
        source: ShareSource::Camera { id: id.to_owned() },
        modes,
    }
}

/// Full HD at 30, 720p at 60.
fn desk_camera() -> Camera {
    camera(
        "desk",
        "Desk camera",
        vec![mode(1920, 1080, 30), mode(1280, 720, 60)],
    )
}

/// 720p at 30 and no more.
fn lid_camera() -> Camera {
    camera("lid", "Lid camera", vec![mode(1280, 720, 30)])
}

/// A camera another program holds: it is listed and does not open.
fn taken_camera() -> Camera {
    camera("taken", "Taken camera", Vec::new())
}

impl VideoSources for DeskSources {
    fn targets(&self) -> ShareTargets {
        ShareTargets::default()
    }

    fn cameras(&self) -> Vec<Camera> {
        self.0.plugged.lock().expect("the cameras").clone()
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        let id = match source {
            ShareSource::Camera { id } if id == "taken" => {
                return Err(SourceError::Unavailable("the camera is in use"));
            }
            ShareSource::Camera { id } => id.clone(),
            other => return SyntheticSources::open_pattern(other),
        };
        self.0.opened.fetch_add(1, Ordering::AcqRel);
        let open = self.0.open_now.fetch_add(1, Ordering::AcqRel) + 1;
        self.0.most_open.fetch_max(open, Ordering::AcqRel);
        Ok(OpenedSource {
            source: Box::new(DeskCamera {
                id,
                pattern: SyntheticSource::new(PICTURE.0, PICTURE.1, 30),
                desk: Arc::clone(&self.0),
            }),
            device: None,
            scaler: None,
            preview: None,
        })
    }
}

/// A camera of the desk while it is open: a test pattern that counts.
struct DeskCamera {
    id: String,
    pattern: SyntheticSource,
    desk: Arc<Desk>,
}

impl VideoSource for DeskCamera {
    fn kind(&self) -> SourceKind {
        SourceKind::Camera
    }

    fn start(&mut self, request: &SourceRequest) -> Result<(), SourceError> {
        self.desk
            .requests
            .lock()
            .expect("the requests")
            .push((self.id.clone(), *request));
        self.pattern.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        self.pattern.next_frame(timeout)
    }

    fn set_rate(&mut self, fps: u32) {
        self.pattern.set_rate(fps);
    }

    fn stop(&mut self) {
        self.desk.stopped.fetch_add(1, Ordering::AcqRel);
        self.pattern.stop();
    }
}

impl Drop for DeskCamera {
    fn drop(&mut self) {
        self.desk.open_now.fetch_sub(1, Ordering::AcqRel);
    }
}

/// A client at a desk with `cameras`, on the software codecs.
async fn at_the_desk(cameras: Vec<Camera>) -> (Live, Arc<Desk>) {
    let desk = Arc::new(Desk::default());
    desk.plug(cameras);
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        DeskSources(Arc::clone(&desk)),
    );
    let live = Live::with(Setup {
        video: Some(host),
        ..Setup::default()
    })
    .await;
    (live, desk)
}

/// Opens the Video and sharing page.
fn open_page(live: &Live) {
    live.dispatch(Command::ShowView(View::Settings));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VideoAndSharing));
}

/// Opens the list of `field` and returns what it offers, with the choice
/// in use marked.
fn list(live: &Live, field: ListField) -> Vec<(String, bool)> {
    live.dispatch(Command::OpenList(field));
    let open = live.state().open_list.expect("the list opens");
    assert_eq!(open.field, field);
    open.options
        .into_iter()
        .map(|option| (option.label, option.selected))
        .collect()
}

fn formats(state: &ShellState) -> (&str, &str, &str) {
    (
        state.video.camera.as_str(),
        state.video.camera_resolution.as_str(),
        state.video.camera_frame_rate.as_str(),
    )
}

/// Waits until `wanted` holds.
async fn eventually(what: &str, wanted: impl Fn() -> bool) {
    soon(async {
        while !wanted() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await;
    assert!(wanted(), "{what}");
}

/// The size of the picture the page draws of the preview, if it has one.
fn picture(live: &Live) -> Option<(u32, u32)> {
    live.model
        .camera_preview_picture()
        .map(|picture| (picture.width(), picture.height()))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cameras_of_the_machine_are_listed_with_what_each_offers() {
    let (live, desk) = at_the_desk(vec![desk_camera(), lid_camera()]).await;
    // Another page: no camera is asked for, and none is named.
    live.dispatch(Command::ShowView(View::Settings));
    live.settled().await;
    assert_eq!(
        live.state().video.camera,
        VideoSettings::LOOKING_FOR_CAMERAS
    );

    // The page comes into view: the first camera is the one it is about,
    // in the size and at the rate the database starts with.
    open_page(&live);
    let state = live
        .until("the cameras of the desk", |state| {
            state.video.camera == "Desk camera"
        })
        .await;
    assert_eq!(
        formats(&state),
        ("Desk camera", "1280 \u{d7} 720 (720p)", "30 fps")
    );
    assert!(!state.video.camera_preview);
    assert_eq!(desk.opened(), 0, "listing opens no camera");

    // The list opens, and lists the cameras.
    assert_eq!(
        list(&live, ListField::Camera),
        [
            ("Desk camera".to_owned(), true),
            ("Lid camera".to_owned(), false)
        ]
    );
    live.dispatch(Command::CloseMenus);
    // What the desk camera reaches: every size, and 60 at 720p.
    assert_eq!(list(&live, ListField::CameraResolution).len(), 3);
    live.dispatch(Command::CloseMenus);
    let rates: Vec<_> = list(&live, ListField::CameraFrameRate)
        .into_iter()
        .map(|(label, _)| label)
        .collect();
    assert_eq!(rates, ["15 fps", "30 fps", "60 fps"]);
    // 60 it is, and then Full HD, where the camera gives 30.
    live.dispatch(Command::ChooseListOption(2));
    assert_eq!(live.state().video.camera_frame_rate, "60 fps");
    list(&live, ListField::CameraResolution);
    live.dispatch(Command::ChooseListOption(2));
    assert_eq!(
        formats(&live.state()),
        ("Desk camera", "1920 \u{d7} 1080 (1080p)", "30 fps")
    );

    // The other camera: chosen, remembered by name, and the page shows
    // what it gives for the same wish.
    list(&live, ListField::Camera);
    live.dispatch(Command::ChooseListOption(1));
    assert_eq!(
        formats(&live.state()),
        ("Lid camera", "1280 \u{d7} 720 (720p)", "30 fps")
    );
    let sizes: Vec<_> = list(&live, ListField::CameraResolution)
        .into_iter()
        .map(|(label, _)| label)
        .collect();
    assert_eq!(sizes, ["640 \u{d7} 480 (480p)", "1280 \u{d7} 720 (720p)"]);
    live.dispatch(Command::CloseMenus);
    live.settled().await;
    let kept = live
        .store(|store| store.video_settings().expect("the settings"))
        .await;
    assert_eq!(kept.camera_device.as_deref(), Some("Lid camera"));
    // The wish is kept as it was made.
    assert_eq!(kept.camera_resolution.height(), 1080);
    assert_eq!(kept.camera_frame_rate.fps(), 60);

    // A camera is plugged in while the page is open: the list has it the
    // next time it opens, without a restart.
    desk.plug(vec![desk_camera(), lid_camera(), taken_camera()]);
    live.dispatch(Command::OpenList(ListField::Camera));
    let state = live
        .until("the camera that was plugged in", |state| {
            state
                .open_list
                .as_ref()
                .is_some_and(|list| list.options.len() == 3)
        })
        .await;
    assert_eq!(
        state.open_list.expect("the list").options[2].label,
        "Taken camera"
    );
    live.dispatch(Command::CloseMenus);

    // The chosen camera is pulled out: the page is about the first one
    // there is when it is next looked at.
    desk.plug(vec![desk_camera()]);
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VideoAndSharing));
    live.until("the camera that is left", |state| {
        state.video.camera == "Desk camera"
    })
    .await;

    // Nothing is plugged in.
    desk.plug(Vec::new());
    live.dispatch(Command::ShowSettingsPage(SettingsPage::Keys));
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VideoAndSharing));
    live.until("that there is no camera", |state| {
        state.video.camera == VideoSettings::NO_CAMERA
    })
    .await;
    live.dispatch(Command::OpenList(ListField::Camera));
    assert_eq!(live.state().open_list, None);
    assert_eq!(desk.opened(), 0, "nothing of this opened a camera");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_preview_shows_the_camera_and_releases_it_with_the_page() {
    let (live, desk) = at_the_desk(vec![desk_camera(), lid_camera()]).await;
    open_page(&live);
    live.until("the cameras of the desk", |state| {
        state.video.camera == "Desk camera"
    })
    .await;
    assert_eq!(picture(&live), None);

    // "Start preview": shown as on at once, and the picture of the
    // camera comes.
    live.dispatch(Command::SetCameraPreview(true));
    assert!(live.state().video.camera_preview);
    eventually("the picture of the camera", || picture(&live).is_some()).await;
    assert_eq!(picture(&live), Some(PICTURE));
    assert!(live.state().video.camera_preview);
    // The camera was asked for what the page shows: 720p at 30.
    let requests = desk.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "desk");
    assert_eq!(requests[0].1.fps, 30);
    assert_eq!(requests[0].1.max_size.map(|(_, height)| height), Some(720));
    // Its pictures keep coming. The picture is not one the toolkit
    // draws again by itself, at the rate of the display: the window is
    // told of each picture that was copied, and draws then.
    let shown = live.model.camera_preview_picture().expect("the picture");
    assert!(!shown.requires_continuous_redraw());
    let copied = live.core.picture_counters().copied;
    let drawn = live.model.pictures_drawn_so_far();
    eventually("more pictures", || {
        live.core.picture_counters().copied >= copied + 5
    })
    .await;
    eventually("a frame of the window for each", || {
        live.model.pictures_drawn_so_far() >= drawn + 4
    })
    .await;
    assert!(
        live.model.pictures_drawn_so_far() <= live.core.picture_counters().copied,
        "never more frames than pictures"
    );

    // Another frame rate: the preview is started again with it, on the
    // same camera, which was let go of first.
    live.dispatch(Command::OpenList(ListField::CameraFrameRate));
    live.dispatch(Command::ChooseListOption(0));
    eventually("the camera opened again", || desk.opened() == 2).await;
    eventually("a picture of the new preview", || picture(&live).is_some()).await;
    assert_eq!(desk.requests()[1].1.fps, 15);

    // Another camera: the preview goes to it.
    live.dispatch(Command::OpenList(ListField::Camera));
    live.dispatch(Command::ChooseListOption(1));
    eventually("the other camera opened", || desk.opened() == 3).await;
    eventually("a picture of the other camera", || picture(&live).is_some()).await;
    assert_eq!(desk.requests()[2].0, "lid");
    assert!(live.state().video.camera_preview);

    // "Stop preview": the picture leaves, and the camera is let go of.
    live.dispatch(Command::SetCameraPreview(false));
    assert!(!live.state().video.camera_preview);
    eventually("that the picture left", || picture(&live).is_none()).await;
    eventually("that the camera is released", || desk.released()).await;

    // On again, and the page leaves the view: the same.
    live.dispatch(Command::SetCameraPreview(true));
    eventually("the picture again", || picture(&live).is_some()).await;
    assert_eq!(desk.opened(), 4);
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VoiceAndAudio));
    assert!(!live.state().video.camera_preview, "at once");
    eventually("that the picture left with the page", || {
        picture(&live).is_none()
    })
    .await;
    eventually("that the camera is released", || desk.released()).await;
    // Coming back starts nothing.
    live.dispatch(Command::ShowSettingsPage(SettingsPage::VideoAndSharing));
    live.settled().await;
    let drawn = live.model.pictures_drawn_so_far();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!live.state().video.camera_preview);
    assert_eq!(desk.opened(), 4);
    assert_eq!(
        live.model.pictures_drawn_so_far(),
        drawn,
        "without a picture nothing has the window draw"
    );
    assert_eq!(
        desk.most_open.load(Ordering::Acquire),
        1,
        "never two cameras at once"
    );
    assert!(live.state().toasts.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_camera_that_does_not_open_says_so_and_the_preview_is_off() {
    let (live, desk) = at_the_desk(vec![taken_camera()]).await;
    open_page(&live);
    live.until("the camera of the desk", |state| {
        state.video.camera == "Taken camera"
    })
    .await;
    // Its modes could not be read: every size and rate is offered.
    assert_eq!(list(&live, ListField::CameraResolution).len(), 3);
    live.dispatch(Command::CloseMenus);

    live.dispatch(Command::SetCameraPreview(true));
    let state = live
        .until("that the camera did not open", |state| {
            !state.toasts.is_empty()
        })
        .await;
    assert_eq!(
        (state.toasts[0].text.as_str(), &state.toasts[0].kind),
        (
            "The camera could not be opened. Another app may be using it.",
            &ToastKind::Failed
        )
    );
    assert!(!state.video.camera_preview);
    assert_eq!(picture(&live), None);
    assert!(desk.released());

    // No camera at all: the button says why at once.
    let (live, _desk) = at_the_desk(Vec::new()).await;
    open_page(&live);
    live.until("that there is no camera", |state| {
        state.video.camera == VideoSettings::NO_CAMERA
    })
    .await;
    live.dispatch(Command::SetCameraPreview(true));
    let state = live.state();
    assert!(!state.video.camera_preview);
    assert_eq!(state.toasts[0].text, "No camera was found.");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_encoders_of_the_machine_reach_the_page() {
    // The probe of the test: a graphics card that encodes AV1 and H.264,
    // found when the test lets it.
    let card = Some("NVIDIA GeForce RTX 5090".to_owned());
    let probed = |preferred, codec| ProbedEncoder {
        preferred,
        codec,
        backend: Backend::Nvenc,
        device: card.clone(),
    };
    let survey = EncoderSurvey {
        encoders: vec![
            probed(Codec::Av1, Codec::Av1),
            probed(Codec::H265, Codec::H264),
            probed(Codec::H264, Codec::H264),
        ],
    };
    let probes = Arc::new(AtomicUsize::new(0));
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let host = {
        let probes = Arc::clone(&probes);
        VideoHost::synthetic().with_encoder_probe(Arc::new(move || {
            probes.fetch_add(1, Ordering::AcqRel);
            // The driver takes its time.
            let _ = gate.lock().expect("the gate").recv();
            survey.clone()
        }))
    };
    let live = Live::with(Setup {
        video: Some(host),
        ..Setup::default()
    })
    .await;

    // The window asks when it starts, on no page in particular, and
    // waits for nothing: the page says that the machine is being asked.
    eventually("that the machine is asked", || {
        probes.load(Ordering::Acquire) == 1
    })
    .await;
    open_page(&live);
    assert_eq!(
        live.state().video.encoder,
        VideoSettings::LOOKING_FOR_ENCODER
    );

    // Found: "Automatic" says what it picks.
    release.send(()).expect("the probe waits");
    live.until("the encoder of the machine", |state| {
        state.video.encoder == "AV1 with NVENC (GeForce RTX 5090), hardware"
    })
    .await;
    // The page follows the codec that is chosen; a codec the machine
    // does not encode names the one a share runs on.
    live.dispatch(Command::SetPreferredCodec(
        parties_ui::model::CodecChoice::H264,
    ));
    assert_eq!(
        live.state().video.encoder,
        "NVENC (GeForce RTX 5090), hardware"
    );
    live.dispatch(Command::SetPreferredCodec(
        parties_ui::model::CodecChoice::H265,
    ));
    assert_eq!(
        live.state().video.encoder,
        "H.264 with NVENC (GeForce RTX 5090), hardware"
    );
    live.settled().await;
    assert_eq!(probes.load(Ordering::Acquire), 1, "asked once");
}

//! The video of a settings page: the cameras with what each offers, the
//! camera preview outside a room, and the encoders of the machine
//! (`docs/rust-rewrite/08-client-design.md` section 5.6).
//!
//! Nothing here touches a camera or a GPU. The cameras are a desk of the
//! test's: a host that lists three cameras with scripted modes and opens
//! each as a test pattern, counting what is opened, started, stopped and
//! let go of. The encoders are found by a probe of the test's, and once
//! by the real one over the software codecs.

mod support;

use core::time::Duration;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use parties_core::video::{
    Backend, CameraMode, CameraPixelFormat, Codec, OpenedSource, Scale, SourceError,
    SyntheticSources,
};
use parties_core::{
    Camera, CameraFormat, CameraPreviewState, Connect, EncoderSurvey, ProbedEncoder, ServerRef,
    ShareKind, SharePhase, ShareSettings, ShareSource, ShareTargets, VideoControl, VideoHost,
    VideoSources,
};
use parties_encdec::CodecSet;
use parties_proto::v2::{self, ChannelKind};
use parties_video::source::synthetic::SyntheticSource;
use parties_video::{CapturedFrame, Codecs, SourceKind, SourceRequest, VideoSource};
use support::real::RealServer;
use support::{Client, soon, wait_for};

/// What became of the cameras of the desk.
#[derive(Default)]
struct Desk {
    /// How often the screens and windows were listed.
    targets_listed: AtomicUsize,
    /// How many cameras were opened so far.
    opened: AtomicUsize,
    /// How many are open now, and the most that were at once.
    open_now: AtomicUsize,
    most_open: AtomicUsize,
    /// How many were stopped.
    stopped: AtomicUsize,
    /// What each was started with.
    requests: Mutex<Vec<SourceRequest>>,
}

impl Desk {
    fn requests(&self) -> Vec<SourceRequest> {
        self.requests.lock().expect("the requests").clone()
    }

    /// Every camera that was opened is stopped and let go of.
    fn released(&self) -> bool {
        self.open_now.load(Ordering::Acquire) == 0
            && self.stopped.load(Ordering::Acquire) == self.opened.load(Ordering::Acquire)
    }
}

/// The sources of the desk: three cameras.
#[derive(Clone)]
struct DeskSources(Arc<Desk>);

const fn mode(width: u32, height: u32, fps: u32, format: CameraPixelFormat) -> CameraMode {
    CameraMode {
        width,
        height,
        rate_num: fps,
        rate_den: 1,
        format,
    }
}

fn camera(id: &str, name: &str, modes: Vec<CameraMode>) -> Camera {
    Camera {
        name: name.to_owned(),
        source: ShareSource::Camera { id: id.to_owned() },
        modes,
    }
}

/// A camera that runs.
fn desk_camera() -> Camera {
    camera(
        "desk",
        "Desk camera",
        vec![
            mode(640, 360, 30, CameraPixelFormat::Nv12),
            mode(1280, 720, 30, CameraPixelFormat::Mjpeg),
            mode(1280, 720, 60, CameraPixelFormat::Mjpeg),
            mode(1920, 1080, 30, CameraPixelFormat::Mjpeg),
        ],
    )
}

/// A camera another program holds: it does not open.
fn taken_camera() -> Camera {
    camera("taken", "Taken camera", Vec::new())
}

/// A camera that is pulled out after a few pictures.
fn loose_camera() -> Camera {
    camera(
        "loose",
        "Loose camera",
        vec![mode(640, 480, 30, CameraPixelFormat::Yuy2)],
    )
}

impl VideoSources for DeskSources {
    fn targets(&self) -> ShareTargets {
        self.0.targets_listed.fetch_add(1, Ordering::AcqRel);
        ShareTargets::default()
    }

    fn cameras(&self) -> Vec<Camera> {
        vec![desk_camera(), taken_camera(), loose_camera()]
    }

    fn open(&self, source: &ShareSource) -> Result<OpenedSource, SourceError> {
        let left = match source {
            ShareSource::Camera { id } if id == "desk" => None,
            ShareSource::Camera { id } if id == "loose" => Some(5),
            ShareSource::Camera { .. } => {
                return Err(SourceError::Unavailable("the camera is in use"));
            }
            other => return SyntheticSources::open_pattern(other),
        };
        self.0.opened.fetch_add(1, Ordering::AcqRel);
        let open = self.0.open_now.fetch_add(1, Ordering::AcqRel) + 1;
        self.0.most_open.fetch_max(open, Ordering::AcqRel);
        Ok(OpenedSource {
            source: Box::new(DeskCamera {
                pattern: SyntheticSource::new(640, 360, 30),
                desk: Arc::clone(&self.0),
                left,
            }),
            device: None,
            scaler: None,
            preview: None,
        })
    }
}

/// A camera of the desk while it is open: a test pattern that counts.
struct DeskCamera {
    pattern: SyntheticSource,
    desk: Arc<Desk>,
    /// How many pictures it still delivers before it is pulled out.
    left: Option<u32>,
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
            .push(*request);
        self.pattern.start(request)
    }

    fn next_frame(&mut self, timeout: Duration) -> Result<Option<CapturedFrame>, SourceError> {
        if self.left == Some(0) {
            return Err(SourceError::Closed(SourceKind::Camera));
        }
        let frame = self.pattern.next_frame(timeout)?;
        if frame.is_some()
            && let Some(left) = &mut self.left
        {
            *left -= 1;
        }
        Ok(frame)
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

/// A client on the cameras of a desk and the software codecs.
fn at_the_desk(seed: u8) -> (Client, Arc<Desk>, VideoControl) {
    let desk = Arc::new(Desk::default());
    let host = VideoHost::new(
        Codecs::software(),
        CodecSet::of(Codec::Av1).with(Codec::H264),
        DeskSources(Arc::clone(&desk)),
    );
    let client = Client::with_video(seed, host);
    let video = client.engine.video();
    (client, desk, video)
}

const FORMAT: CameraFormat = CameraFormat {
    max_height: Some(720),
    fps: 30,
};

/// Waits until the camera preview is as `wanted`.
async fn preview(video: &VideoControl, wanted: impl Fn(&CameraPreviewState) -> bool) {
    let mut state = video.camera_preview();
    soon(state.wait_for(|state| wanted(state)))
        .await
        .expect("the engine lives");
}

/// Waits until `wanted` holds.
async fn eventually(what: &str, wanted: impl Fn() -> bool) {
    let deadline = tokio::time::Instant::now() + support::STEP;
    while !wanted() {
        assert!(tokio::time::Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_cameras_are_listed_with_what_each_offers() {
    let (_client, desk, video) = at_the_desk(81);
    let cameras = soon(video.cameras()).await;
    let names: Vec<&str> = cameras.iter().map(|camera| camera.name.as_str()).collect();
    assert_eq!(names, ["Desk camera", "Taken camera", "Loose camera"]);
    // No screen and no window was listed for it, and nothing was opened.
    assert_eq!(desk.targets_listed.load(Ordering::Acquire), 0);
    assert_eq!(desk.opened.load(Ordering::Acquire), 0);

    // What a page offers for each: the heights and rates a mode reaches.
    let desk_camera = &cameras[0];
    assert!(desk_camera.offers(1080, 30));
    assert!(desk_camera.offers(720, 60));
    assert!(!desk_camera.offers(1080, 60));
    assert!(!desk_camera.offers(480, 120));
    // Nothing is known of the camera that gave no modes: all is offered.
    assert!(cameras[1].offers(1080, 60));
    let loose = &cameras[2];
    assert!(loose.offers(480, 30));
    assert!(!loose.offers(720, 30) && !loose.offers(480, 60));

    // The client without capture devices lists the pattern that stands
    // for a camera.
    let headless = Client::new(82);
    let cameras = soon(headless.engine.video().cameras()).await;
    assert_eq!(cameras.len(), 1, "{cameras:?}");
    assert_eq!(cameras[0].name, "Test pattern (camera)");
    assert_eq!(cameras[0].source.kind(), ShareKind::Camera);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_camera_preview_delivers_pictures_and_releases_the_camera() {
    let (client, desk, video) = at_the_desk(83);
    assert_eq!(*video.camera_preview().borrow(), CameraPreviewState::Off);
    assert!(video.camera_preview_frames().is_none());

    // Started: the slot is there at once, the camera opens on a thread of
    // its own, and pictures arrive once somebody reads the slot.
    video
        .start_camera_preview(&desk_camera(), FORMAT)
        .expect("a camera is previewed");
    assert!(video.camera_preview().borrow().active());
    let frames = video.camera_preview_frames().expect("the slot");
    preview(&video, |state| *state == CameraPreviewState::Running).await;
    let mut seen = 0;
    let mut pictures = 0;
    soon(async {
        while pictures < 5 {
            if let Some((generation, picture)) = frames.newer_than(seen) {
                seen = generation;
                pictures += 1;
                let picture = picture.picture();
                assert_eq!((picture.width, picture.height), (640, 360));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    // It was asked for what the page is set to: the box of a share of
    // that height, at that rate.
    let requests = desk.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].fps, 30);
    assert_eq!(requests[0].max_size.map(|(_, height)| height), Some(720));
    assert_eq!(desk.open_now.load(Ordering::Acquire), 1);

    // Stopped: "off" is said once the camera is stopped and let go of,
    // and the slot is gone.
    video.stop_camera_preview();
    preview(&video, |state| *state == CameraPreviewState::Off).await;
    assert!(desk.released());
    assert_eq!(desk.opened.load(Ordering::Acquire), 1);
    assert!(video.camera_preview_frames().is_none());
    // Stopping what is off does nothing.
    video.stop_camera_preview();
    assert_eq!(*video.camera_preview().borrow(), CameraPreviewState::Off);

    // Another camera, and then the first again while that one runs: one
    // camera is open at a time, the earlier one is released first.
    video
        .start_camera_preview(&loose_camera(), FORMAT)
        .expect("a camera is previewed");
    video
        .start_camera_preview(
            &desk_camera(),
            CameraFormat {
                max_height: None,
                fps: 15,
            },
        )
        .expect("a camera is previewed");
    preview(&video, |state| *state == CameraPreviewState::Running).await;
    eventually("the desk camera runs alone", || {
        desk.requests().last().map(|request| request.fps) == Some(15)
            && desk.open_now.load(Ordering::Acquire) == 1
    })
    .await;
    assert_eq!(desk.most_open.load(Ordering::Acquire), 1);
    assert_eq!(desk.requests().last().expect("a request").max_size, None);

    // The engine is dropped while the preview runs: the camera is
    // released all the same.
    drop(video);
    drop(frames);
    drop(client);
    eventually("the camera is released with the engine", || desk.released()).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_camera_that_fails_says_so_and_holds_nothing() {
    let (_client, desk, video) = at_the_desk(84);

    // A camera that does not open.
    video
        .start_camera_preview(&taken_camera(), FORMAT)
        .expect("the preview is tried");
    preview(&video, |state| {
        *state == CameraPreviewState::Failed(SourceError::Unavailable("the camera is in use"))
    })
    .await;
    assert_eq!(desk.opened.load(Ordering::Acquire), 0);
    assert!(video.camera_preview_frames().is_none());
    // The failure is put away when the preview is turned off.
    video.stop_camera_preview();
    assert_eq!(*video.camera_preview().borrow(), CameraPreviewState::Off);

    // A camera that is pulled out while it runs: the preview ends with
    // the reason, and the camera is let go of.
    video
        .start_camera_preview(&loose_camera(), FORMAT)
        .expect("a camera is previewed");
    preview(&video, |state| {
        *state == CameraPreviewState::Failed(SourceError::Closed(SourceKind::Camera))
    })
    .await;
    assert!(desk.released());
    assert_eq!(desk.opened.load(Ordering::Acquire), 1);

    // After a failure the next preview starts as any other.
    video
        .start_camera_preview(&desk_camera(), FORMAT)
        .expect("a camera is previewed");
    preview(&video, |state| *state == CameraPreviewState::Running).await;
    video.stop_camera_preview();
    preview(&video, |state| *state == CameraPreviewState::Off).await;
    assert!(desk.released());

    // A screen is no camera: nothing is opened for it.
    let screen = Camera {
        name: "Screen 1".to_owned(),
        source: ShareSource::Screen { id: 1 },
        modes: Vec::new(),
    };
    assert_eq!(
        video.start_camera_preview(&screen, FORMAT),
        Err(SourceError::Unavailable("only a camera is previewed"))
    );
    assert_eq!(*video.camera_preview().borrow(), CameraPreviewState::Off);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_camera_that_is_shared_is_taken_from_the_preview() {
    let (client, desk, video) = at_the_desk(85);
    let server = RealServer::start(217);
    let link = ServerRef::link(&server.link(None)).expect("a link");
    let session = match soon(
        client.engine.connect(
            link.with_display_name("Mila")
                .with_join_code(server.owner_code()),
        ),
    )
    .await
    .expect("the server admits the session")
    {
        Connect::Connected(session) => session,
        Connect::TrustNeeded(_) => panic!("a link vouches for the key"),
    };
    let handle = client.engine.session(session).expect("the session");
    let room = soon(handle.request(v2::CreateChannel {
        kind: ChannelKind::Voice as i32,
        name: "stage".to_owned(),
        ..v2::CreateChannel::default()
    }))
    .await
    .expect("a voice room")
    .id;
    soon(handle.join_voice(room, &video.decode_codecs()))
        .await
        .expect("joined");
    let mut reader = client.reader(session);
    wait_for(&mut reader, |state| state.own_voice_state().is_some()).await;

    // The preview runs, and the same camera is turned on in the room.
    video
        .start_camera_preview(&desk_camera(), FORMAT)
        .expect("a camera is previewed");
    preview(&video, |state| *state == CameraPreviewState::Running).await;
    let settings = ShareSettings {
        scale: Scale::Full,
        codec: Codec::H264,
        ..ShareSettings::camera()
    };
    soon(video.share(session, desk_camera().source, settings))
        .await
        .expect("the camera goes live");
    let state = client.state(session);
    let share = state.shares.get(ShareKind::Camera).expect("the share");
    assert_eq!(share.phase, SharePhase::Live);

    // The room has the camera: the preview is off, and at no moment were
    // two of it open.
    assert_eq!(*video.camera_preview().borrow(), CameraPreviewState::Off);
    assert!(video.camera_preview_frames().is_none());
    assert_eq!(desk.opened.load(Ordering::Acquire), 2);
    assert_eq!(desk.most_open.load(Ordering::Acquire), 1);
    assert_eq!(desk.open_now.load(Ordering::Acquire), 1);

    soon(video.stop_share(session, ShareKind::Camera))
        .await
        .expect("the camera is turned off");
    eventually("the camera is released after the share", || desk.released()).await;
}

fn probed(preferred: Codec, codec: Codec, backend: Backend, device: Option<&str>) -> ProbedEncoder {
    ProbedEncoder {
        preferred,
        codec,
        backend,
        device: device.map(str::to_owned),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_encoders_are_looked_for_once_and_off_the_callers_thread() {
    // A machine with a graphics card that encodes AV1 and H.264, and no
    // H.265: what the probe of the test says, slowly.
    let survey = EncoderSurvey {
        encoders: vec![
            probed(
                Codec::Av1,
                Codec::Av1,
                Backend::Nvenc,
                Some("NVIDIA GeForce RTX 5090"),
            ),
            probed(
                Codec::H265,
                Codec::Av1,
                Backend::Nvenc,
                Some("NVIDIA GeForce RTX 5090"),
            ),
            probed(
                Codec::H264,
                Codec::H264,
                Backend::Nvenc,
                Some("NVIDIA GeForce RTX 5090"),
            ),
        ],
    };
    let probes = Arc::new(AtomicUsize::new(0));
    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let host = {
        let probes = Arc::clone(&probes);
        let survey = survey.clone();
        VideoHost::synthetic().with_encoder_probe(Arc::new(move || {
            probes.fetch_add(1, Ordering::AcqRel);
            // The driver takes its time.
            let _ = gate.lock().expect("the gate").recv();
            survey.clone()
        }))
    };
    let client = Client::with_video(86, host);
    let video = client.engine.video();

    // Making the engine looked for nothing. The first question starts the
    // probe and does not wait for it.
    assert_eq!(probes.load(Ordering::Acquire), 0);
    let mut encoders = video.encoders();
    assert!(encoders.borrow().is_none());
    eventually("the probe runs", || probes.load(Ordering::Acquire) == 1).await;
    assert!(video.encoders().borrow().is_none());

    // The answer arrives for whoever asked, and is kept.
    release.send(()).expect("the probe waits");
    let found = soon(encoders.wait_for(Option::is_some))
        .await
        .expect("the engine lives")
        .clone()
        .expect("a survey");
    assert_eq!(*found, survey);
    let automatic = found.preferring(Codec::Av1).expect("an encoder");
    assert!(automatic.hardware());
    assert_eq!(automatic.device.as_deref(), Some("NVIDIA GeForce RTX 5090"));
    // H.265 was asked for and AV1 is what the machine makes instead.
    assert_eq!(
        found.preferring(Codec::H265).map(|encoder| encoder.codec),
        Some(Codec::Av1)
    );
    assert_eq!(video.encoders().borrow().as_deref(), Some(&survey));
    assert_eq!(probes.load(Ordering::Acquire), 1, "it is probed once");
}

/// The real probe over the software codecs: OpenH264 is made for each
/// codec a share can prefer, and no GPU is touched.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_client_without_hardware_encoders_names_the_software_one() {
    let client = Client::new(87);
    let mut encoders = client.engine.video().encoders();
    let found = soon(encoders.wait_for(Option::is_some))
        .await
        .expect("the engine lives")
        .clone()
        .expect("a survey");
    assert_eq!(found.encoders.len(), EncoderSurvey::CODECS.len());
    for preferred in EncoderSurvey::CODECS {
        let encoder = found.preferring(preferred).expect("an encoder");
        assert_eq!(encoder.codec, Codec::H264);
        assert_eq!(encoder.backend, Backend::OpenH264);
        assert!(!encoder.hardware());
        assert_eq!(encoder.device, None);
    }
}

//! What the NVIDIA and AMD backends share (`backends::vendor`): input
//! registration, the owed keyframe, the input checks, the meaning of a
//! vendor failure and the decoder's state machine. Pure, so it runs
//! everywhere and needs no GPU.

use std::time::{Duration, Instant};

use parties_encdec::backends::vendor::{
    ASK_OFTEN_FOR, ASK_SELDOM_EVERY, AskPace, DecodeSession, Failure, InputRegistry, InputRoute,
    KeyframeLatch, MAX_REGISTERED_INPUTS, SessionState, check_memory_input, check_texture_input,
    needs_reinit_after_refusal, nv12_rows_to_i420,
};
use parties_encdec::limits::MAX_PENDING_FRAMES;
use parties_encdec::{
    Backend, BackendFailure, Codec, CreateError, DecodeError, EncodeError, I420Frame, PixelFormat,
    SurfaceKind, SurfaceLayout,
};

#[test]
fn the_first_inputs_are_registered_and_the_rest_copied() {
    let mut registry = InputRegistry::<usize, &'static str>::new();
    assert!(registry.is_empty());
    assert_eq!(registry.route(&10), InputRoute::Register);
    for key in 0..MAX_REGISTERED_INPUTS {
        assert_eq!(registry.insert(key, "registration"), Ok(key));
    }
    assert_eq!(registry.len(), MAX_REGISTERED_INPUTS);
    // A known input is found where it was put.
    assert_eq!(registry.route(&2), InputRoute::Registered(2));
    assert_eq!(registry.get(2), Some(&"registration"));
    assert_eq!(registry.get(MAX_REGISTERED_INPUTS), None);
    // Past the bound, new inputs are copied and a registration is refused
    // (and handed back).
    assert_eq!(registry.route(&100), InputRoute::Copy);
    assert_eq!(registry.insert(100, "extra"), Err("extra"));
    assert_eq!(registry.len(), MAX_REGISTERED_INPUTS);
}

#[test]
fn an_input_is_registered_once() {
    let mut registry = InputRegistry::<usize, u8>::new();
    assert_eq!(registry.insert(7, 1), Ok(0));
    assert_eq!(registry.insert(7, 2), Err(2));
    assert_eq!(registry.len(), 1);
}

#[test]
fn a_missed_keyframe_is_owed_to_the_next_frame() {
    let mut latch = KeyframeLatch::new();
    assert!(!latch.take(false));
    assert!(latch.take(true), "a forced keyframe goes through");
    // The encoder failed on a keyframe: the next frame is one.
    latch.missed(true);
    assert!(latch.is_owed());
    assert!(latch.take(false));
    assert!(!latch.is_owed(), "owed once");
    assert!(!latch.take(false));
    // A failed delta frame owes nothing.
    latch.missed(false);
    assert!(!latch.take(false));
    // The runtime asked for one (a dropped output).
    latch.request();
    assert!(latch.take(false));
}

#[test]
fn a_texture_input_is_bgra_of_the_encoded_size() {
    let backend = Backend::Nvenc;
    let good = SurfaceLayout::uncropped(640, 360, PixelFormat::Bgra8);
    assert_eq!(check_texture_input(backend, &good, 640, 360), Ok(()));
    let nv12 = SurfaceLayout::uncropped(640, 360, PixelFormat::Nv12);
    assert_eq!(
        check_texture_input(backend, &nv12, 640, 360),
        Err(EncodeError::UnsupportedSurface {
            backend,
            kind: SurfaceKind::D3d11
        })
    );
    let larger = SurfaceLayout::uncropped(1280, 720, PixelFormat::Bgra8);
    assert!(matches!(
        check_texture_input(backend, &larger, 640, 360),
        Err(EncodeError::FrameSize {
            expected_width: 640,
            expected_height: 360,
            width: 1280,
            height: 720,
            ..
        })
    ));
    // A crop is not read: the vendor encoders take the whole texture.
    let cropped = SurfaceLayout { crop_x: 8, ..good };
    assert!(matches!(
        check_texture_input(backend, &cropped, 640, 360),
        Err(EncodeError::FrameSize { .. })
    ));
}

#[test]
fn a_memory_input_has_the_encoded_size() {
    let picture = I420Frame::from_planes(4, 2, &[0; 8], 4, &[0; 2], &[0; 2], 2).expect("picture");
    assert_eq!(check_memory_input(Backend::Amf, &picture, 4, 2), Ok(()));
    assert!(matches!(
        check_memory_input(Backend::Amf, &picture, 8, 2),
        Err(EncodeError::FrameSize { .. })
    ));
}

#[test]
fn failures_map_to_the_errors_of_the_crate() {
    let backend = Backend::Amf;
    let failed = Failure::Failed {
        operation: "Call",
        code: -3,
    };
    assert_eq!(
        failed.failure(backend),
        BackendFailure {
            backend,
            operation: "Call",
            code: -3
        }
    );
    assert_eq!(
        Failure::Unavailable("no runtime").failure(backend),
        BackendFailure {
            backend,
            operation: "no runtime",
            code: -1
        }
    );

    // Creation.
    assert_eq!(
        Failure::DeviceLost.create_error(backend, Codec::H264),
        CreateError::DeviceLost { backend }
    );
    assert_eq!(
        Failure::Unavailable("no runtime").create_error(backend, Codec::H264),
        CreateError::Unavailable {
            backend,
            reason: "no runtime"
        }
    );
    assert_eq!(
        Failure::UnsupportedCodec.create_error(backend, Codec::Av1),
        CreateError::UnsupportedCodec {
            backend,
            codec: Codec::Av1
        }
    );
    assert_eq!(
        failed.create_error(backend, Codec::H264),
        CreateError::Backend(failed.failure(backend))
    );

    // Encoding: a lost session is a lost encoder.
    assert_eq!(
        Failure::DeviceLost.encode_error(backend),
        EncodeError::DeviceLost { backend }
    );
    assert_eq!(
        Failure::SessionLost {
            operation: "Encode",
            code: -1
        }
        .encode_error(backend),
        EncodeError::DeviceLost { backend }
    );
    assert_eq!(
        failed.encode_error(backend),
        EncodeError::Backend(failed.failure(backend))
    );
}

#[test]
fn a_decode_session_returns_one_picture_per_call() {
    let mut session = DecodeSession::new(Backend::Nvdec);
    assert_eq!(session.state(), SessionState::Ready);
    assert_eq!(session.begin(), Ok(false));
    assert_eq!(session.finish(Ok(())), Ok(None), "nothing came out");
    session.picture(1);
    session.picture(2);
    assert_eq!(session.finish(Ok(())), Ok(Some(1)));
    assert_eq!(session.pending(), 1);
    assert_eq!(session.finish(Ok(())), Ok(Some(2)));
    session.picture(3);
    assert_eq!(session.take_pending(), Some(3));
    assert_eq!(session.take_pending(), None);
}

#[test]
fn too_many_pictures_drop_the_oldest() {
    let mut session = DecodeSession::new(Backend::Amf);
    for picture in 0..MAX_PENDING_FRAMES + 2 {
        session.picture(picture);
    }
    assert_eq!(session.pending(), MAX_PENDING_FRAMES);
    assert_eq!(session.dropped(), 2);
    assert_eq!(session.finish(Ok(())), Ok(Some(2)));
}

#[test]
fn a_lost_session_is_reopened_and_a_lost_device_stays_lost() {
    let backend = Backend::Nvdec;
    let mut session = DecodeSession::new(backend);
    session.picture(1);
    let lost = Failure::SessionLost {
        operation: "cuvidParseVideoData",
        code: 1,
    };
    assert_eq!(
        session.finish(Err(lost)),
        Err(DecodeError::Corrupt(lost.failure(backend)))
    );
    assert_eq!(session.pending(), 0, "older pictures are dropped");
    assert_eq!(session.state(), SessionState::Reopen);
    assert_eq!(session.begin(), Ok(true));
    session.reopened();
    assert_eq!(session.state(), SessionState::Ready);

    // A failed call leaves the session as it is.
    let failed = Failure::Failed {
        operation: "submit",
        code: 2,
    };
    assert_eq!(
        session.finish(Err(failed)),
        Err(DecodeError::Corrupt(failed.failure(backend)))
    );
    assert_eq!(session.state(), SessionState::Ready);
    assert_eq!(
        session.finish(Err(Failure::UnsupportedFormat("10-bit"))),
        Err(DecodeError::UnsupportedFormat {
            backend,
            reason: "10-bit"
        })
    );

    assert_eq!(
        session.finish(Err(Failure::DeviceLost)),
        Err(DecodeError::DeviceLost { backend })
    );
    assert_eq!(session.state(), SessionState::Lost);
    assert_eq!(session.begin(), Err(DecodeError::DeviceLost { backend }));
    // `reopened` does not bring a lost device back.
    session.reopened();
    assert_eq!(session.state(), SessionState::Lost);
}

#[test]
fn nv12_rows_become_an_i420_picture() {
    // 4 x 2: luma rows of 6 bytes (padding), one chroma row U0 V0 U1 V1.
    let luma = [[1_u8, 2, 3, 4, 0xEE, 0xEE], [5, 6, 7, 8, 0xEE, 0xEE]];
    let chroma = [[10_u8, 20, 11, 21, 0xEE, 0xEE]];
    let picture = nv12_rows_to_i420(
        4,
        2,
        |row| luma.get(row as usize).map(<[u8; 6]>::as_slice),
        |row| chroma.get(row as usize).map(<[u8; 6]>::as_slice),
    )
    .expect("a picture");
    assert_eq!((picture.width(), picture.height()), (4, 2));
    assert_eq!(&picture.y()[..8], &[1, 2, 3, 4, 5, 6, 7, 8]);
    assert_eq!(&picture.u()[..2], &[10, 11]);
    assert_eq!(&picture.v()[..2], &[20, 21]);

    // A missing or short row is no picture.
    assert!(
        nv12_rows_to_i420(
            4,
            3,
            |row| luma.get(row as usize).map(<[u8; 6]>::as_slice),
            |row| { chroma.get(row as usize).map(<[u8; 6]>::as_slice) }
        )
        .is_none()
    );
    assert!(nv12_rows_to_i420(4, 2, |_| Some(&[0_u8; 3][..]), |_| Some(&[0_u8; 4][..])).is_none());
}

#[test]
fn a_refused_reconfiguration_follows_the_media_foundation_rule() {
    assert!(!needs_reinit_after_refusal(true, 10_000_000, 1_000_000));
    assert!(!needs_reinit_after_refusal(false, 1_500_000, 1_000_000));
    assert!(needs_reinit_after_refusal(false, 1_500_001, 1_000_000));
    assert!(needs_reinit_after_refusal(false, 600_000, 1_000_000));
}

#[test]
fn a_card_with_frames_inside_is_asked_often_at_first_and_seldom_later() {
    let start = Instant::now();
    let tick = Duration::from_millis(10);
    let mut pace = AskPace::new(start);
    let asked_in = |pace: &mut AskPace, from: Instant, span: Duration| {
        let ticks = (span.as_millis() / tick.as_millis()) as u32;
        (0..ticks).filter(|&n| pace.is_due(from + tick * n)).count()
    };
    assert_eq!(asked_in(&mut pace, start, ASK_OFTEN_FOR), 100);
    // A card held for longer costs an idle share four questions a second.
    let later = start + ASK_OFTEN_FOR;
    assert_eq!(ASK_SELDOM_EVERY, Duration::from_millis(250));
    assert_eq!(asked_in(&mut pace, later, Duration::from_secs(10)), 40);
    // A frame that comes out may be followed by others.
    let moved = later + Duration::from_secs(10);
    pace.moved(moved);
    assert_eq!(asked_in(&mut pace, moved, ASK_OFTEN_FOR), 100);
}

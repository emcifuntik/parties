//! The camera of the Video and sharing page: which sizes and frame rates
//! a camera offers, and what the page asks a camera for.
//!
//! The client database keeps what the user wished for: a camera by name,
//! a size and a frame rate. A camera does not offer every size at every
//! rate, so the page shows, lists and previews what the chosen camera
//! gives for that wish ([`fit`]); the wish itself stays as it is, and
//! counts again with a camera that reaches it. All of it is plain
//! arithmetic on the modes the engine listed
//! ([`parties_core::Camera::offers`]).

use parties_core::{Camera, CameraFormat};
use parties_store::settings as stored;

/// The sizes `camera` offers, smallest first: those it delivers at any
/// rate. Without a camera, and for a camera that reaches none of the
/// sizes the page knows, every size: the camera then runs at the closest
/// it has.
pub fn resolutions(camera: Option<&Camera>) -> Vec<stored::CameraResolution> {
    let all = stored::CameraResolution::ALL;
    let Some(camera) = camera else {
        return all.to_vec();
    };
    let offered: Vec<_> = all
        .iter()
        .copied()
        .filter(|resolution| camera.offers(resolution.height(), 1))
        .collect();
    if offered.is_empty() {
        all.to_vec()
    } else {
        offered
    }
}

/// The frame rates `camera` offers at `resolution`, slowest first.
/// Without a camera, and for a camera that reaches none of the rates the
/// page knows at that size, every rate.
pub fn frame_rates(
    camera: Option<&Camera>,
    resolution: stored::CameraResolution,
) -> Vec<stored::FrameRate> {
    let all = stored::FrameRate::ALL;
    let Some(camera) = camera else {
        return all.to_vec();
    };
    let offered: Vec<_> = all
        .iter()
        .copied()
        .filter(|rate| camera.offers(resolution.height(), rate.fps()))
        .collect();
    if offered.is_empty() {
        all.to_vec()
    } else {
        offered
    }
}

/// The entry of `offered` (ascending) that serves `wish` best: the wish
/// itself, else the highest one below it, else the lowest there is.
fn nearest<T: Copy + PartialEq>(offered: &[T], wish: T, value: impl Fn(T) -> u32) -> T {
    if offered.contains(&wish) {
        return wish;
    }
    offered
        .iter()
        .rev()
        .find(|entry| value(**entry) < value(wish))
        .or_else(|| offered.first())
        .copied()
        .unwrap_or(wish)
}

/// What `camera` gives for the wish the database keeps: the size it
/// offers that serves the wished one best, and at that size the frame
/// rate that serves the wished one best. Without a camera, the wish.
pub fn fit(
    camera: Option<&Camera>,
    video: &stored::VideoSettings,
) -> (stored::CameraResolution, stored::FrameRate) {
    let resolution = nearest(
        &resolutions(camera),
        video.camera_resolution,
        stored::CameraResolution::height,
    );
    let rate = nearest(
        &frame_rates(camera, resolution),
        video.camera_frame_rate,
        stored::FrameRate::fps,
    );
    (resolution, rate)
}

/// What the preview asks `camera` for: what a share of the camera with
/// the same settings asks for.
pub fn preview_format(camera: &Camera, video: &stored::VideoSettings) -> CameraFormat {
    let (resolution, rate) = fit(Some(camera), video);
    CameraFormat {
        max_height: Some(resolution.height()),
        fps: rate.fps(),
    }
}

#[cfg(test)]
mod tests {
    use parties_core::ShareSource;
    use parties_core::video::{CameraMode, CameraPixelFormat};
    use parties_store::settings::{CameraResolution, FrameRate, Settings};

    use super::*;

    fn mode(width: u32, height: u32, fps: u32) -> CameraMode {
        CameraMode {
            width,
            height,
            rate_num: fps,
            rate_den: 1,
            format: CameraPixelFormat::Nv12,
        }
    }

    fn camera(modes: Vec<CameraMode>) -> Camera {
        Camera {
            name: "Desk camera".to_owned(),
            source: ShareSource::Camera { id: "desk".into() },
            modes,
        }
    }

    fn wish(resolution: CameraResolution, rate: FrameRate) -> stored::VideoSettings {
        let mut video = Settings::default().video;
        video.camera_resolution = resolution;
        video.camera_frame_rate = rate;
        video
    }

    #[test]
    fn a_camera_offers_the_sizes_and_rates_its_modes_reach() {
        // Full HD at 30, and 720p at 60.
        let camera = camera(vec![mode(1920, 1080, 30), mode(1280, 720, 60)]);
        assert_eq!(
            resolutions(Some(&camera)),
            [
                CameraResolution::P480,
                CameraResolution::P720,
                CameraResolution::P1080
            ]
        );
        assert_eq!(
            frame_rates(Some(&camera), CameraResolution::P1080),
            [FrameRate::Fps15, FrameRate::Fps30]
        );
        assert_eq!(
            frame_rates(Some(&camera), CameraResolution::P720),
            [FrameRate::Fps15, FrameRate::Fps30, FrameRate::Fps60]
        );

        // A camera that stops at 720p offers no 1080p.
        let small = super::tests::camera(vec![mode(1280, 720, 30)]);
        assert_eq!(
            resolutions(Some(&small)),
            [CameraResolution::P480, CameraResolution::P720]
        );
    }

    #[test]
    fn nothing_is_held_back_where_nothing_is_known() {
        // No camera, a camera whose modes could not be read, and a camera
        // below every size the page knows: all of it is offered, and the
        // camera runs at the closest it has.
        let unknown = camera(Vec::new());
        let tiny = camera(vec![mode(320, 240, 10)]);
        for camera in [None, Some(&unknown), Some(&tiny)] {
            assert_eq!(resolutions(camera), CameraResolution::ALL);
            assert_eq!(frame_rates(camera, CameraResolution::P720), FrameRate::ALL);
        }
        let video = wish(CameraResolution::P1080, FrameRate::Fps120);
        assert_eq!(
            fit(None, &video),
            (CameraResolution::P1080, FrameRate::Fps120)
        );
    }

    #[test]
    fn a_wish_the_camera_does_not_reach_is_served_as_well_as_it_can_be() {
        let camera = camera(vec![mode(1920, 1080, 30), mode(1280, 720, 60)]);
        // Reached: kept.
        assert_eq!(
            fit(
                Some(&camera),
                &wish(CameraResolution::P720, FrameRate::Fps60)
            ),
            (CameraResolution::P720, FrameRate::Fps60)
        );
        // The size is reached, the rate at that size is not: the highest
        // rate below it.
        assert_eq!(
            fit(
                Some(&camera),
                &wish(CameraResolution::P1080, FrameRate::Fps60)
            ),
            (CameraResolution::P1080, FrameRate::Fps30)
        );
        // The size is not reached: the highest size below it, and the
        // wished rate there.
        let small = super::tests::camera(vec![mode(1280, 720, 30)]);
        assert_eq!(
            fit(
                Some(&small),
                &wish(CameraResolution::P1080, FrameRate::Fps30)
            ),
            (CameraResolution::P720, FrameRate::Fps30)
        );
        // The preview asks for what the page shows.
        assert_eq!(
            preview_format(&small, &wish(CameraResolution::P1080, FrameRate::Fps60)),
            CameraFormat {
                max_height: Some(720),
                fps: 30
            }
        );
    }
}

//! Which mode of a camera to open, and the size to deliver: the choice of
//! `choose_native_format` and `fit_box` in
//! `client/src/windows/camera_capture.cpp`, as pure functions over a list of
//! modes, tested on scripted lists.

/// How a camera mode is encoded, ranked by the cost of turning it into
/// frames (`subtype_rank`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CameraPixelFormat {
    /// NV12: no conversion.
    Nv12,
    /// YUY2: a cheap repack.
    Yuy2,
    /// Motion JPEG: what most webcams offer at 720p30 and above over USB 2;
    /// a decode.
    Mjpeg,
    /// Anything else uncompressed (RGB24, ...): the reader's converters.
    Other,
    /// H.264 or H.265 from the camera: a full decode. The last resort.
    Compressed,
}

impl CameraPixelFormat {
    /// Lower is better.
    #[must_use]
    pub const fn rank(self) -> u8 {
        match self {
            Self::Nv12 => 0,
            Self::Yuy2 => 1,
            Self::Mjpeg => 2,
            Self::Other => 3,
            Self::Compressed => 4,
        }
    }
}

/// One mode a camera offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CameraMode {
    /// Its size in pixels.
    pub width: u32,
    /// Its size in pixels.
    pub height: u32,
    /// Its frame rate, as a fraction.
    pub rate_num: u32,
    /// Its frame rate, as a fraction. Never 0 in a usable mode.
    pub rate_den: u32,
    /// Its pixel format.
    pub format: CameraPixelFormat,
}

impl CameraMode {
    /// The frame rate in frames per second.
    #[must_use]
    pub fn rate(&self) -> f64 {
        if self.rate_den == 0 {
            0.0
        } else {
            f64::from(self.rate_num) / f64::from(self.rate_den)
        }
    }

    const fn usable(&self) -> bool {
        self.width > 0 && self.height > 0 && self.rate_num > 0 && self.rate_den > 0
    }
}

/// The index of the mode to open for a capture box of `max_w` x `max_h` at
/// `fps`, or `None` when no mode is usable. In order of importance: a mode
/// that reaches the frame rate; one that covers the box (pictures are only
/// ever scaled down); the box's shape (a 4:3 mode is not picked over a
/// 16:9 one for a 16:9 box); the smallest covering size, or else the
/// largest below it; the frame rate closest to the request (a 60 fps mode
/// costs twice the conversions and exposes half as long); the cheapest
/// pixel format. Ties keep the first mode.
#[must_use]
pub fn choose_camera_mode(modes: &[CameraMode], max_w: u32, max_h: u32, fps: u32) -> Option<usize> {
    let box_aspect = f64::from(max_w.max(1)) / f64::from(max_h.max(1));
    let fps = f64::from(fps);
    let key = |mode: &CameraMode| {
        let rate = mode.rate();
        let fast = rate + 0.5 >= fps;
        let covers = mode.width >= max_w || mode.height >= max_h;
        let shaped = (f64::from(mode.width) / f64::from(mode.height) / box_aspect)
            .ln()
            .abs()
            < 0.05;
        let area = i64::from(mode.width) * i64::from(mode.height);
        let rate_error = (rate - fps).abs();
        (
            u8::from(!fast),
            u8::from(!covers),
            u8::from(!shaped),
            if covers { area } else { -area },
            rate_error.round() as i64,
            mode.format.rank(),
            rate_error,
        )
    };
    let mut best: Option<(usize, _)> = None;
    for (index, mode) in modes.iter().enumerate() {
        if !mode.usable() {
            continue;
        }
        let candidate = key(mode);
        let better = match &best {
            None => true,
            Some((_, current)) => candidate.partial_cmp(current) == Some(core::cmp::Ordering::Less),
        };
        if better {
            best = Some((index, candidate));
        }
    }
    best.map(|(index, _)| index)
}

/// Whether a camera with these modes delivers pictures at least `height`
/// pixels high at `fps` frames a second: some usable mode is that high and
/// reaches the rate, as [`choose_camera_mode`] counts reaching it (29.97
/// reaches 30). A list of settings offers a height and a rate only where
/// this holds, so that what is chosen is what the camera then runs at.
/// `false` for a camera without modes: nothing is known to hold.
#[must_use]
pub fn camera_reaches(modes: &[CameraMode], height: u32, fps: u32) -> bool {
    let fps = f64::from(fps);
    modes
        .iter()
        .any(|mode| mode.usable() && mode.height >= height && mode.rate() + 0.5 >= fps)
}

/// `width` x `height` fitted into the box with its aspect kept, never
/// scaled up; both sides even and at least 2.
#[must_use]
pub fn fit_box(width: u32, height: u32, max_w: u32, max_h: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
    let scale = 1.0_f64.min(f64::from(max_w) / w).min(f64::from(max_h) / h);
    let side = |value: f64| ((value * scale).round() as u32 & !1).max(2);
    (side(w), side(h))
}

#[cfg(test)]
mod tests {
    use super::*;
    use CameraPixelFormat::{Compressed, Mjpeg, Nv12, Yuy2};

    const fn mode(width: u32, height: u32, fps: u32, format: CameraPixelFormat) -> CameraMode {
        CameraMode {
            width,
            height,
            rate_num: fps,
            rate_den: 1,
            format,
        }
    }

    /// A typical USB 2 webcam: uncompressed only at small sizes or low
    /// rates, MJPEG for 720p30 and 1080p30.
    const WEBCAM: [CameraMode; 8] = [
        mode(640, 480, 30, Yuy2),
        mode(1280, 720, 10, Yuy2),
        mode(1920, 1080, 5, Yuy2),
        mode(640, 480, 30, Mjpeg),
        mode(1280, 720, 30, Mjpeg),
        mode(1920, 1080, 30, Mjpeg),
        mode(1280, 720, 30, Compressed),
        mode(640, 360, 30, Nv12),
    ];

    #[test]
    fn the_rate_comes_first_then_the_box() {
        // 720p30: the MJPEG mode, not the 10 fps YUY2 one; it covers the box
        // exactly, so it beats 1080p.
        assert_eq!(choose_camera_mode(&WEBCAM, 1280, 720, 30), Some(4));
        // 1080p30: only MJPEG reaches the rate at that size.
        assert_eq!(choose_camera_mode(&WEBCAM, 1920, 1080, 30), Some(5));
        // 1080p at 5 fps: YUY2 at 5 fps is exact and cheaper than MJPEG at
        // 30 (the rate error decides before the format).
        assert_eq!(choose_camera_mode(&WEBCAM, 1920, 1080, 5), Some(2));
    }

    #[test]
    fn the_shape_and_the_smallest_cover() {
        // 640x360: the 16:9 NV12 mode, not the 4:3 ones.
        assert_eq!(choose_camera_mode(&WEBCAM, 640, 360, 30), Some(7));
        // 480x270: still covered best by the 16:9 640x360.
        assert_eq!(choose_camera_mode(&WEBCAM, 480, 270, 30), Some(7));
        // 4:3 box: the 4:3 YUY2 mode before the MJPEG one of the same size.
        assert_eq!(choose_camera_mode(&WEBCAM, 640, 480, 30), Some(0));
    }

    #[test]
    fn nothing_covers_then_the_largest() {
        let modes = [mode(320, 240, 30, Nv12), mode(640, 480, 30, Yuy2)];
        assert_eq!(choose_camera_mode(&modes, 1920, 1080, 30), Some(1));
    }

    #[test]
    fn unusable_modes_are_skipped() {
        let modes = [
            CameraMode {
                rate_den: 0,
                ..mode(1280, 720, 30, Nv12)
            },
            mode(0, 720, 30, Nv12),
            mode(640, 480, 15, Mjpeg),
        ];
        assert_eq!(choose_camera_mode(&modes, 1280, 720, 30), Some(2));
        assert_eq!(choose_camera_mode(&modes[..2], 1280, 720, 30), None);
        assert_eq!(choose_camera_mode(&[], 1280, 720, 30), None);
    }

    #[test]
    fn fractional_rates() {
        let modes = [
            CameraMode {
                rate_num: 30_000,
                rate_den: 1_001,
                ..mode(1280, 720, 0, Mjpeg)
            },
            mode(1280, 720, 15, Nv12),
        ];
        // 29.97 counts as reaching 30.
        assert_eq!(choose_camera_mode(&modes, 1280, 720, 30), Some(0));
    }

    #[test]
    fn a_height_and_a_rate_are_reached_by_one_mode_or_not_at_all() {
        // 720p30 and 1080p30 through MJPEG; 480p30 through anything.
        for height in [480, 720, 1080] {
            assert!(camera_reaches(&WEBCAM, height, 30), "{height}p30");
            assert!(camera_reaches(&WEBCAM, height, 15), "{height}p15");
            // No mode of this camera runs at 60.
            assert!(!camera_reaches(&WEBCAM, height, 60), "{height}p60");
        }
        // Nothing is as high as 1440 pixels, at any rate.
        assert!(!camera_reaches(&WEBCAM, 1440, 5));
        // The height and the rate must come from the same mode: this camera
        // has 1080 pixels at 5 a second and 30 a second at 480 pixels.
        let split = [mode(1920, 1080, 5, Yuy2), mode(640, 480, 30, Yuy2)];
        assert!(camera_reaches(&split, 1080, 5));
        assert!(camera_reaches(&split, 480, 30));
        assert!(!camera_reaches(&split, 1080, 30));
        assert!(!camera_reaches(&split, 720, 15));
    }

    #[test]
    fn nothing_is_reached_without_a_usable_mode() {
        assert!(!camera_reaches(&[], 480, 15));
        let broken = [
            CameraMode {
                rate_den: 0,
                ..mode(1920, 1080, 30, Nv12)
            },
            mode(0, 1080, 30, Nv12),
        ];
        assert!(!camera_reaches(&broken, 480, 15));
        // 29.97 counts as reaching 30, and 59.94 as reaching 60.
        let fractional = [CameraMode {
            rate_num: 60_000,
            rate_den: 1_001,
            ..mode(1280, 720, 0, Mjpeg)
        }];
        assert!(camera_reaches(&fractional, 720, 60));
        assert!(camera_reaches(&fractional, 720, 30));
        assert!(!camera_reaches(&fractional, 720, 120));
    }

    #[test]
    fn fitting_keeps_the_aspect_and_never_scales_up() {
        assert_eq!(fit_box(1920, 1080, 1280, 720), (1280, 720));
        assert_eq!(fit_box(640, 480, 1280, 720), (640, 480));
        assert_eq!(fit_box(1920, 1440, 1280, 720), (960, 720));
        assert_eq!(fit_box(1281, 721, 1280, 720), (1278, 720));
        assert_eq!(fit_box(4, 4, 1, 1), (2, 2));
    }
}

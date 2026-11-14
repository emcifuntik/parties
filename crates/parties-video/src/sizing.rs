//! The size a captured frame is encoded at, and the scaler of the system
//! memory path.
//!
//! [`encode_size`] is the arithmetic of the C++ capture callback
//! (`client/src/windows/app.cpp`): the captured size rounded up to even,
//! times the share's scale factor, rounded up to even again, never below
//! [`MIN_ENCODE_DIMENSION`]. Two additions: a ceiling the encode size is
//! fitted into with its aspect ratio kept (a camera preset, or the largest
//! picture of the software encoder), and the even rounding of a ceiling.
//!
//! [`scale_i420`] is the system-memory twin of the C++ scale blit, which
//! runs on the GPU: a bilinear filter per plane. On the GPU path frames are
//! not scaled here (see [`crate::send`]).

use parties_encdec::{FrameError, I420Frame};

use crate::limits::MIN_ENCODE_DIMENSION;

/// The share's scale setting (`share_scale` of the C++ model, factors 1,
/// 0.75, 0.5 and 0.25).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Scale {
    /// The captured size.
    #[default]
    Full,
    /// Three quarters of each side.
    ThreeQuarters,
    /// Half of each side.
    Half,
    /// A quarter of each side.
    Quarter,
}

impl Scale {
    /// The factor, as a fraction `numerator / 4`.
    const fn quarters(self) -> u64 {
        match self {
            Self::Full => 4,
            Self::ThreeQuarters => 3,
            Self::Half => 2,
            Self::Quarter => 1,
        }
    }

    /// The scale of the C++ setting index (0 to 3; others are clamped).
    #[must_use]
    pub const fn from_index(index: i32) -> Self {
        match index {
            i32::MIN..=0 => Self::Full,
            1 => Self::ThreeQuarters,
            2 => Self::Half,
            _ => Self::Quarter,
        }
    }
}

/// `value` rounded up to an even number (`(v + 1) & ~1u`), saturating.
#[must_use]
pub const fn even(value: u32) -> u32 {
    if value >= u32::MAX - 1 {
        u32::MAX - 1
    } else {
        (value + 1) & !1
    }
}

/// The size to encode a `width` x `height` capture at, with `scale`, fitted
/// into `max` (width, height) when given. Both sides are even and at least
/// [`MIN_ENCODE_DIMENSION`].
#[must_use]
pub fn encode_size(width: u32, height: u32, scale: Scale, max: Option<(u32, u32)>) -> (u32, u32) {
    let (cap_w, cap_h) = (even(width), even(height));
    // Truncation as the C++ `static_cast<uint32_t>(cap_w * sf)`; quarters
    // are exact where the float factors 0.75, 0.5, 0.25 are.
    let scaled = |side: u32| {
        let value = u64::from(side) * scale.quarters() / 4;
        even(u32::try_from(value).unwrap_or(u32::MAX))
    };
    let (mut w, mut h) = (scaled(cap_w), scaled(cap_h));
    if let Some((max_w, max_h)) = max
        && max_w > 0
        && max_h > 0
        && (w > max_w || h > max_h)
    {
        // Fit with the aspect ratio kept: the side that overflows most
        // decides. Rounded down to even so that the fit holds.
        let (w64, h64) = (u64::from(w), u64::from(h));
        let (mw, mh) = (u64::from(max_w), u64::from(max_h));
        let (fit_w, fit_h) = if w64 * mh >= h64 * mw {
            (mw, h64 * mw / w64)
        } else {
            (w64 * mh / h64, mh)
        };
        w = u32::try_from(fit_w).unwrap_or(max_w) & !1;
        h = u32::try_from(fit_h).unwrap_or(max_h) & !1;
    }
    (w.max(MIN_ENCODE_DIMENSION), h.max(MIN_ENCODE_DIMENSION))
}

/// A copy of `frame` scaled to `width` x `height` with a bilinear filter on
/// each plane. The same size is a plain copy.
///
/// # Errors
///
/// [`FrameError::Size`] when the size is outside the bounds of
/// `parties-encdec`.
pub fn scale_i420(frame: &I420Frame, width: u32, height: u32) -> Result<I420Frame, FrameError> {
    let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
    let y = scale_plane(frame.y(), frame.width(), frame.height(), width, height);
    let u = scale_plane(
        frame.u(),
        frame.chroma_width(),
        frame.chroma_height(),
        cw,
        ch,
    );
    let v = scale_plane(
        frame.v(),
        frame.chroma_width(),
        frame.chroma_height(),
        cw,
        ch,
    );
    I420Frame::from_planes(width, height, &y, width as usize, &u, &v, cw as usize)
}

/// Scales one plane without padding from `sw` x `sh` to `dw` x `dh`.
/// Pixel centres are aligned (the convention of GPU samplers), positions in
/// 16.16 fixed point.
fn scale_plane(src: &[u8], sw: u32, sh: u32, dw: u32, dh: u32) -> Vec<u8> {
    let (sw, sh, dw, dh) = (sw as usize, sh as usize, dw as usize, dh as usize);
    let mut out = vec![0_u8; dw * dh];
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || src.len() < sw * sh {
        return out;
    }
    if sw == dw && sh == dh {
        out.copy_from_slice(&src[..sw * sh]);
        return out;
    }
    // Source position of a destination pixel centre, in 16.16:
    // (d + 0.5) * s / d_len - 0.5, clamped to the plane.
    let position = |d: usize, s_len: usize, d_len: usize| -> (usize, usize, u32) {
        let fixed = ((2 * d + 1) * s_len * 65_536 / (2 * d_len)).saturating_sub(32_768);
        let index = (fixed >> 16).min(s_len - 1);
        let next = (index + 1).min(s_len - 1);
        let weight = if index == s_len - 1 {
            0
        } else {
            (fixed & 0xffff) as u32
        };
        (index, next, weight)
    };
    let columns: Vec<(usize, usize, u32)> = (0..dw).map(|x| position(x, sw, dw)).collect();
    for (y, out_row) in out.chunks_exact_mut(dw).enumerate() {
        let (y0, y1, wy) = position(y, sh, dh);
        let (row0, row1) = (&src[y0 * sw..y0 * sw + sw], &src[y1 * sw..y1 * sw + sw]);
        for (pixel, &(x0, x1, wx)) in out_row.iter_mut().zip(&columns) {
            let top = u32::from(row0[x0]) * (65_536 - wx) + u32::from(row0[x1]) * wx;
            let bottom = u32::from(row1[x0]) * (65_536 - wx) + u32::from(row1[x1]) * wx;
            // top and bottom are below 2^24; the blend fits u64.
            let value = (u64::from(top) * u64::from(65_536 - wy)
                + u64::from(bottom) * u64::from(wy)
                + (1 << 31))
                >> 32;
            *pixel = u8::try_from(value).unwrap_or(u8::MAX);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn even_rounds_up() {
        assert_eq!(even(0), 0);
        assert_eq!(even(1), 2);
        assert_eq!(even(1919), 1920);
        assert_eq!(even(1920), 1920);
        assert_eq!(even(u32::MAX), u32::MAX - 1);
    }

    #[test]
    fn the_scale_factors_of_the_cpp() {
        assert_eq!(encode_size(1920, 1080, Scale::Full, None), (1920, 1080));
        assert_eq!(
            encode_size(1920, 1080, Scale::ThreeQuarters, None),
            (1440, 810)
        );
        assert_eq!(encode_size(1920, 1080, Scale::Half, None), (960, 540));
        assert_eq!(encode_size(1920, 1080, Scale::Quarter, None), (480, 270));
        // Odd captures: even first, then scaled, then even again.
        assert_eq!(encode_size(1365, 767, Scale::Full, None), (1366, 768));
        assert_eq!(
            encode_size(1365, 767, Scale::ThreeQuarters, None),
            (1024, 576)
        );
        assert_eq!(encode_size(2561, 1441, Scale::Half, None), (1282, 722));
        assert_eq!(Scale::from_index(-3), Scale::Full);
        assert_eq!(Scale::from_index(1), Scale::ThreeQuarters);
        assert_eq!(Scale::from_index(2), Scale::Half);
        assert_eq!(Scale::from_index(9), Scale::Quarter);
    }

    #[test]
    fn never_below_the_minimum() {
        assert_eq!(encode_size(100, 40, Scale::Quarter, None), (64, 64));
        assert_eq!(encode_size(0, 0, Scale::Full, None), (64, 64));
        assert_eq!(encode_size(1, 1, Scale::Full, Some((2, 2))), (64, 64));
    }

    #[test]
    fn a_ceiling_keeps_the_aspect_ratio_and_evenness() {
        // 4K into 1080p.
        assert_eq!(
            encode_size(3840, 2160, Scale::Full, Some((1920, 1080))),
            (1920, 1080)
        );
        // An ultrawide: the width decides.
        assert_eq!(
            encode_size(3440, 1440, Scale::Full, Some((1920, 1080))),
            (1920, 802)
        );
        // A portrait window: the height decides.
        assert_eq!(
            encode_size(1000, 3000, Scale::Full, Some((1920, 1080))),
            (360, 1080)
        );
        // Already inside: untouched.
        assert_eq!(
            encode_size(1280, 720, Scale::Full, Some((1920, 1080))),
            (1280, 720)
        );
        // A ceiling of zero is no ceiling.
        assert_eq!(
            encode_size(3840, 2160, Scale::Full, Some((0, 1080))),
            (3840, 2160)
        );
        for (w, h) in [(1921, 1081), (3001, 1999), (777, 4095)] {
            let (fw, fh) = encode_size(w, h, Scale::Full, Some((1280, 720)));
            assert!(fw <= 1280 && fh <= 720, "{w}x{h} -> {fw}x{fh}");
            assert_eq!((fw % 2, fh % 2), (0, 0));
        }
    }

    fn flat(width: u32, height: u32, value: u8) -> I420Frame {
        let (cw, ch) = (width.div_ceil(2), height.div_ceil(2));
        let y = vec![value; (width * height) as usize];
        let c = vec![128; (cw * ch) as usize];
        I420Frame::from_planes(width, height, &y, width as usize, &c, &c, cw as usize).unwrap()
    }

    #[test]
    fn scaling_keeps_a_flat_plane_flat() {
        let scaled = scale_i420(&flat(640, 360, 77), 320, 180).unwrap();
        assert_eq!((scaled.width(), scaled.height()), (320, 180));
        assert!(scaled.y().iter().all(|&p| p == 77));
        assert!(scaled.u().iter().all(|&p| p == 128));
        let scaled = scale_i420(&flat(100, 60, 200), 333, 251).unwrap();
        assert!(scaled.y().iter().all(|&p| p == 200));
    }

    #[test]
    fn scaling_keeps_a_gradient_monotonic_and_in_range() {
        let (w, h) = (256_u32, 64_u32);
        let y: Vec<u8> = (0..w * h).map(|i| (i % w) as u8).collect();
        let c = vec![128; 128 * 32];
        let frame = I420Frame::from_planes(w, h, &y, w as usize, &c, &c, 128).unwrap();
        let scaled = scale_i420(&frame, 192, 48).unwrap();
        let row = &scaled.y()[..192];
        assert!(row.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(row[0] <= 2 && row[191] >= 253, "{} {}", row[0], row[191]);
    }

    #[test]
    fn the_same_size_is_a_copy() {
        let frame = crate::source::synthetic::render(5, 320, 180).unwrap();
        let copy = scale_i420(&frame, 320, 180).unwrap();
        assert_eq!(copy.y(), frame.y());
        assert_eq!(copy.v(), frame.v());
    }

    #[test]
    fn an_out_of_bounds_size_is_an_error() {
        assert!(scale_i420(&flat(64, 64, 1), 0, 64).is_err());
    }
}

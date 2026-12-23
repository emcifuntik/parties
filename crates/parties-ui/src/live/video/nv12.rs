//! The copy of a picture in memory into the NV12 the toolkit draws: from
//! the I420 planes of a software decoder and of the capture, and from the
//! padded NV12 of a hardware decoder. [`Surface`](super::Surface)
//! makes it once per picture.

use super::super::limits::MAX_SURFACE_SIDE;

/// Writes the NV12 picture of three I420 planes into `out`, which keeps its
/// allocation: the Y plane as it is, then the U and V planes interleaved.
/// The planes have no padding: `width` bytes a row of Y, half of it,
/// rounded up, a row of U and of V.
///
/// Returns the size of the picture written: `width` and `height` with an
/// odd side made even by leaving its last column or row out. `None` when
/// nothing is left of the picture then, when a side is longer than
/// [`MAX_SURFACE_SIDE`], or when a plane is shorter than its size says;
/// `out` is empty then.
pub(super) fn nv12_from_i420(
    out: &mut Vec<u8>,
    (y, u, v): (&[u8], &[u8], &[u8]),
    width: u32,
    height: u32,
) -> Option<(u32, u32)> {
    out.clear();
    if width > MAX_SURFACE_SIDE || height > MAX_SURFACE_SIDE {
        return None;
    }
    let (source_width, source_height) = (width as usize, height as usize);
    let (even_width, even_height) = (source_width & !1, source_height & !1);
    if even_width == 0 || even_height == 0 {
        return None;
    }
    let chroma_stride = source_width.div_ceil(2);
    let chroma_rows = source_height.div_ceil(2);
    let chroma_len = chroma_stride.checked_mul(chroma_rows)?;
    if y.len() < source_width.checked_mul(source_height)?
        || u.len() < chroma_len
        || v.len() < chroma_len
    {
        return None;
    }
    let luma = even_width * even_height;
    out.reserve(luma + luma / 2);
    if even_width == source_width {
        out.extend_from_slice(&y[..luma]);
    } else {
        for row in y.chunks_exact(source_width).take(even_height) {
            out.extend_from_slice(&row[..even_width]);
        }
    }
    out.resize(luma + luma / 2, 0);
    let rows = out[luma..]
        .chunks_exact_mut(even_width)
        .zip(u.chunks_exact(chroma_stride))
        .zip(v.chunks_exact(chroma_stride));
    for ((pairs, u_row), v_row) in rows {
        for ((pair, u), v) in pairs.chunks_exact_mut(2).zip(u_row).zip(v_row) {
            pair[0] = *u;
            pair[1] = *v;
        }
    }
    // Even sides of at most `MAX_SURFACE_SIDE`: both fit.
    Some((
        u32::try_from(even_width).ok()?,
        u32::try_from(even_height).ok()?,
    ))
}

/// Writes an NV12 picture whose two planes have `stride` bytes per row (a
/// hardware decoder's picture in memory) into `out`, which keeps its
/// allocation: a plain copy of both planes, row by row only when the rows
/// are longer than the picture or a side is odd.
///
/// Returns the size written, as [`nv12_from_i420`] does: an odd side made
/// even by leaving its last column or row out. `None` when nothing is left,
/// a side is longer than [`MAX_SURFACE_SIDE`], the stride is shorter than
/// the width rounded up to even, or a plane is shorter than its size says;
/// `out` is empty then.
pub(super) fn nv12_from_nv12(
    out: &mut Vec<u8>,
    (y, uv): (&[u8], &[u8]),
    stride: usize,
    width: u32,
    height: u32,
) -> Option<(u32, u32)> {
    out.clear();
    if width > MAX_SURFACE_SIDE || height > MAX_SURFACE_SIDE {
        return None;
    }
    let (source_width, source_height) = (width as usize, height as usize);
    let (even_width, even_height) = (source_width & !1, source_height & !1);
    if even_width == 0 || even_height == 0 || stride < (source_width + 1) & !1 {
        return None;
    }
    let chroma_rows = source_height.div_ceil(2);
    if y.len() < stride.checked_mul(source_height)? || uv.len() < stride.checked_mul(chroma_rows)? {
        return None;
    }
    let luma = even_width * even_height;
    out.reserve(luma + luma / 2);
    if stride == even_width {
        // Rows without padding: each plane is one copy.
        out.extend_from_slice(&y[..luma]);
        out.extend_from_slice(&uv[..luma / 2]);
    } else {
        for row in y.chunks(stride).take(even_height) {
            out.extend_from_slice(&row[..even_width]);
        }
        for row in uv.chunks(stride).take(even_height / 2) {
            out.extend_from_slice(&row[..even_width]);
        }
    }
    Some((
        u32::try_from(even_width).ok()?,
        u32::try_from(even_height).ok()?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture whose Y samples count up, with U all `u` and V all `v`.
    fn planes(width: usize, height: usize, u: u8, v: u8) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let chroma = width.div_ceil(2) * height.div_ceil(2);
        (
            (0..width * height).map(|at| (at % 251) as u8).collect(),
            vec![u; chroma],
            vec![v; chroma],
        )
    }

    #[test]
    fn an_even_picture_keeps_its_luma_and_interleaves_its_chroma() {
        let (y, mut u, mut v) = planes(4, 2, 0, 0);
        u.copy_from_slice(&[10, 11]);
        v.copy_from_slice(&[20, 21]);
        let mut out = vec![0xff; 3];
        let size = nv12_from_i420(&mut out, (&y, &u, &v), 4, 2);
        assert_eq!(size, Some((4, 2)));
        assert_eq!(out[..8], y[..]);
        assert_eq!(out[8..], [10, 20, 11, 21]);
    }

    #[test]
    fn an_odd_picture_loses_its_last_column_and_row() {
        // 5 by 3: three chroma samples a row, two chroma rows.
        let (y, u, v) = planes(5, 3, 7, 9);
        let mut out = Vec::new();
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v), 5, 3), Some((4, 2)));
        assert_eq!(out.len(), 4 * 2 + 4);
        assert_eq!(out[..4], y[..4]);
        assert_eq!(out[4..8], y[5..9]);
        assert_eq!(out[8..], [7, 9, 7, 9]);
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        let (y, u, v) = planes(4, 4, 1, 2);
        let mut out = vec![1, 2, 3];
        // A side of one pixel leaves nothing.
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v), 1, 4), None);
        assert!(out.is_empty());
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v), 4, 0), None);
        // Planes shorter than the size says.
        assert_eq!(nv12_from_i420(&mut out, (&y[..15], &u, &v), 4, 4), None);
        assert_eq!(nv12_from_i420(&mut out, (&y, &u[..3], &v), 4, 4), None);
        assert_eq!(nv12_from_i420(&mut out, (&y, &u, &v[..3]), 4, 4), None);
        // A size no codec makes.
        assert_eq!(
            nv12_from_i420(&mut out, (&y, &u, &v), MAX_SURFACE_SIDE + 2, 2),
            None
        );
        assert_eq!(
            nv12_from_i420(&mut out, (&y, &u, &v), u32::MAX, u32::MAX),
            None
        );
        assert!(out.is_empty());
    }

    #[test]
    fn the_buffer_is_reused() {
        let (y, u, v) = planes(64, 36, 3, 4);
        let mut out = Vec::new();
        nv12_from_i420(&mut out, (&y, &u, &v), 64, 36).expect("a picture");
        let (pointer, capacity) = (out.as_ptr(), out.capacity());
        nv12_from_i420(&mut out, (&y, &u, &v), 64, 36).expect("a picture");
        assert_eq!((out.as_ptr(), out.capacity()), (pointer, capacity));
    }

    /// An NV12 picture with `stride` bytes per row: luma samples that
    /// count up, chroma pairs `(u, v)`, and 0xEE in the padding.
    fn nv12(width: usize, height: usize, stride: usize, u: u8, v: u8) -> (Vec<u8>, Vec<u8>) {
        let mut y = vec![0xEE; stride * height];
        for row in 0..height {
            for col in 0..width {
                y[row * stride + col] = ((row * width + col) % 251) as u8;
            }
        }
        let mut uv = vec![0xEE; stride * height.div_ceil(2)];
        for row in 0..height.div_ceil(2) {
            for pair in 0..width.div_ceil(2) {
                uv[row * stride + 2 * pair] = u;
                uv[row * stride + 2 * pair + 1] = v;
            }
        }
        (y, uv)
    }

    #[test]
    fn a_tight_nv12_picture_is_copied_as_it_is() {
        let (y, uv) = nv12(6, 4, 6, 10, 20);
        let mut out = Vec::new();
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 6, 6, 4), Some((6, 4)));
        assert_eq!(out[..24], y[..]);
        assert_eq!(out[24..], uv[..]);
    }

    #[test]
    fn a_padded_nv12_picture_loses_its_padding() {
        // 1920 wide in rows of 2048, as a decoder's surface may have.
        let (y, uv) = nv12(8, 4, 16, 3, 4);
        let mut out = Vec::new();
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 16, 8, 4), Some((8, 4)));
        assert_eq!(out.len(), 8 * 4 * 3 / 2);
        assert!(!out.contains(&0xEE), "no padding byte is copied");
        assert_eq!(out[8..16], y[16..24]);
        assert_eq!(out[32..], [3, 4, 3, 4, 3, 4, 3, 4, 3, 4, 3, 4, 3, 4, 3, 4]);
    }

    #[test]
    fn an_odd_nv12_picture_loses_its_last_column_and_row() {
        // 5 by 3: rows of 6 bytes, the sixth luma byte padding.
        let (y, uv) = nv12(5, 3, 6, 7, 9);
        let mut out = Vec::new();
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 6, 5, 3), Some((4, 2)));
        assert_eq!(out.len(), 4 * 2 + 4);
        assert_eq!(out[..4], y[..4]);
        assert_eq!(out[4..8], y[6..10]);
        assert_eq!(out[8..], [7, 9, 7, 9]);
    }

    #[test]
    fn an_nv12_picture_that_does_not_fit_its_size_is_refused() {
        let (y, uv) = nv12(4, 4, 4, 1, 2);
        let mut out = vec![1, 2, 3];
        // A stride shorter than the even width.
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 3, 4, 4), None);
        assert!(out.is_empty());
        // Planes shorter than the size says.
        assert_eq!(nv12_from_nv12(&mut out, (&y[..15], &uv), 4, 4, 4), None);
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv[..7]), 4, 4, 4), None);
        // Nothing left of a side of one pixel; a side no codec makes.
        assert_eq!(nv12_from_nv12(&mut out, (&y, &uv), 4, 1, 4), None);
        assert_eq!(
            nv12_from_nv12(&mut out, (&y, &uv), 4, MAX_SURFACE_SIDE + 2, 2),
            None
        );
        assert!(out.is_empty());
    }

    #[test]
    fn the_nv12_buffer_is_reused() {
        let (y, uv) = nv12(64, 36, 80, 3, 4);
        let mut out = Vec::new();
        nv12_from_nv12(&mut out, (&y, &uv), 80, 64, 36).expect("a picture");
        let (pointer, capacity) = (out.as_ptr(), out.capacity());
        nv12_from_nv12(&mut out, (&y, &uv), 80, 64, 36).expect("a picture");
        assert_eq!((out.as_ptr(), out.capacity()), (pointer, capacity));
    }
}

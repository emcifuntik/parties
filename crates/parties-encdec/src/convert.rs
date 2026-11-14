//! Pixel conversions the backends do on the CPU. Pure functions over
//! slices, so that they are tested where no device is.
//!
//! | Function | C++ |
//! |---|---|
//! | [`bgra_to_i420`] | The BGRA to I420 loop of `OpenH264Encoder::encode` (BT.601, limited range, top-left chroma sample) |
//! | [`nv12_to_i420`] | The deinterleaving loop of `MftDecoder::collect_output` |
//! | [`i420_to_nv12`] | New: the Media Foundation encoder fed from system memory |
//! | [`pad_i420`] | New: an odd-sized picture handed to an encoder that encodes the even size `create_encoder` rounds up to |
//!
//! Every function checks its slices and returns `None` instead of
//! indexing out of bounds.

use crate::frame::I420Frame;

/// The length of an I420 picture of `width` by `height` stored without
/// padding: a full Y plane and two chroma planes of half the size, rounded
/// up.
#[must_use]
pub const fn i420_len(width: u32, height: u32) -> usize {
    let luma = width as usize * height as usize;
    let chroma = width.div_ceil(2) as usize * height.div_ceil(2) as usize;
    luma + 2 * chroma
}

/// The length of an NV12 picture of `width` by `height` stored without
/// padding: a full Y plane and one interleaved chroma plane.
#[must_use]
pub const fn nv12_len(width: u32, height: u32) -> usize {
    let luma = width as usize * height as usize;
    let chroma = width.div_ceil(2) as usize * 2 * height.div_ceil(2) as usize;
    luma + chroma
}

/// Converts packed BGRA (`stride` bytes from one row to the next) into
/// I420 in `out`, which must be [`i420_len`] bytes long.
///
/// The arithmetic is the C++ one exactly: BT.601 with limited range in
/// fixed point (`Y = ((66 R + 129 G + 25 B + 128) >> 8) + 16`), and each
/// chroma sample taken from the top-left pixel of its 2x2 block instead of
/// their average.
///
/// `None` when a slice is too short or the stride shorter than a row.
#[must_use]
pub fn bgra_to_i420(
    bgra: &[u8],
    stride: usize,
    width: u32,
    height: u32,
    out: &mut [u8],
) -> Option<()> {
    let (w, h) = (width as usize, height as usize);
    if stride < w.checked_mul(4)? || out.len() != i420_len(width, height) {
        return None;
    }
    let (cw, ch) = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
    let (y_plane, chroma) = out.split_at_mut(w * h);
    let (u_plane, v_plane) = chroma.split_at_mut(cw * ch);
    for y in 0..h {
        let start = y.checked_mul(stride)?;
        let row = bgra.get(start..start.checked_add(w * 4)?)?;
        let y_row = &mut y_plane[y * w..(y + 1) * w];
        for (pixel, luma) in row.chunks_exact(4).zip(y_row.iter_mut()) {
            let (b, g, r) = (
                i32::from(pixel[0]),
                i32::from(pixel[1]),
                i32::from(pixel[2]),
            );
            *luma = (((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8;
        }
        if y % 2 == 0 {
            let uv_row = y / 2;
            let u_row = &mut u_plane[uv_row * cw..(uv_row + 1) * cw];
            let v_row = &mut v_plane[uv_row * cw..(uv_row + 1) * cw];
            for (x, pixel) in row.chunks_exact(4).step_by(2).enumerate() {
                let (b, g, r) = (
                    i32::from(pixel[0]),
                    i32::from(pixel[1]),
                    i32::from(pixel[2]),
                );
                u_row[x] = (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8;
                v_row[x] = (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8;
            }
        }
    }
    Some(())
}

/// Splits an NV12 picture (a Y plane, then interleaved U and V samples,
/// both `stride` bytes per row) into an [`I420Frame`] of `width` by
/// `height`. `uv_offset` is where the chroma plane starts in `nv12`: the
/// stride times the height of the surface, which a decoder may round up
/// (1088 rows for 1080p).
///
/// `None` when the size is outside the bounds of the crate or a plane is
/// too short.
#[must_use]
pub fn nv12_to_i420(
    nv12: &[u8],
    stride: usize,
    uv_offset: usize,
    width: u32,
    height: u32,
) -> Option<I420Frame> {
    let w = width as usize;
    let (cw, ch) = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
    if stride < w || stride < cw * 2 {
        return None;
    }
    let luma = nv12.get(..uv_offset)?;
    let chroma = nv12.get(uv_offset..)?;
    let mut u = vec![0_u8; cw * ch];
    let mut v = vec![0_u8; cw * ch];
    for row in 0..ch {
        let start = row.checked_mul(stride)?;
        let source = chroma.get(start..start.checked_add(cw * 2)?)?;
        for (x, pair) in source.chunks_exact(2).enumerate() {
            u[row * cw + x] = pair[0];
            v[row * cw + x] = pair[1];
        }
    }
    I420Frame::from_planes(width, height, luma, stride, &u, &v, cw).ok()
}

/// Interleaves an [`I420Frame`] into NV12 without padding: a Y plane of
/// `width` bytes per row, then the chroma plane of `2 * ceil(width / 2)`
/// bytes per row, written to `out`, which must be [`nv12_len`] bytes long.
#[must_use]
pub fn i420_to_nv12(frame: &I420Frame, out: &mut [u8]) -> Option<()> {
    let (width, height) = (frame.width(), frame.height());
    if out.len() != nv12_len(width, height) {
        return None;
    }
    let luma = width as usize * height as usize;
    let (y_out, uv_out) = out.split_at_mut(luma);
    y_out.copy_from_slice(frame.y());
    for ((pair, u), v) in uv_out.chunks_exact_mut(2).zip(frame.u()).zip(frame.v()) {
        pair[0] = *u;
        pair[1] = *v;
    }
    Some(())
}

/// Copies `frame` into `out` as an I420 picture of `width` by `height`,
/// which is at least as large: the last column and the last row are
/// repeated into the extra ones, so that the edge does not bleed a border
/// into the picture when it is encoded. `out` is resized to
/// [`i420_len`] of the larger size.
///
/// `None` when the target is smaller than the frame.
#[must_use]
pub fn pad_i420(frame: &I420Frame, width: u32, height: u32, out: &mut Vec<u8>) -> Option<()> {
    if width < frame.width() || height < frame.height() {
        return None;
    }
    out.clear();
    out.resize(i420_len(width, height), 0);
    let (luma, chroma) = out.split_at_mut(width as usize * height as usize);
    let chroma_len = width.div_ceil(2) as usize * height.div_ceil(2) as usize;
    let (u, v) = chroma.split_at_mut(chroma_len);
    pad_plane(
        frame.y(),
        frame.width() as usize,
        frame.height() as usize,
        luma,
        width as usize,
        height as usize,
    )?;
    let (source_cw, source_ch) = (
        frame.chroma_width() as usize,
        frame.chroma_height() as usize,
    );
    let (cw, ch) = (width.div_ceil(2) as usize, height.div_ceil(2) as usize);
    pad_plane(frame.u(), source_cw, source_ch, u, cw, ch)?;
    pad_plane(frame.v(), source_cw, source_ch, v, cw, ch)
}

/// Copies a plane of `sw` by `sh` into one of `dw` by `dh` (both without
/// padding), repeating the last column and row.
fn pad_plane(
    source: &[u8],
    sw: usize,
    sh: usize,
    out: &mut [u8],
    dw: usize,
    dh: usize,
) -> Option<()> {
    if sw == 0 || sh == 0 || source.len() < sw * sh || out.len() < dw * dh {
        return None;
    }
    for row in 0..dh {
        let source_row = &source[row.min(sh - 1) * sw..][..sw];
        let out_row = &mut out[row * dw..][..dw];
        out_row[..sw].copy_from_slice(source_row);
        let last = source_row[sw - 1];
        out_row[sw..].fill(last);
    }
    Some(())
}

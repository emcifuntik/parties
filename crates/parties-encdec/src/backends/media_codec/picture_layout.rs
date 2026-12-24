//! Where the samples of a decoded picture are in the buffer of a codec.
//!
//! A codec describes its buffers with a few numbers in its output format,
//! and the decoders of phones fill them in with little care. Nothing of it
//! is taken on trust: every plane that comes out of [`locate`] lies inside
//! the buffer.

use crate::codec::Backend;
use crate::error::DecodeError;
use crate::frame::{FrameError, GpuFrame, I420Frame, Nv12Frame, Nv12Pool};

/// The layouts of 4:2:0 pictures with 8 bits, by their numbers.
///
/// Unless said otherwise from `MediaCodecInfo.CodecCapabilities` of Android's
/// API 36.
pub mod color {
    /// `COLOR_FormatYUV420Planar`: Y, then U, then V.
    pub const PLANAR: i32 = 19;
    /// `COLOR_FormatYUV420PackedPlanar`, taken as [`PLANAR`]; not seen.
    pub const PACKED_PLANAR: i32 = 20;
    /// `COLOR_FormatYUV420SemiPlanar`: Y, then U and V in pairs (NV12).
    pub const SEMI_PLANAR: i32 = 21;
    /// `COLOR_FormatYUV420PackedSemiPlanar`, taken as [`SEMI_PLANAR`]; not
    /// seen.
    pub const PACKED_SEMI_PLANAR: i32 = 39;
    /// `COLOR_FormatYUV420Flexible`: any of them. Only asked for.
    pub const FLEXIBLE: i32 = 0x7F42_0888;
    /// `COLOR_QCOM_FormatYUV420SemiPlanar`, taken as [`SEMI_PLANAR`] for that
    /// name and because WebRTC does (`MediaCodecUtils.java`). Qualcomm's
    /// `OMX_QCOMExtns.h` calls the same number `YVU420SemiPlanar`, V first; no
    /// decoder was seen to give it.
    pub const QCOM_SEMI_PLANAR: i32 = 0x7FA3_0C00;
    /// `QOMX_COLOR_FORMATYUV420PackedSemiPlanar32m` of Qualcomm's
    /// `OMX_QCOMExtns.h`: [`SEMI_PLANAR`] with a stride and a slice height
    /// larger than the picture, as WebRTC reads it (`MediaCodecUtils.java`).
    /// Not seen.
    pub const QCOM_SEMI_PLANAR_32M: i32 = 0x7FA3_0C04;
}

/// The visible part of a picture, in pixels. The last column and the last
/// row belong to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    /// The first column.
    pub left: i32,
    /// The first row.
    pub top: i32,
    /// The last column.
    pub right: i32,
    /// The last row.
    pub bottom: i32,
}

/// What a codec says about its output, unchecked. `None` is what it does
/// not say.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputFormat {
    /// One of [`color`], or a layout that is not read.
    pub color_format: Option<i32>,
    /// The coded width in pixels.
    pub width: Option<i32>,
    /// The coded height in pixels.
    pub height: Option<i32>,
    /// The bytes from one row of luma to the next.
    pub stride: Option<i32>,
    /// The rows from the start of the luma plane to that of the chroma.
    pub slice_height: Option<i32>,
    /// The visible part; everything when it is not said.
    pub crop: Option<Crop>,
}

/// One plane of a picture in a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plane {
    /// Where its first visible sample is.
    pub offset: usize,
    /// The bytes from one row to the next.
    pub stride: usize,
}

/// The chroma samples of a picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chroma {
    /// U and V in pairs, as in NV12.
    Pairs(Plane),
    /// A plane each, as in I420.
    Planes {
        /// The U plane.
        u: Plane,
        /// The V plane.
        v: Plane,
    },
}

/// The visible picture in a buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureLayout {
    /// The visible width in pixels.
    pub width: u32,
    /// The visible height in pixels.
    pub height: u32,
    /// The Y plane.
    pub luma: Plane,
    /// The U and V samples.
    pub chroma: Chroma,
}

/// The picture is in no layout that is read here.
const fn unsupported(reason: &'static str) -> DecodeError {
    DecodeError::UnsupportedFormat {
        backend: Backend::MediaCodec,
        reason,
    }
}

const NOT_A_SIZE: DecodeError = unsupported("the size of its pictures is none");
const BUFFER_TOO_SHORT: DecodeError = unsupported("a picture does not fit into its buffer");

/// A length the codec gave, when it is one.
fn length(value: Option<i32>) -> Option<usize> {
    value
        .and_then(|value| usize::try_from(value).ok())
        .filter(|value| *value > 0)
}

/// The first and the number of the visible pixels in one direction, for the
/// first and the last one a codec names.
fn visible(first: i32, last: i32) -> Option<(usize, usize)> {
    let first = usize::try_from(first).ok()?;
    let last = usize::try_from(last).ok()?;
    Some((first, last.checked_sub(first)?.checked_add(1)?))
}

/// The plane whose rows of `row_len` bytes begin at `column` of the rows of
/// `stride` bytes from `start` on, `first_row` rows down. `None` when one of
/// its `rows` rows is longer than the stride or lies outside of `len` bytes.
fn plane(
    len: usize,
    start: usize,
    stride: usize,
    (first_row, rows): (usize, usize),
    (column, row_len): (usize, usize),
) -> Option<Plane> {
    let offset = first_row
        .checked_mul(stride)?
        .checked_add(start)?
        .checked_add(column)?;
    let last_row = rows
        .checked_sub(1)?
        .checked_mul(stride)?
        .checked_add(offset)?;
    let fits = column.checked_add(row_len)? <= stride && last_row.checked_add(row_len)? <= len;
    fits.then_some(Plane { offset, stride })
}

/// Finds the visible picture in a buffer of `len` bytes that `format`
/// describes.
///
/// A stride or a slice height that is missing or smaller than the coded size
/// is that size. Where the chroma planes begin and how far apart their rows
/// are is not said by a codec: planes of their own have half the stride and
/// half the slice height of the luma plane, rounded up.
///
/// # Errors
///
/// [`DecodeError::UnsupportedFormat`] for a layout that is not in [`color`]
/// (one with 10 bits among them), and for numbers that are no picture or
/// point outside of the buffer.
pub fn locate(format: &OutputFormat, len: usize) -> Result<PictureLayout, DecodeError> {
    let pairs = match format.color_format {
        Some(
            color::SEMI_PLANAR
            | color::PACKED_SEMI_PLANAR
            | color::QCOM_SEMI_PLANAR
            | color::QCOM_SEMI_PLANAR_32M,
        ) => true,
        Some(color::PLANAR | color::PACKED_PLANAR) => false,
        _ => return Err(unsupported("the layout of its pictures is not known")),
    };
    let coded_width = length(format.width).ok_or(NOT_A_SIZE)?;
    let coded_height = length(format.height).ok_or(NOT_A_SIZE)?;
    let stride = length(format.stride).map_or(coded_width, |stride| stride.max(coded_width));
    let slice_height =
        length(format.slice_height).map_or(coded_height, |rows| rows.max(coded_height));
    let (left, width, top, height) = match format.crop {
        None => (0, coded_width, 0, coded_height),
        Some(crop) => {
            let (left, width) = visible(crop.left, crop.right).ok_or(NOT_A_SIZE)?;
            let (top, height) = visible(crop.top, crop.bottom).ok_or(NOT_A_SIZE)?;
            (left, width, top, height)
        }
    };
    if top
        .checked_add(height)
        .is_none_or(|rows| rows > slice_height)
    {
        return Err(BUFFER_TOO_SHORT);
    }
    let luma = plane(len, 0, stride, (top, height), (left, width)).ok_or(BUFFER_TOO_SHORT)?;
    let chroma_rows = (top / 2, height.div_ceil(2));
    let chroma_width = width.div_ceil(2);
    let chroma = || {
        let start = stride.checked_mul(slice_height)?;
        if pairs {
            // A row of pairs is even, whatever the luma row is.
            let stride = stride.checked_next_multiple_of(2)?;
            let columns = (left / 2 * 2, chroma_width * 2);
            return plane(len, start, stride, chroma_rows, columns).map(Chroma::Pairs);
        }
        let stride = stride.div_ceil(2);
        let columns = (left / 2, chroma_width);
        let start_of_v = stride
            .checked_mul(slice_height.div_ceil(2))?
            .checked_add(start)?;
        Some(Chroma::Planes {
            u: plane(len, start, stride, chroma_rows, columns)?,
            v: plane(len, start_of_v, stride, chroma_rows, columns)?,
        })
    };
    Ok(PictureLayout {
        width: u32::try_from(width).map_err(|_| NOT_A_SIZE)?,
        height: u32::try_from(height).map_err(|_| NOT_A_SIZE)?,
        luma,
        chroma: chroma().ok_or(BUFFER_TOO_SHORT)?,
    })
}

/// Copies the picture that `format` describes out of `buffer`: pairs of
/// chroma samples as NV12 into a buffer of `pool`, planes as I420.
///
/// `None` when every buffer of the pool is out: the picture is dropped and
/// counted there ([`Nv12Pool::exhausted`]). It is not an error of the
/// stream, whose references are fine.
///
/// # Errors
///
/// As [`locate`], and for a picture outside of the sizes of this crate.
pub fn copy_picture(
    format: &OutputFormat,
    buffer: &[u8],
    pool: &Nv12Pool,
    timestamp: i64,
) -> Result<Option<GpuFrame>, DecodeError> {
    let layout = locate(format, buffer.len())?;
    let (width, height, luma) = (layout.width, layout.height, layout.luma);
    let copied = match layout.chroma {
        Chroma::Pairs(chroma) => {
            let row = |plane: Plane, index: u32| {
                let start = plane.stride.checked_mul(index as usize)?;
                buffer.get(start.checked_add(plane.offset)?..)
            };
            Nv12Frame::copy_rows(
                pool,
                width,
                height,
                |index| row(luma, index),
                |index| row(chroma, index),
            )
            .map(|picture| GpuFrame::from_nv12(picture, timestamp))
        }
        Chroma::Planes { u, v } => {
            let from = |plane: Plane| buffer.get(plane.offset..).unwrap_or_default();
            I420Frame::from_planes(
                width,
                height,
                from(luma),
                luma.stride,
                from(u),
                from(v),
                u.stride,
            )
            .map(|picture| GpuFrame::from_i420(picture, timestamp))
        }
    };
    match copied {
        Ok(picture) => Ok(Some(picture)),
        Err(FrameError::PoolExhausted) => Ok(None),
        Err(FrameError::Size { .. }) => Err(NOT_A_SIZE),
        Err(FrameError::PlaneTooShort { .. }) => Err(BUFFER_TOO_SHORT),
    }
}

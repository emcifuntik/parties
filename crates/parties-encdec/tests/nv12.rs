//! The NV12 pictures of the hardware decoders' system-memory paths, without
//! a graphics card: the bounded pool their buffers come from, and the copy
//! out of a decoder's surface (odd sizes, the coded rows below a 1080p
//! picture, a stride wider than the picture).

use parties_encdec::limits::NV12_POOL_BUFFERS;
use parties_encdec::{FrameError, GpuFrame, Nv12Frame, Nv12Pool, Surface, SurfaceKind};

/// A decoder's surface: `coded_height` rows of luma then half as many of
/// chroma, `stride` bytes each. Luma sample (x, y) is `x + 3y`, chroma pair
/// x of row y is (`100 + x + y`, `200 + x + y`), all wrapping; the padding
/// is 0xEE so that a copy that takes it shows.
fn surface(width: u32, stride: usize, coded_height: u32) -> (Vec<u8>, usize) {
    let uv_offset = stride * coded_height as usize;
    let mut data = vec![0xEE_u8; uv_offset + stride * coded_height.div_ceil(2) as usize];
    for y in 0..coded_height as usize {
        for x in 0..width as usize {
            data[y * stride + x] = (x + 3 * y) as u8;
        }
    }
    for y in 0..coded_height.div_ceil(2) as usize {
        for pair in 0..width.div_ceil(2) as usize {
            data[uv_offset + y * stride + 2 * pair] = (100 + pair + y) as u8;
            data[uv_offset + y * stride + 2 * pair + 1] = (200 + pair + y) as u8;
        }
    }
    (data, uv_offset)
}

/// Checks every visible sample of `frame` against [`surface`].
fn check(frame: &Nv12Frame) {
    let (width, height, stride) = (
        frame.width() as usize,
        frame.height() as usize,
        frame.stride(),
    );
    assert_eq!(stride, (width + 1) & !1, "the stride is the even width");
    assert_eq!(frame.y().len(), stride * height);
    assert_eq!(frame.uv().len(), stride * height.div_ceil(2));
    for y in 0..height {
        for x in 0..width {
            assert_eq!(frame.y()[y * stride + x], (x + 3 * y) as u8, "Y at {x},{y}");
        }
        if width % 2 == 1 {
            // The padding byte of an odd width repeats the last sample.
            assert_eq!(
                frame.y()[y * stride + width],
                frame.y()[y * stride + width - 1]
            );
        }
    }
    for y in 0..height.div_ceil(2) {
        for pair in 0..width.div_ceil(2) {
            let at = y * stride + 2 * pair;
            assert_eq!(frame.uv()[at], (100 + pair + y) as u8, "U at {pair},{y}");
            assert_eq!(
                frame.uv()[at + 1],
                (200 + pair + y) as u8,
                "V at {pair},{y}"
            );
        }
    }
}

#[test]
fn a_1080p_picture_leaves_the_coded_rows_and_the_stride_behind() {
    let pool = Nv12Pool::new(2);
    // 1920 visible of a 2048-byte stride, 1080 visible of 1088 coded rows.
    let (data, uv_offset) = surface(1920, 2048, 1088);
    let frame = Nv12Frame::copy_surface(&pool, &data, 2048, uv_offset, 1920, 1080).expect("copied");
    assert_eq!((frame.width(), frame.height()), (1920, 1080));
    // Every visible sample is where it belongs, and the planes are no
    // longer than the visible rows: nothing of the padding came along.
    check(&frame);
}

#[test]
fn odd_sizes_are_copied_whole() {
    let pool = Nv12Pool::new(1);
    for (width, height, stride) in [(1, 1, 64), (3, 5, 4), (17, 9, 32), (641, 361, 704)] {
        let (data, uv_offset) = surface(width, stride, height + 7);
        let frame = Nv12Frame::copy_surface(&pool, &data, stride, uv_offset, width, height)
            .unwrap_or_else(|error| panic!("{width}x{height}: {error}"));
        check(&frame);
    }
}

#[test]
fn copy_rows_reads_rows_where_the_decoder_has_them() {
    // NVDEC's pinned buffer and AMF's host surface hand rows out one by
    // one; here they come from two separate planes of different strides.
    let pool = Nv12Pool::new(1);
    let (luma, _) = surface(6, 9, 4);
    let (chroma_surface, uv_offset) = surface(6, 12, 4);
    let chroma = &chroma_surface[uv_offset..];
    let frame = Nv12Frame::copy_rows(
        &pool,
        6,
        4,
        |row| luma.get(row as usize * 9..),
        |row| chroma.get(row as usize * 12..),
    )
    .expect("copied");
    check(&frame);
}

#[test]
fn missing_or_short_planes_are_refused() {
    let pool = Nv12Pool::new(1);
    let (data, uv_offset) = surface(64, 64, 48);
    // A stride shorter than a row.
    assert_eq!(
        Nv12Frame::copy_surface(&pool, &data, 32, uv_offset, 64, 48).unwrap_err(),
        FrameError::PlaneTooShort { plane: "Y" }
    );
    // The chroma plane would start inside the visible luma.
    assert_eq!(
        Nv12Frame::copy_surface(&pool, &data, 64, 64 * 40, 64, 48).unwrap_err(),
        FrameError::PlaneTooShort { plane: "Y" }
    );
    // The chroma plane is cut short.
    let cut = &data[..uv_offset + 64 * 10];
    assert_eq!(
        Nv12Frame::copy_surface(&pool, cut, 64, uv_offset, 64, 48).unwrap_err(),
        FrameError::PlaneTooShort { plane: "UV" }
    );
    // A luma row is missing.
    assert_eq!(
        Nv12Frame::copy_rows(
            &pool,
            64,
            48,
            |row| (row < 47).then_some(&data[..64]),
            |_| Some(&data[..64])
        )
        .unwrap_err(),
        FrameError::PlaneTooShort { plane: "Y" }
    );
    // A size outside the crate's bounds.
    assert!(matches!(
        Nv12Frame::copy_rows(&pool, 0, 48, |_| None, |_| None),
        Err(FrameError::Size { .. })
    ));
    // A refused copy hands its buffer back.
    assert_eq!(pool.outstanding(), 0);
}

#[test]
fn the_pool_is_bounded_and_says_when_it_runs_out() {
    let pool = Nv12Pool::new(3);
    let (data, uv_offset) = surface(32, 32, 16);
    let copy = || Nv12Frame::copy_surface(&pool, &data, 32, uv_offset, 32, 16);
    let held: Vec<Nv12Frame> = (0..3).map(|_| copy().expect("a buffer")).collect();
    assert_eq!(pool.outstanding(), 3);
    assert_eq!(copy().unwrap_err(), FrameError::PoolExhausted);
    assert_eq!(pool.exhausted(), 1);

    // A clone shares its buffer: the buffer is out until the last goes.
    let clone = held[0].clone();
    drop(held);
    assert_eq!(pool.outstanding(), 1);
    drop(clone);
    assert_eq!(pool.outstanding(), 0);
    assert!(copy().is_ok());
}

#[test]
fn the_pool_capacity_has_a_floor_and_a_ceiling() {
    assert_eq!(Nv12Pool::new(0).capacity(), 1);
    assert_eq!(Nv12Pool::new(usize::MAX).capacity(), NV12_POOL_BUFFERS);
}

#[test]
fn a_steady_stream_allocates_nothing_after_its_first_pictures() {
    let pool = Nv12Pool::new(NV12_POOL_BUFFERS);
    let (data, uv_offset) = surface(320, 384, 248);
    // Like the decode thread and the window: up to two pictures alive.
    let mut alive = std::collections::VecDeque::new();
    for _ in 0..100 {
        alive.push_back(
            Nv12Frame::copy_surface(&pool, &data, 384, uv_offset, 320, 240).expect("a buffer"),
        );
        if alive.len() > 2 {
            alive.pop_front();
        }
    }
    assert_eq!(pool.allocations(), 3, "one per picture alive at once");
    assert_eq!(pool.exhausted(), 0);

    // A larger picture grows a buffer once; a smaller one fits.
    alive.clear();
    let (large, large_uv) = surface(640, 640, 480);
    for _ in 0..10 {
        drop(Nv12Frame::copy_surface(&pool, &large, 640, large_uv, 640, 480).expect("a buffer"));
        drop(Nv12Frame::copy_surface(&pool, &data, 384, uv_offset, 320, 240).expect("a buffer"));
    }
    assert_eq!(pool.allocations(), 4);
}

#[test]
fn an_nv12_picture_converts_to_i420() {
    let pool = Nv12Pool::new(1);
    let (data, uv_offset) = surface(5, 8, 3);
    let frame = Nv12Frame::copy_surface(&pool, &data, 8, uv_offset, 5, 3).expect("copied");
    let i420 = frame.to_i420().expect("converts");
    assert_eq!((i420.width(), i420.height()), (5, 3));
    assert_eq!((i420.chroma_width(), i420.chroma_height()), (3, 2));
    for y in 0..3_usize {
        assert_eq!(
            &i420.y()[y * 5..y * 5 + 5],
            (0..5).map(|x| (x + 3 * y) as u8).collect::<Vec<_>>()
        );
    }
    for y in 0..2_usize {
        let row = |base: usize| (0..3).map(|x| (base + x + y) as u8).collect::<Vec<_>>();
        assert_eq!(&i420.u()[y * 3..y * 3 + 3], row(100));
        assert_eq!(&i420.v()[y * 3..y * 3 + 3], row(200));
    }
}

#[test]
fn an_nv12_frame_is_a_picture_in_memory() {
    let pool = Nv12Pool::new(1);
    let (data, uv_offset) = surface(4, 4, 2);
    let frame = Nv12Frame::copy_surface(&pool, &data, 4, uv_offset, 4, 2).expect("copied");
    let picture = GpuFrame::from_nv12(frame, 7);
    assert_eq!(
        (picture.width, picture.height, picture.timestamp),
        (4, 2, 7)
    );
    assert_eq!(picture.surface.kind(), SurfaceKind::Nv12);
    assert!(SurfaceKind::Nv12.in_memory() && SurfaceKind::I420.in_memory());
    assert!(picture.as_nv12().is_some() && picture.as_i420().is_none());
    assert!(matches!(picture.surface, Surface::Nv12(_)));
}

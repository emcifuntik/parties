//! The still picture of a stream ([`parties_video::still`]): what comes
//! out for the sizes a screen and a camera have, that the file is the
//! picture, and that the byte limit holds whatever is on the screen.
//! Nothing here touches a GPU, a clock or a thread.
//!
//! The last test is a measurement, run by hand: what stills of real
//! pictures weigh, and what one costs.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use parties_encdec::{
    D3d11Texture, GpuFrame, I420Frame, NativeHandle, Nv12Frame, Nv12Pool, PixelFormat, Surface,
    SurfaceLayout,
};
use parties_proto::limits::{
    MAX_TRACK_PREVIEW_HEIGHT, MAX_TRACK_PREVIEW_LEN, MAX_TRACK_PREVIEW_WIDTH,
};
use parties_video::preview::bt709_limited;
use parties_video::source::synthetic::render_detailed;
use parties_video::still::{
    self, MAX_STILL_STEPS, RgbPicture, Still, StillBounds, StillError, still_png, still_size,
};

const BOUNDS: StillBounds = StillBounds::TRACK_PREVIEW;

/// A PNG as pixels: the size, and RGB.
fn decode(png: &[u8]) -> RgbPicture {
    try_decode(png).expect("a PNG")
}

/// A PNG as pixels; `None` for bytes that are no PNG.
fn try_decode(png: &[u8]) -> Option<RgbPicture> {
    let mut decoder = png::Decoder::new(Cursor::new(png));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut data = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut data).ok()?;
    data.truncate(info.buffer_size());
    let samples = info.color_type.samples();
    let rgb: Vec<u8> = match samples {
        1 | 2 => data
            .chunks_exact(samples)
            .flat_map(|pixel| [pixel[0]; 3])
            .collect(),
        _ => data
            .chunks_exact(samples)
            .flat_map(|pixel| [pixel[0], pixel[1], pixel[2]])
            .collect(),
    };
    RgbPicture::new(info.width, info.height, rgb)
}

/// A frame in memory of one colour a quarter: red, green, blue and white,
/// clockwise from the top left.
fn quarters(width: u32, height: u32) -> I420Frame {
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let colour =
        |x: usize, y: usize, width: usize, height: usize| match (x * 2 < width, y * 2 < height) {
            (true, true) => bt709_limited(255, 0, 0),
            (false, true) => bt709_limited(0, 255, 0),
            (false, false) => bt709_limited(0, 0, 255),
            (true, false) => bt709_limited(255, 255, 255),
        };
    let mut y = Vec::with_capacity(w * h);
    for row in 0..h {
        y.extend((0..w).map(|col| colour(col, row, w, h).0));
    }
    let (mut u, mut v) = (Vec::with_capacity(cw * ch), Vec::with_capacity(cw * ch));
    for row in 0..ch {
        u.extend((0..cw).map(|col| colour(col, row, cw, ch).1));
        v.extend((0..cw).map(|col| colour(col, row, cw, ch).2));
    }
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a frame")
}

/// A frame whose every sample is a pseudo-random byte: nothing a PNG can
/// compress, the heaviest picture there is.
fn noise(width: u32, height: u32) -> I420Frame {
    let mut state = 0x9E37_79B9_u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state.to_le_bytes()[1]
    };
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let y: Vec<u8> = (0..w * h).map(|_| next()).collect();
    let u: Vec<u8> = (0..cw * ch).map(|_| next()).collect();
    let v: Vec<u8> = (0..cw * ch).map(|_| next()).collect();
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a frame")
}

fn frame(picture: I420Frame) -> GpuFrame {
    GpuFrame::from_i420(picture, 0)
}

/// What every still keeps: a PNG within the limits whose header and
/// pixels have the size the still states.
#[track_caller]
fn check(still: &Still) -> RgbPicture {
    assert!(
        still.png.len() <= MAX_TRACK_PREVIEW_LEN,
        "{}",
        still.png.len()
    );
    assert!(still.width <= MAX_TRACK_PREVIEW_WIDTH && still.height <= MAX_TRACK_PREVIEW_HEIGHT);
    // The server reads the header and nothing else.
    assert_eq!(
        parties_proto::preview::check(&still.png),
        Ok((still.width, still.height))
    );
    let decoded = decode(&still.png);
    assert_eq!(
        (decoded.width(), decoded.height()),
        (still.width, still.height)
    );
    decoded
}

#[test]
fn large_screens_yield_stills_within_the_limits() {
    for (source, expected) in [
        ((3840, 2160), (640, 360)),
        ((5120, 1440), (640, 180)),
        ((2560, 1440), (640, 360)),
        ((1920, 1080), (640, 360)),
        ((1080, 1920), (203, 360)),
    ] {
        assert_eq!(still_size(source.0, source.1, BOUNDS), expected);
        let picture = render_detailed(3, source.0, source.1, 0).expect("a frame");
        let still = still_png(&frame(picture), BOUNDS).expect("a still");
        assert_eq!((still.width, still.height), expected, "{source:?}");
        assert_eq!(still.steps, 0, "{source:?}: {} bytes", still.png.len());
        check(&still);
        // The same screen with fine detail all over it: within the limits
        // too, at this size or a step smaller.
        let picture = render_detailed(3, source.0, source.1, 48).expect("a frame");
        let still = still_png(&frame(picture), BOUNDS).expect("a still");
        assert!(still.width <= expected.0 && still.height <= expected.1);
        check(&still);
    }
}

#[test]
fn a_small_source_is_not_scaled_up() {
    for size in [(320, 180), (160, 120), (640, 100), (64, 64)] {
        let picture = render_detailed(1, size.0, size.1, 0).expect("a frame");
        let still = still_png(&frame(picture), BOUNDS).expect("a still");
        assert_eq!((still.width, still.height), size);
        check(&still);
    }
}

#[test]
fn the_file_is_the_picture() {
    // A 4K screen of four colours: each quarter of the still has its own.
    let still = still_png(&frame(quarters(3840, 2160)), BOUNDS).expect("a still");
    let decoded = check(&still);
    let near = |pixel: Option<(u8, u8, u8)>, want: (u8, u8, u8)| {
        let (r, g, b) = pixel.expect("inside");
        r.abs_diff(want.0) <= 3 && g.abs_diff(want.1) <= 3 && b.abs_diff(want.2) <= 3
    };
    assert!(near(decoded.pixel(100, 60), (255, 0, 0)));
    assert!(near(decoded.pixel(540, 60), (0, 255, 0)));
    assert!(near(decoded.pixel(540, 300), (0, 0, 255)));
    assert!(near(decoded.pixel(100, 300), (255, 255, 255)));
    // A flat picture is a small file.
    assert!(still.png.len() < 8 * 1024, "{}", still.png.len());
}

#[test]
fn nv12_gives_the_picture_i420_gives() {
    let picture = render_detailed(5, 1280, 720, 30).expect("a frame");
    let pool = Nv12Pool::new(1);
    let (width, height) = (picture.width(), picture.height());
    let (cw, stride) = (picture.chroma_width() as usize, width as usize);
    let interleaved: Vec<u8> = picture
        .u()
        .iter()
        .zip(picture.v())
        .flat_map(|(u, v)| [*u, *v])
        .collect();
    let nv12 = Nv12Frame::copy_rows(
        &pool,
        width,
        height,
        |row| picture.y().chunks_exact(stride).nth(row as usize),
        |row| interleaved.chunks_exact(2 * cw).nth(row as usize),
    )
    .expect("a frame");
    let from_i420 = still_png(&frame(picture.clone()), BOUNDS).expect("a still");
    let from_nv12 = still_png(&GpuFrame::from_nv12(nv12, 0), BOUNDS).expect("a still");
    assert_eq!(from_i420, from_nv12);
}

#[test]
fn a_picture_that_is_all_detail_is_made_smaller_until_it_fits() {
    // Noise at the size of the preview itself: the PNG of 640 by 360 such
    // pixels is larger than the pixels, 675 KiB.
    let heavy = noise(640, 360);
    let plain =
        still::encode_png(&still::picture_of(&frame(heavy.clone()), 640, 360).expect("rgb"))
            .expect("a PNG");
    assert!(plain.len() > MAX_TRACK_PREVIEW_LEN, "{}", plain.len());

    let still = still_png(&frame(heavy), BOUNDS).expect("a still");
    // One step does: the plain pixels of 480 by 270 are fewer bytes than
    // the limit.
    assert_eq!(still.steps, 1);
    assert_eq!((still.width, still.height), (480, 270));
    const { assert!(480 * 270 * 3 < MAX_TRACK_PREVIEW_LEN) };
    assert!((i64::from(still.width) * 9 - i64::from(still.height) * 16).abs() <= 16);
    check(&still);

    // The same from a 4K source of noise: scaling averages most of it out,
    // and whatever is left still fits.
    let still = still_png(&frame(noise(3840, 2160)), BOUNDS).expect("a still");
    check(&still);
}

#[test]
fn a_byte_limit_nothing_fits_is_an_error_and_not_a_loop() {
    let tiny = StillBounds {
        max_len: 16,
        ..BOUNDS
    };
    let result = still_png(&frame(noise(640, 360)), tiny);
    assert!(
        matches!(result, Err(StillError::TooLarge { max: 16, steps, .. }) if steps <= MAX_STILL_STEPS),
        "{result:?}"
    );
}

#[test]
fn a_frame_on_the_gpu_has_no_still() {
    let gpu = GpuFrame {
        timestamp: 0,
        width: 1920,
        height: 1080,
        surface: Surface::D3d11(D3d11Texture {
            texture: NativeHandle::new(7_u32),
            layout: SurfaceLayout::uncropped(1920, 1080, PixelFormat::Bgra8),
        }),
    };
    assert!(matches!(
        still_png(&gpu, BOUNDS),
        Err(StillError::NotInMemory(_))
    ));
}

// ---------------------------------------------------------------------------
// The measurement
// ---------------------------------------------------------------------------

/// The pictures of the repository that stand for a busy screen: the
/// screenshots of the design, and the illustrations.
fn pictures() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = Vec::new();
    for folder in [
        "docs/design/implementation-2026-11",
        "docs/design/glass-2026-11/pages",
        "docs/design/directions-2026-11",
        "images",
    ] {
        let Ok(entries) = std::fs::read_dir(root.join(folder)) else {
            continue;
        };
        found.extend(
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.extension().is_some_and(|ext| ext == "png")),
        );
    }
    found.sort();
    found
}

/// A picture as a frame in memory, at the size given.
fn as_frame(picture: &RgbPicture, width: u32, height: u32) -> I420Frame {
    let scaled = picture.scaled(width, height).expect("scales");
    let (w, h) = (width as usize, height as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let at = |x: usize, y: usize| {
        let (r, g, b) = scaled
            .pixel(x.min(w - 1) as u32, y.min(h - 1) as u32)
            .expect("inside");
        bt709_limited(r, g, b)
    };
    let mut y = Vec::with_capacity(w * h);
    for row in 0..h {
        y.extend((0..w).map(|col| at(col, row).0));
    }
    let (mut u, mut v) = (Vec::with_capacity(cw * ch), Vec::with_capacity(cw * ch));
    for row in 0..ch {
        u.extend((0..cw).map(|col| at(2 * col, 2 * row).1));
        v.extend((0..cw).map(|col| at(2 * col, 2 * row).2));
    }
    I420Frame::from_planes(width, height, &y, w, &u, &v, cw).expect("a frame")
}

fn median(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() / 2]
}

#[test]
#[ignore = "a measurement, run by hand in a release build: prints what stills weigh and cost"]
fn what_a_still_weighs_and_costs() {
    // What a 640-wide PNG of a real picture weighs.
    let mut sizes = Vec::new();
    let mut heaviest: Option<(usize, String, RgbPicture)> = None;
    for path in pictures() {
        // Some pictures of the repository are JPEGs under another name.
        let Some(picture) = std::fs::read(&path)
            .ok()
            .and_then(|bytes| try_decode(&bytes))
        else {
            continue;
        };
        let (width, height) = still_size(picture.width(), picture.height(), BOUNDS);
        let scaled = picture.scaled(width, height).expect("scales");
        let png = still::encode_png(&scaled).expect("a PNG");
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("?");
        println!(
            "{:>7} bytes  {width}x{height}  from {}x{}  {name}",
            png.len(),
            picture.width(),
            picture.height()
        );
        sizes.push(png.len());
        if heaviest.as_ref().is_none_or(|(len, ..)| png.len() > *len) {
            heaviest = Some((png.len(), name.to_owned(), picture));
        }
    }
    sizes.sort_unstable();
    if let (Some(least), Some(most)) = (sizes.first(), sizes.last()) {
        println!(
            "{} pictures: least {least}, median {}, most {most} bytes; {} over {MAX_TRACK_PREVIEW_LEN}",
            sizes.len(),
            sizes[sizes.len() / 2],
            sizes
                .iter()
                .filter(|len| **len > MAX_TRACK_PREVIEW_LEN)
                .count()
        );
    }

    // What one still of a 3840 by 2160 frame costs: the synthetic screen
    // with detail, and the heaviest real picture as a 4K frame.
    let mut frames = vec![(
        "synthetic, detailed".to_owned(),
        render_detailed(3, 3840, 2160, 48).expect("a frame"),
    )];
    if let Some((_, name, picture)) = heaviest {
        frames.push((name, as_frame(&picture, 3840, 2160)));
    }
    for (name, picture) in frames {
        let frame = frame(picture);
        let (mut scale, mut encode, mut whole) = (Vec::new(), Vec::new(), Vec::new());
        let mut copy = Vec::new();
        let (mut len, mut steps) = (0, 0);
        for _ in 0..5 {
            // What the capture thread pays: one copy of the picture.
            let started = Instant::now();
            let copied = std::hint::black_box(frame.clone());
            copy.push(started.elapsed());
            drop(copied);
            let started = Instant::now();
            let rgb = still::picture_of(&frame, 640, 360).expect("rgb");
            let scaled = started.elapsed();
            let png = still::encode_png(&rgb).expect("a PNG");
            encode.push(started.elapsed() - scaled);
            scale.push(scaled);
            let started = Instant::now();
            let still = still_png(&frame, BOUNDS).expect("a still");
            whole.push(started.elapsed());
            len = png.len();
            steps = still.steps;
        }
        println!(
            "3840x2160 {name}: copy {:?}, scale {:?}, encode {:?}, whole {:?} (medians of five), \
             {len} bytes at 640x360, {steps} steps",
            median(copy),
            median(scale),
            median(encode),
            median(whole)
        );
    }
}

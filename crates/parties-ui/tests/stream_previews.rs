//! Headless tests of the still of a stream: the preview picture its owner
//! sends for those who do not watch fills the tile of the stream, and what
//! does not fit the shape of the tile is cut off, never squeezed.
//!
//! No window opens and nothing is rendered: the tree is built and laid
//! out, and what the toolkit would paint is read from it. The rule the
//! tiles are held to is `parties_ui::model::cover`.

mod common;

use std::time::Duration;

use common::Harness;
use lurq::images::{StreamingImage, wait_for_decoded_images};
use lurq::layout::quad::QuadContent;
use parties_ui::fixtures::{self, Pictures};
use parties_ui::model::{Picture, PicturePart, RoomStream, StreamSource, UserId, cover};
use parties_ui::view_model::StreamSurface;

/// A box: x, y, width, height.
type Bounds = (f32, f32, f32, f32);

/// The toolkit decodes a picture on a thread of its own; a test waits for
/// it, and far longer than it takes.
const DECODED: Duration = Duration::from_secs(20);

/// Lays the window out once the pictures it shows were decoded, and once
/// more for what their coming changed (a still from before taken away).
fn settle(shell: &mut Harness) {
    shell.pass();
    assert!(wait_for_decoded_images(DECODED), "pictures are decoded");
    shell.pass();
    shell.pass();
}

/// The pictures painted inside `frame`: where each is painted, and the
/// part of the picture that is painted there, as the corners of that part
/// in fractions of the picture.
fn painted_in(shell: &Harness, frame: Bounds) -> Vec<(Bounds, [f32; 2], [f32; 2])> {
    shell
        .tree
        .painted_quads()
        .into_iter()
        .filter_map(|quad| match quad.content {
            QuadContent::Image { uv_min, uv_max, .. } => {
                Some(((quad.x, quad.y, quad.width, quad.height), uv_min, uv_max))
            }
            _ => None,
        })
        .filter(|((x, y, ..), ..)| {
            *x >= frame.0 - 0.5
                && *x < frame.0 + frame.2
                && *y >= frame.1 - 0.5
                && *y < frame.1 + frame.3
        })
        .collect()
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.001
}

/// Asserts that the tile whose picture box is `id` paints a still of
/// `size`, and nothing else, by the rule: over the whole box, the part
/// [`cover`] names. Returns that part.
fn assert_covered(shell: &mut Harness, id: &str, size: (u32, u32)) -> PicturePart {
    let frame = shell.bounds(id);
    let painted = painted_in(shell, frame);
    assert_eq!(painted.len(), 1, "{id}: one still: {painted:?}");
    assert_paints(id, frame, painted[0], size)
}

/// Asserts that `painted` is a still of `size` painted by the rule over
/// the whole of `frame`, the picture box `id`. Returns the part painted.
fn assert_paints(
    id: &str,
    frame: Bounds,
    painted: (Bounds, [f32; 2], [f32; 2]),
    size: (u32, u32),
) -> PicturePart {
    paints(frame, painted, size).unwrap_or_else(|fault| panic!("{id}: {fault}"))
}

/// The part of a still of `size` that `painted` shows, when it is painted
/// by the rule over the whole of `frame`; what is wrong with it otherwise.
fn paints(
    frame: Bounds,
    painted: (Bounds, [f32; 2], [f32; 2]),
    size: (u32, u32),
) -> Result<PicturePart, String> {
    let (shown, uv_min, uv_max) = painted;
    // Over the whole box: nothing of the tile's fill shows around it.
    for (found, wanted) in [
        (shown.0, frame.0),
        (shown.1, frame.1),
        (shown.2, frame.2),
        (shown.3, frame.3),
    ] {
        if (found - wanted).abs() >= 0.6 {
            return Err(format!("painted {shown:?} in a box of {frame:?}"));
        }
    }
    let size = (size.0 as f32, size.1 as f32);
    let part = cover(size, (shown.2, shown.3));
    let (min, max) = part.corners(size);
    if !(near(uv_min[0], min[0])
        && near(uv_min[1], min[1])
        && near(uv_max[0], max[0])
        && near(uv_max[1], max[1]))
    {
        return Err(format!(
            "painted from {uv_min:?} to {uv_max:?}, the rule gives {min:?} to {max:?}"
        ));
    }
    // The part has the proportions of the box, so nothing is stretched:
    // the picture is scaled the same across and down.
    let (across, down) = (shown.2 / part.width, shown.3 / part.height);
    if (across / down - 1.0).abs() >= 0.001 {
        return Err(format!("scaled {across} across and {down} down"));
    }
    Ok(part)
}

#[test]
fn the_still_of_a_stream_fills_its_tile_and_is_cut_to_its_shape() {
    // ivan's screen in 16:9, Sara's in 32:9, and the camera of IceTroll's
    // phone in 9:16: three tiles of the grid, each wider than high.
    let stills = fixtures::stream_stills();
    assert_eq!(
        stills.clone().map(|(_, size)| size),
        [(640, 360), (640, 180), (180, 320)]
    );
    let mut shell = Harness::with(fixtures::glass_stream_previews(&Pictures::none()));
    settle(&mut shell);
    for owner in [4, 3, 2] {
        let frame = shell.bounds(&format!("stage-stream-{owner}-picture"));
        assert!(frame.2 > frame.3 * 1.5, "a wide tile: {frame:?}");
    }

    // A picture in the shape of the tile, or near it, is drawn whole or
    // loses a sliver.
    let part = assert_covered(&mut shell, "stage-stream-4-picture", (640, 360));
    assert!(part.width > 630.0 && part.height > 350.0, "{part:?}");
    // The widescreen one is as high as it is and has lost its sides: half
    // of its width is all that fits.
    let part = assert_covered(&mut shell, "stage-stream-3-picture", (640, 180));
    assert_eq!((part.y, part.height), (0.0, 180.0));
    assert!(part.width < 330.0 && part.x > 150.0, "{part:?}");
    assert!(near(part.x * 2.0 + part.width, 640.0), "from the middle");
    // The upright one is as wide as it is and has lost its top and bottom.
    let part = assert_covered(&mut shell, "stage-stream-2-picture", (180, 320));
    assert_eq!((part.x, part.width), (0.0, 180.0));
    assert!(part.height < 110.0 && part.y > 100.0, "{part:?}");
    assert!(near(part.y * 2.0 + part.height, 320.0), "from the middle");

    // Another window, other tiles: the rule is the same.
    shell.tree.resize(1100, 700);
    settle(&mut shell);
    for (owner, size) in [(4, (640, 360)), (3, (640, 180)), (2, (180, 320))] {
        assert_covered(&mut shell, &format!("stage-stream-{owner}-picture"), size);
    }
}

#[test]
fn a_tile_higher_than_wide_cuts_a_still_to_its_own_shape() {
    // One stream in the room: a single tile, and a narrow, high window
    // makes it taller than wide. Each still in turn is its picture.
    for (picture, size) in fixtures::stream_stills() {
        let mut state = fixtures::glass_room(&Pictures::none());
        state.voice_rooms[0].streams[0].preview = Some(picture);
        let mut shell = Harness::with(state);
        shell.tree.resize(1100, 1300);
        settle(&mut shell);
        let frame = shell.bounds("stage-stream-4-picture");
        assert!(frame.3 > frame.2 * 1.5, "a tall tile: {frame:?}");
        let part = assert_covered(&mut shell, "stage-stream-4-picture", size);
        if size.0 > size.1 {
            // A picture wider than high in a tile higher than wide: all of
            // its height shows, and most of its width is cut off.
            assert_eq!((part.y, part.height), (0.0, size.1 as f32), "{size:?}");
            assert!(part.width < size.0 as f32 / 2.0, "{size:?}: {part:?}");
            assert!(part.x > 0.0, "{size:?}: {part:?}");
        } else {
            // The upright picture is near the shape of the tile: one of
            // its sides shows whole, and little of the other is cut off.
            assert!(
                part.width == size.0 as f32 || part.height == size.1 as f32,
                "{size:?}: {part:?}"
            );
            assert!(
                part.width * part.height > 0.8 * (size.0 * size.1) as f32,
                "{size:?}: {part:?}"
            );
        }
    }
}

#[test]
fn a_tile_shows_its_fill_until_a_still_arrives_and_then_each_new_one() {
    // ivan (4) shares a screen into the room; no preview of it arrived.
    let mut shell = Harness::room();
    settle(&mut shell);
    let frame = shell.bounds("stage-stream-4-picture");
    assert!(!shell.exists("stream-still-4-screen"));
    assert!(painted_in(&shell, frame).is_empty(), "no picture yet");

    // The first one arrives: the tile shows it, in the place it had.
    let [(screen, _), (wide, _), _] = fixtures::stream_stills();
    let with = |preview| {
        let mut state = fixtures::glass_room(&Pictures::none());
        state.voice_rooms[0].streams[0].preview = Some(preview);
        state
    };
    shell.model.apply(with(screen));
    settle(&mut shell);
    assert!(shell.exists("stream-still-4-screen"));
    assert_eq!(shell.bounds("stage-stream-4-picture"), frame);
    let first = assert_covered(&mut shell, "stage-stream-4-picture", (640, 360));

    // A minute later the next one, of another shape: the tile shows the
    // new picture, cut by the same rule.
    shell.model.apply(with(wide));
    settle(&mut shell);
    assert_eq!(shell.bounds("stage-stream-4-picture"), frame);
    let second = assert_covered(&mut shell, "stage-stream-4-picture", (640, 180));
    assert_ne!(first, second);

    // The stream ended: its tile is gone, and its still with it.
    let mut state = fixtures::glass_room(&Pictures::none());
    state.voice_rooms[0].streams.clear();
    shell.model.apply(state);
    settle(&mut shell);
    assert!(!shell.exists("stage-stream-4-picture"));
    assert!(!shell.exists("stream-still-4-screen"));
}

/// A PNG of `width` by `height` in one colour that no other picture of
/// these tests has: the toolkit has decoded nothing like it, in this
/// process or in a test that runs beside this one.
fn fresh(width: u32, height: u32, shade: u8) -> Picture {
    let picture = image::RgbImage::from_pixel(width, height, image::Rgb([shade, 40, 90]));
    let mut bytes = Vec::new();
    image::DynamicImage::ImageRgb8(picture)
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("a PNG");
    Picture::from_bytes(bytes)
}

#[test]
fn a_tile_keeps_the_still_from_before_until_the_new_one_is_decoded() {
    // The toolkit decodes a picture on a thread of its own, and until
    // then draws nothing of it. A tile whose still changes once a minute
    // would go empty each time; it shows the one from before meanwhile.
    let with = |preview: &Picture, before: Option<&Picture>| {
        let mut state = fixtures::glass_room(&Pictures::none());
        let stream = &mut state.voice_rooms[0].streams[0];
        stream.preview = Some(preview.clone());
        stream.preview_before = before.cloned();
        state
    };
    /// The sizes of the stills of this test, in the order they arrive.
    const SIZES: [(u32, u32); 3] = [(320, 180), (640, 180), (180, 320)];
    let stills = [
        fresh(320, 180, 11),
        fresh(640, 180, 12),
        fresh(180, 320, 13),
    ];

    // The first still of a stream has none before it: until it is
    // decoded the tile shows its fill, as it did before any still.
    let mut shell = Harness::with(with(&stills[0], None));
    let frame = shell.bounds("stage-stream-4-picture");
    settle(&mut shell);
    assert_covered(&mut shell, "stage-stream-4-picture", SIZES[0]);

    for next in 1..stills.len() {
        // The next still arrives. One pass, without waiting for anything:
        // the tile is never empty. It shows the one from before, all over
        // itself and cut by the rule, until the new one is decoded, which
        // the toolkit may finish within that pass; then the new one over
        // it, or alone.
        shell
            .model
            .apply(with(&stills[next], Some(&stills[next - 1])));
        shell.pass();
        assert_eq!(shell.bounds("stage-stream-4-picture"), frame);
        let painted = painted_in(&shell, frame);
        match painted[..] {
            [only] => assert!(
                paints(frame, only, SIZES[next - 1]).is_ok()
                    || paints(frame, only, SIZES[next]).is_ok(),
                "one of the two stills: {painted:?}"
            ),
            [before, new] => {
                assert_paints("stage-stream-4-picture", frame, before, SIZES[next - 1]);
                assert_paints("stage-stream-4-picture", frame, new, SIZES[next]);
            }
            _ => panic!("the one from before, and the new one once decoded: {painted:?}"),
        }
        // Decoded, the new one is what the tile shows, alone.
        settle(&mut shell);
        assert_covered(&mut shell, "stage-stream-4-picture", SIZES[next]);
    }
}

#[test]
fn a_live_picture_takes_the_place_of_the_still_and_is_shown_whole() {
    // The user's own stream, or one that is watched, has a surface: its
    // tile draws that, whole, and not the still.
    let mut shell = Harness::with(fixtures::glass_stream_previews(&Pictures::none()));
    settle(&mut shell);
    assert!(shell.exists("stream-still-3-screen"));
    let frame = shell.bounds("stage-stream-3-picture");

    let image = StreamingImage::new_nv12(vec![128; 640 * 180 * 3 / 2], 640, 180);
    shell.model.set_stream_surfaces(vec![StreamSurface {
        owner: UserId(3),
        source: StreamSource::Screen,
        image: image.image_data(),
    }]);
    settle(&mut shell);
    assert!(!shell.exists("stream-still-3-screen"));
    assert!(shell.exists("stream-live-3-screen"));
    assert!(painted_in(&shell, frame).is_empty(), "no still under it");
    let live: Vec<_> = shell
        .tree
        .painted_quads()
        .into_iter()
        .filter_map(|quad| match quad.content {
            QuadContent::Video { uv_min, uv_max, .. } => Some((quad.width, uv_min, uv_max)),
            _ => None,
        })
        .collect();
    assert_eq!(live.len(), 1, "{live:?}");
    // All of the wide picture, as wide as the tile.
    assert_eq!((live[0].1, live[0].2), ([0.0, 0.0], [1.0, 1.0]));
    assert!((live[0].0 - frame.2).abs() < 0.6, "{live:?} in {frame:?}");
    // The stills of the other tiles stay.
    assert!(shell.exists("stream-still-4-screen"));
    assert!(shell.exists("stream-still-2-camera"));
}

#[test]
fn the_fixture_room_names_three_streams_of_others() {
    let state = fixtures::glass_stream_previews(&Pictures::none());
    let streams: Vec<&RoomStream> = state.voice_rooms[0].streams.iter().collect();
    assert_eq!(
        streams
            .iter()
            .map(|stream| (stream.owner.0, stream.source, stream.preview.is_some()))
            .collect::<Vec<_>>(),
        [
            (4, StreamSource::Screen, true),
            (3, StreamSource::Screen, true),
            (2, StreamSource::Camera, true),
        ]
    );
    assert!(streams.iter().all(|stream| stream.owner != state.me.user));
}

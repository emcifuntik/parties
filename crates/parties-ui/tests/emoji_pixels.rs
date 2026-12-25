//! The emoji of the window have all of their pixels.
//!
//! On Windows they come from Segoe UI Emoji, where an emoji is a pile of
//! coloured outlines. The picture they are put together in used to begin a
//! row above their lowest pixels, so every emoji whose lower edge is not on
//! a whole pixel looked cut (`vendor/swash`).

#![cfg(windows)]

use std::collections::HashSet;

use swash::{
    FontRef,
    scale::{Render, ScaleContext, Source},
    zeno::{Format, Mask, Origin, Vector},
};

/// The sizes the interface draws emoji at: a caption, a message, a tab and
/// a cell of the picker (`theme::typography`).
const SIZES: [f32; 4] = [12.0, 14.0, 15.0, 17.0];
/// The scales of a monitor.
const SCALES: [f32; 4] = [1.0, 1.25, 1.5, 2.0];
/// The toolkit draws a glyph at quarters of a pixel across.
const OFFSETS: [f32; 4] = [0.0, 0.25, 0.5, 0.75];
/// Every how many emoji of the picker one is looked at.
const STEP: usize = 9;
/// Less than this of a pixel covered shows nothing.
const FAINT: u8 = 8;

/// The pixels of the window, right and up from where the glyph stands.
type Pixels = HashSet<(i32, i32)>;

fn font() -> Vec<u8> {
    let windows = std::env::var_os("SystemRoot").expect("Windows names its folder");
    let path = std::path::Path::new(&windows).join("Fonts/seguiemj.ttf");
    std::fs::read(path).expect("Windows has its emoji")
}

/// The pixels the outlines of a glyph cover, each outline drawn by itself.
fn covered(
    context: &mut ScaleContext,
    font: FontRef<'_>,
    (glyph, size, offset): (u16, f32, Vector),
) -> Option<Pixels> {
    let mut scaler = context.builder(font).size(size).build();
    let outline = scaler.scale_color_outline(glyph)?;
    let mut pixels = Pixels::new();
    for layer in (0..outline.len()).filter_map(|index| outline.get(index)) {
        let (mask, place) = Mask::new(layer.path())
            .origin(Origin::BottomLeft)
            .format(Format::Alpha)
            .offset(offset)
            .render_offset(offset)
            // The upper edge is told only of a mask whose size was asked for.
            .inspect(|_, _, _| {})
            .render();
        let marked = mask
            .iter()
            .enumerate()
            .filter(|(_, alpha)| **alpha >= FAINT);
        pixels.extend(marked.map(|(at, _)| {
            let at = at as i32;
            let width = place.width as i32;
            (place.left + at % width, place.top - at / width)
        }));
    }
    Some(pixels)
}

/// The pixels of the picture the toolkit gets.
fn drawn(
    context: &mut ScaleContext,
    font: FontRef<'_>,
    (glyph, size, offset): (u16, f32, Vector),
) -> Pixels {
    let mut scaler = context.builder(font).size(size).build();
    let image = Render::new(&[Source::ColorOutline(0)])
        .format(Format::Alpha)
        .offset(offset)
        .render(&mut scaler, glyph)
        .expect("an emoji of outlines");
    let width = image.placement.width as i32;
    let shown = image.data.chunks_exact(4).enumerate();
    shown
        .filter(|(_, pixel)| pixel[3] > 0)
        .map(|(at, _)| {
            let at = at as i32;
            (
                image.placement.left + at % width,
                image.placement.top - at / width,
            )
        })
        .collect()
}

#[test]
fn no_emoji_is_cut() {
    let data = font();
    let font = FontRef::from_index(&data, 0).expect("a font");
    let mut context = ScaleContext::new();
    let mut looked_at = 0;
    let mut cut = Vec::new();
    for emoji in emojis::iter().step_by(STEP) {
        let mut letters = emoji.as_str().chars();
        // One of several code points is one glyph only once it is shaped.
        let (Some(letter), None) = (letters.next(), letters.next()) else {
            continue;
        };
        let glyph = font.charmap().map(letter);
        for size in SIZES
            .iter()
            .flat_map(|size| SCALES.map(|scale| size * scale))
        {
            for offset in OFFSETS.map(|across| Vector::new(across, 0.0)) {
                let one = (glyph, size, offset);
                let Some(covered) = covered(&mut context, font, one) else {
                    continue;
                };
                looked_at += 1;
                let missing = covered.difference(&drawn(&mut context, font, one)).count();
                if missing > 0 {
                    cut.push(format!(
                        "{letter} at {size}, {}: {missing} pixels",
                        offset.x
                    ));
                }
            }
        }
    }
    assert!(looked_at > 1000, "the font has emoji: {looked_at}");
    let some = &cut[..cut.len().min(5)];
    assert!(
        cut.is_empty(),
        "{} of {looked_at} are cut: {some:?}",
        cut.len()
    );
}

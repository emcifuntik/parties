//! The few characters a contact sheet labels its cells with, as pictures
//! of five by seven dots.
//!
//! A sheet is made off the window's thread, without the toolkit and its
//! fonts; a label is a number and a time ("#12 +183ms"), so a dozen glyphs
//! are the whole alphabet.

/// How many pixels a dot of a glyph takes, each way.
const SCALE: u32 = 2;
/// The dots of a glyph across and down.
const COLUMNS: u32 = 5;
const ROWS: u32 = 7;
/// The pixels from one glyph to the next.
const ADVANCE: u32 = (COLUMNS + 1) * SCALE;

/// The rows of a glyph, top first; in each row the highest of the five low
/// bits is the leftmost dot.
const fn glyph(character: char) -> [u8; ROWS as usize] {
    match character {
        '0' => [0x0e, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0e],
        '1' => [0x04, 0x0c, 0x04, 0x04, 0x04, 0x04, 0x0e],
        '2' => [0x0e, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1f],
        '3' => [0x1f, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0e],
        '4' => [0x02, 0x06, 0x0a, 0x12, 0x1f, 0x02, 0x02],
        '5' => [0x1f, 0x10, 0x1e, 0x01, 0x01, 0x11, 0x0e],
        '6' => [0x06, 0x08, 0x10, 0x1e, 0x11, 0x11, 0x0e],
        '7' => [0x1f, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0e, 0x11, 0x11, 0x0e, 0x11, 0x11, 0x0e],
        '9' => [0x0e, 0x11, 0x11, 0x0f, 0x01, 0x02, 0x0c],
        '#' => [0x0a, 0x0a, 0x1f, 0x0a, 0x1f, 0x0a, 0x0a],
        '+' => [0x00, 0x04, 0x04, 0x1f, 0x04, 0x04, 0x00],
        '-' => [0x00, 0x00, 0x00, 0x1f, 0x00, 0x00, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x0c, 0x0c],
        'm' => [0x00, 0x00, 0x1a, 0x15, 0x15, 0x15, 0x15],
        's' => [0x00, 0x00, 0x0f, 0x10, 0x0e, 0x01, 0x1e],
        ' ' => [0x00; ROWS as usize],
        // What the alphabet does not have: a box, so that it is seen.
        _ => [0x1f, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1f],
    }
}

/// Draws `text` into `target` (tight RGBA8 rows, `target_width` across)
/// with its top left corner at `left`, `top`, in `colour`, as many whole
/// glyphs as fit into `max_width` pixels. Nothing is drawn outside the
/// picture.
pub fn draw(
    target: &mut [u8],
    target_width: u32,
    left: u32,
    top: u32,
    text: &str,
    colour: [u8; 4],
    max_width: u32,
) {
    let fits = (max_width / ADVANCE).max(1) as usize;
    for (index, character) in text.chars().take(fits).enumerate() {
        let origin = left + index as u32 * ADVANCE;
        for (row, bits) in glyph(character).into_iter().enumerate() {
            for column in 0..COLUMNS {
                if bits & (1 << (COLUMNS - 1 - column)) == 0 {
                    continue;
                }
                for dy in 0..SCALE {
                    for dx in 0..SCALE {
                        let x = origin + column * SCALE + dx;
                        let y = top + row as u32 * SCALE + dy;
                        if x >= target_width {
                            continue;
                        }
                        let at = (y as usize * target_width as usize + x as usize) * 4;
                        if let Some(pixel) = target.get_mut(at..at + 4) {
                            pixel.copy_from_slice(&colour);
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_is_drawn_inside_the_picture_and_its_width() {
        let (width, height) = (40_u32, 20_u32);
        let mut picture = vec![0_u8; (width * height * 4) as usize];
        draw(&mut picture, width, 2, 2, "#1 +5ms", [9, 9, 9, 255], 24);
        let lit: Vec<(u32, u32)> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .filter(|(x, y)| picture[((y * width + x) * 4) as usize] == 9)
            .collect();
        assert!(!lit.is_empty());
        // Two glyphs fit into 24 pixels: nothing right of them, nothing
        // above or below the seven rows.
        assert!(lit.iter().all(|(x, _)| (2..2 + 2 * ADVANCE).contains(x)));
        assert!(lit.iter().all(|(_, y)| (2..2 + ROWS * SCALE).contains(y)));
        // Past the edges nothing is written and nothing panics.
        draw(&mut picture, width, 36, 16, "88", [1, 1, 1, 255], 400);
        draw(&mut picture, width, 4000, 4000, "8", [1, 1, 1, 255], 400);
    }
}

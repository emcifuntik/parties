//! The full picture of an attachment as the examples draw one: no party sends
//! them any.

use lurq::images::ImageData;
use parties_ui::view_model::FullPixels;

/// A drawing of so many pixels in the place of the picture `attachment`, with
/// its smaller copies.
pub fn full(attachment: u64, (width, height): (u32, u32)) -> Option<FullPixels> {
    let mut sizes = Vec::new();
    let (mut across, mut down) = (width, height);
    while sizes.is_empty() || across.max(down) >= 256 {
        sizes.push(drawing((width, height), (across, down)));
        (across, down) = ((across / 2).max(1), (down / 2).max(1));
    }
    FullPixels::new(attachment, sizes)
}

/// A picture with an edge all around, a cross through its corners and a
/// field of lines one pixel wide, `size` of it drawn at `drawn`: what is cut,
/// stretched or blurred shows.
fn drawing(size: (u32, u32), drawn: (u32, u32)) -> ImageData {
    let mut pixels = Vec::with_capacity(drawn.0 as usize * drawn.1 as usize * 4);
    for y in 0..drawn.1 {
        for x in 0..drawn.0 {
            let (right, down) = (
                x as f32 / drawn.0.max(1) as f32,
                y as f32 / drawn.1.max(1) as f32,
            );
            let edge = x < 4 || y < 4 || x + 4 >= drawn.0 || y + 4 >= drawn.1;
            let cross = (right - down).abs() < 0.003 || (right + down - 1.0).abs() < 0.003;
            let lines = size == drawn
                && (0.4..0.6).contains(&right)
                && (0.4..0.6).contains(&down)
                && x % 2 == 0;
            let color = if edge {
                [255, 196, 64, 255]
            } else if cross || lines {
                [240, 240, 244, 255]
            } else {
                [
                    (40.0 + right * 120.0) as u8,
                    (60.0 + down * 100.0) as u8,
                    130,
                    255,
                ]
            };
            pixels.extend_from_slice(&color);
        }
    }
    ImageData::from_rgba(pixels, drawn.0, drawn.1)
}

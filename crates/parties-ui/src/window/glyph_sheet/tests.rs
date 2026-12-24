use lurq::{layout::quad::ClipRect, node::color::Color};

use super::*;

/// lurq's atlas as it grows: glyphs in rows, 1024 wide, twice as high when
/// it is full.
struct Atlas {
    pixels: Vec<u8>,
    height: u32,
    next: Place,
    row_height: u32,
    packed: u64,
}

const ATLAS_WIDTH: u32 = 1024;

impl Atlas {
    fn new() -> Self {
        Self::of_height(1024)
    }

    /// An atlas that has grown to `height` before the test looks at it.
    fn of_height(height: u32) -> Self {
        Self {
            pixels: vec![0; offset((0, height), ATLAS_WIDTH)],
            height,
            next: (0, 0),
            row_height: 0,
            packed: 0,
        }
    }

    /// Packs a square glyph of one colour that no other glyph has.
    fn pack(&mut self, side: u32, colour: u32) -> GlyphCmd {
        if self.next.0 + side > ATLAS_WIDTH {
            self.next = (0, self.next.1 + self.row_height);
            self.row_height = 0;
        }
        while self.next.1 + side > self.height {
            self.height *= 2;
            self.pixels.resize(offset((0, self.height), ATLAS_WIDTH), 0);
        }
        let (x, y) = self.next;
        for row in y..y + side {
            let start = offset((x, row), ATLAS_WIDTH);
            for pixel in self.pixels[start..][..side as usize * BYTES_PER_PIXEL]
                .chunks_exact_mut(BYTES_PER_PIXEL)
            {
                pixel.copy_from_slice(&colour.to_le_bytes());
            }
        }
        self.next.0 += side;
        self.row_height = self.row_height.max(side);
        self.packed += 1;
        glyph([x, y], side)
    }

    /// What a frame of `glyphs` is drawn from.
    fn frame(&self, glyphs: &[GlyphCmd]) -> RenderList {
        RenderList {
            clear_color: Color::new(0, 0, 0, 255),
            rects: Vec::new(),
            glyphs: glyphs.to_vec(),
            images: Vec::new(),
            layers: Vec::new(),
            backdrops: Vec::new(),
            glasses: Vec::new(),
            atlas: GlyphAtlas {
                data: self.pixels.as_slice().into(),
                width: ATLAS_WIDTH,
                height: self.height,
                version: self.packed,
                dirty_rects: Arc::new([]),
                dirty_from_version: self.packed,
            },
        }
    }
}

fn glyph([x, y]: [u32; 2], side: u32) -> GlyphCmd {
    GlyphCmd {
        order: 0,
        x: 0.0,
        y: 0.0,
        width: side as f32,
        height: side as f32,
        color: [1.0; 4],
        atlas_min: [x as f32, y as f32],
        atlas_max: [(x + side) as f32, (y + side) as f32],
        transform: [1.0, 0.0, 0.0, 1.0],
        transform_origin: [0.0, 0.0],
        sharpness: 1.0,
        color_glyph: true,
        shadow_sigma: 0.0,
        clip: ClipRect::default(),
    }
}

/// The pixels a frame draws `glyph` from.
fn picture(list: &RenderList, glyph: &GlyphCmd) -> Vec<u8> {
    let ((x, y), (width, height)) = rect(glyph);
    let atlas = &list.atlas;
    (y..y + height)
        .flat_map(|row| {
            let start = offset((x, row), atlas.width);
            &atlas.data[start..start + width as usize * BYTES_PER_PIXEL]
        })
        .copied()
        .collect()
}

/// A graphics card: the texture it has, and what it is told of a frame. It
/// takes what lurq's renderer takes: a texture of another size, or one it
/// is too far behind, whole, and of another the changed rows.
#[derive(Default)]
struct Card {
    size: (u32, u32),
    version: u64,
    pixels: Vec<u8>,
}

impl Card {
    fn upload(&mut self, atlas: &GlyphAtlas) {
        let whole =
            self.size != (atlas.width, atlas.height) || self.version < atlas.dirty_from_version;
        if whole {
            self.pixels = atlas.data.to_vec();
        } else {
            for rect in atlas.dirty_rects.iter() {
                if rect.version > self.version {
                    let rows = offset((0, rect.y), atlas.width)
                        ..offset((0, rect.y + rect.height), atlas.width);
                    self.pixels[rows.clone()].copy_from_slice(&atlas.data[rows]);
                }
            }
        }
        self.size = (atlas.width, atlas.height);
        self.version = atlas.version;
        assert!(self.pixels == *atlas.data, "the card has what is drawn");
    }
}

#[test]
fn an_atlas_that_fits_is_drawn_from_as_it_is() {
    let mut atlas = Atlas::of_height(MAX_ATLAS_HEIGHT);
    let glyph = atlas.pack(40, 1);
    let mut sheet = None;
    assert!(GlyphSheet::redrawn(&mut sheet, &atlas.frame(&[glyph])).is_none());
    assert!(sheet.is_none(), "no memory is taken for a sheet");
}

/// An application that runs for hours and draws glyphs it never drew before
/// in every frame: its atlas gets five times as high as a card takes.
#[test]
fn no_number_of_glyphs_makes_a_texture_the_card_refuses() {
    let mut atlas = Atlas::new();
    let mut sheet = None;
    let mut card = Card::default();
    let mut colour = 0;
    let mut kept = Vec::new();
    while atlas.height < 32_768 {
        // Two hundred emoji that are new, a few of them for good.
        let mut glyphs = kept.clone();
        for _ in 0..200 {
            colour += 1;
            glyphs.push(atlas.pack(72, colour));
        }
        if kept.len() < 100 {
            kept.push(glyphs[glyphs.len() - 1].clone());
        }
        let frame = atlas.frame(&glyphs);
        let redrawn = GlyphSheet::redrawn(&mut sheet, &frame);
        let drawn = redrawn.as_ref().unwrap_or(&frame);
        assert!(drawn.atlas.height <= MAX_SHEET_HEIGHT);
        card.upload(&drawn.atlas);
        assert_eq!(drawn.glyphs.len(), glyphs.len(), "every glyph is drawn");
        for (before, after) in glyphs.iter().zip(&drawn.glyphs) {
            assert_eq!(picture(&frame, before), picture(drawn, after));
        }
    }
    assert_eq!(sheet.expect("used").height, SHEET_HEIGHT, "and it is small");
}

#[test]
fn a_frame_that_needs_more_gets_a_higher_sheet_and_the_rest_is_left_out() {
    let mut atlas = Atlas::of_height(MAX_ATLAS_HEIGHT * 2);
    let mut sheet = None;
    // More than one frame of 4K holds: 300 glyphs of 200 pixels are twelve
    // million of the sixteen that a sheet has at most.
    let many: Vec<_> = (0..300).map(|colour| atlas.pack(200, colour)).collect();
    let drawn = GlyphSheet::redrawn(&mut sheet, &atlas.frame(&many)).expect("a sheet");
    assert_eq!(drawn.glyphs.len(), many.len());
    assert_eq!(drawn.atlas.height, MAX_SHEET_HEIGHT);

    let too_many: Vec<_> = (0..600).map(|colour| atlas.pack(200, colour)).collect();
    let drawn = GlyphSheet::redrawn(&mut sheet, &atlas.frame(&too_many)).expect("a sheet");
    assert_eq!(drawn.atlas.height, MAX_SHEET_HEIGHT);
    assert_eq!(drawn.glyphs.len(), 10 * 40, "ten in a row, forty rows");

    // The next frame that needs little has a small one again once it is full.
    let one = atlas.pack(200, 7);
    let few = atlas.frame(&[one]);
    let drawn = GlyphSheet::redrawn(&mut sheet, &few).expect("a sheet");
    assert_eq!(drawn.atlas.height, SHEET_HEIGHT);
}

#[test]
fn a_glyph_drawn_twice_is_on_the_sheet_once() {
    let mut atlas = Atlas::of_height(MAX_ATLAS_HEIGHT * 2);
    let mut sheet = None;
    let glyph = atlas.pack(40, 5);
    let frame = atlas.frame(&[glyph.clone(), glyph]);
    let first = GlyphSheet::redrawn(&mut sheet, &frame).expect("a sheet");
    assert_eq!(rect(&first.glyphs[0]), rect(&first.glyphs[1]));
    let version = first.atlas.version;
    drop(first);
    let again = GlyphSheet::redrawn(&mut sheet, &frame).expect("a sheet");
    assert_eq!(again.atlas.version, version, "nothing to upload");
    assert!(again.atlas.dirty_rects.is_empty());
}

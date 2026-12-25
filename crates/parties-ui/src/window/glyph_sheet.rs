//! The pictures of the glyphs a window draws, on a sheet with a bound.
//!
//! lurq keeps one atlas for the whole application, 1024 pixels wide, and
//! puts every glyph into it that was ever drawn, once for each size it was
//! drawn at. Nothing leaves it: when it is full it gets twice as high. The
//! emoji of the picker alone fill thousands of its rows, and lurq asks the
//! graphics card for textures of [`MAX_SHEET_HEIGHT`] at most, so the atlas
//! that grew past that ended the client.
//!
//! An atlas up to [`MAX_ATLAS_HEIGHT`] is drawn from as it is. From a
//! higher one the glyphs of a frame are copied onto a sheet of this
//! module's, which is the texture the card holds. A sheet that is full is
//! begun again with the glyphs of the frame that is drawn, so what is not
//! drawn any more leaves it.

use std::{collections::HashMap, sync::Arc};

use lurq::layout::render_list::{GlyphAtlas, GlyphAtlasDirtyRect, GlyphCmd, RenderList};

/// The highest atlas of lurq that is given to the card as it is.
pub const MAX_ATLAS_HEIGHT: u32 = 4096;
/// The highest sheet. lurq asks every card for textures of this side, and
/// for none larger.
pub const MAX_SHEET_HEIGHT: u32 = 8192;
/// The width of a sheet. It is not the atlas's, so that the renderer sees a
/// texture of another size when it goes from the one to the other, and
/// uploads it whole.
const SHEET_WIDTH: u32 = 2048;
/// The height a sheet has as long as the glyphs of a frame leave half of it
/// free: 16 MiB.
const SHEET_HEIGHT: u32 = 2048;
const BYTES_PER_PIXEL: usize = 4;

/// A place in the atlas or on the sheet: its left and its upper edge.
type Place = (u32, u32);

/// See the module.
pub(super) struct GlyphSheet {
    pixels: Arc<[u8]>,
    height: u32,
    /// Where each glyph of the atlas is on the sheet. A glyph never moves in
    /// the atlas, so its place there names it.
    places: HashMap<Place, Place>,
    /// The next free place, and how high the glyphs of its row are.
    next: Place,
    row_height: u32,
    /// Counts what is put on the sheet, for the renderer to know what of it
    /// the card has already.
    version: u64,
}

impl GlyphSheet {
    /// An empty sheet of `height` that goes on counting from `version`.
    fn of_height(height: u32, version: u64) -> Self {
        let bytes = SHEET_WIDTH as usize * height as usize * BYTES_PER_PIXEL;
        Self {
            pixels: std::iter::repeat_n(0, bytes).collect(),
            height,
            places: HashMap::new(),
            next: (0, 0),
            row_height: 0,
            version,
        }
    }

    /// `list` with its glyphs drawn from the sheet, which is made when the
    /// atlas first needs it; `None` for an atlas that is drawn from as it
    /// is.
    pub(super) fn redrawn(sheet: &mut Option<Self>, list: &RenderList) -> Option<RenderList> {
        if list.atlas.height <= MAX_ATLAS_HEIGHT {
            return None;
        }
        let mut list = list.clone();
        sheet
            .get_or_insert_with(|| Self::of_height(SHEET_HEIGHT, 0))
            .take_over(&mut list);
        Some(list)
    }

    /// Puts the glyphs of `list` on the sheet and has it draw them from
    /// there. What finds no room on a sheet of its own is left out.
    fn take_over(&mut self, list: &mut RenderList) {
        let known = self.version;
        let from = self.next.1;
        let full = !self.put_all(&list.glyphs, &list.atlas);
        if full {
            self.begin_again(&list.glyphs, &list.atlas);
        }
        list.glyphs.retain_mut(|glyph| {
            let (place, size) = rect(glyph);
            let Some(&(x, y)) = self.places.get(&place) else {
                return false;
            };
            glyph.atlas_min = [x as f32, y as f32];
            glyph.atlas_max = [(x + size.0) as f32, (y + size.1) as f32];
            true
        });
        list.atlas = self.atlas(if full { self.version } else { known }, from);
    }

    /// Takes everything off the sheet and puts `glyphs` on it, on a higher
    /// one where they need it.
    fn begin_again(&mut self, glyphs: &[GlyphCmd], atlas: &GlyphAtlas) {
        let mut height = height_for(glyphs);
        loop {
            *self = Self::of_height(height, self.version + 1);
            if self.put_all(glyphs, atlas) || height >= MAX_SHEET_HEIGHT {
                return;
            }
            height *= 2;
        }
    }

    /// Puts what of `glyphs` is not on the sheet yet on it; whether all of
    /// them are there now.
    fn put_all(&mut self, glyphs: &[GlyphCmd], atlas: &GlyphAtlas) -> bool {
        let mut all = true;
        for glyph in glyphs {
            let (place, size) = rect(glyph);
            all &= self.places.contains_key(&place) || self.put(place, size, atlas);
        }
        all
    }

    /// Copies the glyph at `place` of the atlas to the next free place;
    /// `false` when there is none.
    fn put(&mut self, place: Place, (width, height): (u32, u32), atlas: &GlyphAtlas) -> bool {
        let (mut x, mut y) = self.next;
        let mut row_height = self.row_height;
        if x + width > SHEET_WIDTH {
            (x, y) = (0, y + row_height);
            row_height = 0;
        }
        let outside = place.0 + width > atlas.width || place.1 + height > atlas.height;
        if outside || width > SHEET_WIDTH || y + height > self.height {
            return false;
        }
        // The renderer lets go of the pixels once it drew a frame, so they
        // are copied only if it still has them.
        if Arc::get_mut(&mut self.pixels).is_none() {
            self.pixels = Arc::from(&self.pixels[..]);
        }
        let Some(pixels) = Arc::get_mut(&mut self.pixels) else {
            return false;
        };
        let bytes = width as usize * BYTES_PER_PIXEL;
        for row in 0..height {
            let read = offset((place.0, place.1 + row), atlas.width);
            let write = offset((x, y + row), SHEET_WIDTH);
            pixels[write..write + bytes].copy_from_slice(&atlas.data[read..read + bytes]);
        }
        self.places.insert(place, (x, y));
        self.next = (x + width, y);
        self.row_height = row_height.max(height);
        self.version += 1;
        true
    }

    /// The sheet as the renderer reads it. One that has what the sheet had
    /// at version `known` uploads the rows from `from` on; one that has less
    /// uploads the sheet whole.
    fn atlas(&self, known: u64, from: u32) -> GlyphAtlas {
        let changed = (self.version > known).then(|| GlyphAtlasDirtyRect {
            x: 0,
            y: from,
            width: SHEET_WIDTH,
            height: self.next.1 + self.row_height - from,
            version: self.version,
        });
        GlyphAtlas {
            data: Arc::clone(&self.pixels),
            width: SHEET_WIDTH,
            height: self.height,
            version: self.version,
            dirty_rects: changed.into_iter().collect(),
            dirty_from_version: known,
        }
    }
}

/// Where the picture of a glyph is in the atlas, and its width and height.
fn rect(glyph: &GlyphCmd) -> (Place, (u32, u32)) {
    let [left, top] = glyph.atlas_min.map(|edge| edge as u32);
    let [right, bottom] = glyph.atlas_max.map(|edge| edge as u32);
    let size = (right.saturating_sub(left), bottom.saturating_sub(top));
    ((left, top), size)
}

/// The height of a sheet for a frame of `glyphs`: they leave half of it
/// free for those of the frames to come, up to [`MAX_SHEET_HEIGHT`].
fn height_for(glyphs: &[GlyphCmd]) -> u32 {
    let sizes: HashMap<Place, (u32, u32)> = glyphs.iter().map(rect).collect();
    let area: u64 = sizes
        .values()
        .map(|(width, height)| u64::from(*width) * u64::from(*height))
        .sum();
    let mut height = SHEET_HEIGHT;
    while height < MAX_SHEET_HEIGHT && area * 2 > u64::from(SHEET_WIDTH) * u64::from(height) {
        height *= 2;
    }
    height
}

/// Where the pixel at `place` begins in the bytes of a picture of `width`.
fn offset((x, y): Place, width: u32) -> usize {
    (y as usize * width as usize + x as usize) * BYTES_PER_PIXEL
}

#[cfg(test)]
mod tests;

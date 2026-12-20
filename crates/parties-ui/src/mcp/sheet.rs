//! Recorded frames as numbers and as one picture.
//!
//! Pure: frames in, measures and pixels out. [`measure`] says how the
//! picture changed from frame to frame, which is what tells an animation
//! from a jump cut; [`contact_sheet`] folds the frames into a grid, each
//! cell labelled with its number and its time.

/// One recorded frame: tight RGBA8 rows.
#[derive(Clone, Debug, PartialEq)]
pub struct Frame {
    /// Milliseconds since the first frame of the recording.
    pub at_ms: f64,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A rectangle of a frame, in its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Crop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Frame {
    /// The part of the frame inside `crop`, cut to what the frame has. A
    /// crop outside the frame gives a frame of one transparent pixel.
    #[must_use]
    pub fn cropped(&self, crop: Crop) -> Self {
        let left = crop.x.min(self.width);
        let top = crop.y.min(self.height);
        let right = crop.x.saturating_add(crop.width).min(self.width);
        let bottom = crop.y.saturating_add(crop.height).min(self.height);
        if right <= left || bottom <= top || !self.is_whole() {
            return Self {
                at_ms: self.at_ms,
                width: 1,
                height: 1,
                rgba: vec![0; 4],
            };
        }
        let (width, height) = (right - left, bottom - top);
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for row in top..bottom {
            let start = (row as usize * self.width as usize + left as usize) * 4;
            rgba.extend_from_slice(&self.rgba[start..start + width as usize * 4]);
        }
        Self {
            at_ms: self.at_ms,
            width,
            height,
            rgba,
        }
    }

    /// Whether the pixels are as many as the size says.
    fn is_whole(&self) -> bool {
        self.rgba.len() == self.width as usize * self.height as usize * 4
    }
}

/// How much two channel values must differ for their pixel to count as
/// changed: below it is the noise of a blur or of a gradient's dither.
pub const CHANNEL_TOLERANCE: u8 = 6;

/// How many pixels must change for a frame to count as different from the
/// one before it.
pub const MIN_CHANGED_PIXELS: u64 = 4;

/// How one frame differs from another.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Difference {
    /// The mean absolute difference of the colour channels, 0 to 1: the
    /// size of the change.
    pub amount: f64,
    /// The part of the pixels that changed, 0 to 1.
    pub pixels: f64,
    /// How many pixels changed.
    pub changed: u64,
}

impl Difference {
    /// Whether the two frames are different pictures.
    #[must_use]
    pub fn differs(&self) -> bool {
        self.changed >= MIN_CHANGED_PIXELS
    }
}

/// How `b` differs from `a`. Frames of different sizes differ wholly.
#[must_use]
pub fn difference(a: &Frame, b: &Frame) -> Difference {
    if a.width != b.width || a.height != b.height || !a.is_whole() || !b.is_whole() {
        let pixels = u64::from(b.width) * u64::from(b.height);
        return Difference {
            amount: 1.0,
            pixels: 1.0,
            changed: pixels.max(MIN_CHANGED_PIXELS),
        };
    }
    let mut sum = 0_u64;
    let mut changed = 0_u64;
    for (old, new) in a.rgba.chunks_exact(4).zip(b.rgba.chunks_exact(4)) {
        let mut largest = 0_u8;
        for channel in 0..3 {
            let delta = old[channel].abs_diff(new[channel]);
            sum += u64::from(delta);
            largest = largest.max(delta);
        }
        if largest > CHANNEL_TOLERANCE {
            changed += 1;
        }
    }
    let pixels = (u64::from(a.width) * u64::from(a.height)).max(1);
    Difference {
        amount: sum as f64 / (pixels as f64 * 3.0 * 255.0),
        pixels: changed as f64 / pixels as f64,
        changed,
    }
}

/// What a recording says about how the picture changed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measures {
    /// How each frame differs from the one before it; the first frame has
    /// no difference.
    pub steps: Vec<Difference>,
    /// How many frames differ from their predecessor.
    pub changed_frames: usize,
    /// How the last frame differs from the first.
    pub total: Difference,
    /// The largest change between two consecutive frames, and the frame
    /// that carries it.
    pub largest_step: f64,
    pub largest_step_frame: Option<usize>,
    /// The sum of the changes between consecutive frames.
    pub path: f64,
    /// The largest step against the change from the first frame to the
    /// last. A jump cut is one frame that carries all of it (1.0); an
    /// animation spreads it (well below). `None` when the first and the
    /// last frame are the same picture.
    pub largest_step_share: Option<f64>,
    /// The largest step against the sum of all steps: 1.0 when one frame
    /// carries every change, whatever the last frame looks like. `None`
    /// when nothing changed.
    pub largest_step_share_of_path: Option<f64>,
    /// When the first and the last change came, in milliseconds since the
    /// first frame.
    pub first_change_ms: Option<f64>,
    pub last_change_ms: Option<f64>,
    /// The shortest, the mean and the longest time between two consecutive
    /// frames from the first change on. The wait before the first change
    /// is not a frame time: nothing was drawn then.
    pub frame_ms: Option<(f64, f64, f64)>,
}

/// The measures of `frames`, in the order they were presented.
#[must_use]
pub fn measure(frames: &[Frame]) -> Measures {
    let mut measures = Measures::default();
    let Some(first) = frames.first() else {
        return measures;
    };
    measures.steps.push(Difference::default());
    for (index, pair) in frames.windows(2).enumerate() {
        let step = difference(&pair[0], &pair[1]);
        if step.differs() {
            measures.changed_frames += 1;
            measures.first_change_ms.get_or_insert(pair[1].at_ms);
            measures.last_change_ms = Some(pair[1].at_ms);
            measures.path += step.amount;
            if step.amount > measures.largest_step {
                measures.largest_step = step.amount;
                measures.largest_step_frame = Some(index + 1);
            }
        }
        measures.steps.push(step);
    }
    if let Some(last) = frames.last() {
        measures.total = difference(first, last);
    }
    if measures.total.differs() && measures.total.amount > 0.0 {
        measures.largest_step_share = Some(measures.largest_step / measures.total.amount);
    }
    if measures.path > 0.0 {
        measures.largest_step_share_of_path = Some(measures.largest_step / measures.path);
    }
    let first_changed = measures
        .steps
        .iter()
        .position(Difference::differs)
        .unwrap_or(frames.len());
    let spans: Vec<f64> = frames
        .windows(2)
        .skip(first_changed)
        .map(|pair| pair[1].at_ms - pair[0].at_ms)
        .collect();
    if !spans.is_empty() {
        let shortest = spans.iter().copied().fold(f64::INFINITY, f64::min);
        let longest = spans.iter().copied().fold(0.0, f64::max);
        let mean = spans.iter().sum::<f64>() / spans.len() as f64;
        measures.frame_ms = Some((shortest, mean, longest));
    }
    measures
}

/// A picture: tight RGBA8 rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// How many cells it has across and down.
    pub columns: u32,
    pub rows: u32,
    /// The frames it shows, by their number in the recording.
    pub shown: Vec<usize>,
}

/// The widest and the highest a contact sheet gets, in pixels: a picture a
/// person can still open.
pub const MAX_SHEET_SIDE: u32 = 8192;

/// The height of the line above each cell, in pixels.
const LABEL_HEIGHT: u32 = 18;
/// The space between cells and around the grid, in pixels.
const GAP: u32 = 6;
const BACKGROUND: [u8; 4] = [24, 26, 30, 255];
const LABEL_SAME: [u8; 4] = [130, 136, 148, 255];
const LABEL_CHANGED: [u8; 4] = [255, 214, 102, 255];

/// Which frames of `count` a sheet with `stride` shows: every `stride`-th
/// from the first, and always the last.
#[must_use]
pub fn shown_frames(count: usize, stride: usize) -> Vec<usize> {
    let stride = stride.max(1);
    let mut shown: Vec<usize> = (0..count).step_by(stride).collect();
    if count > 0 && shown.last() != Some(&(count - 1)) {
        shown.push(count - 1);
    }
    shown
}

/// Folds `frames` into one picture: a grid of cells, each the frame scaled
/// to at most `cell_width` across, under a line that says its number in
/// the recording and its time ("#4 +66ms"), in yellow when the frame
/// differs from the one before it. `columns` of 0 chooses a grid about as
/// wide as it is high.
#[must_use]
pub fn contact_sheet(
    frames: &[Frame],
    steps: &[Difference],
    stride: usize,
    columns: u32,
    cell_width: u32,
) -> Sheet {
    let shown = shown_frames(frames.len(), stride);
    let (source_width, source_height) = frames
        .first()
        .map_or((1, 1), |frame| (frame.width.max(1), frame.height.max(1)));
    let count = u32::try_from(shown.len()).unwrap_or(u32::MAX).max(1);
    let mut cell_width = cell_width.clamp(16, source_width.max(16));
    let cell_height_of = |cell_width: u32| {
        ((u64::from(cell_width) * u64::from(source_height)) / u64::from(source_width)).max(1) as u32
    };
    let columns = if columns == 0 {
        // About square: as many columns as make the sheet's sides alike.
        let ratio = f64::from(cell_height_of(cell_width) + LABEL_HEIGHT) / f64::from(cell_width);
        ((f64::from(count) * ratio).sqrt().ceil() as u32).clamp(1, count)
    } else {
        columns.clamp(1, count)
    };
    let rows = count.div_ceil(columns);
    // Keep the whole sheet within its bounds.
    while cell_width > 16
        && (columns * (cell_width + GAP) + GAP > MAX_SHEET_SIDE
            || rows * (cell_height_of(cell_width) + LABEL_HEIGHT + GAP) + GAP > MAX_SHEET_SIDE)
    {
        cell_width = (cell_width * 3 / 4).max(16);
    }
    let cell_height = cell_height_of(cell_width);
    let width = columns * (cell_width + GAP) + GAP;
    let height = rows * (cell_height + LABEL_HEIGHT + GAP) + GAP;
    let mut rgba = BACKGROUND.repeat(width as usize * height as usize);
    for (cell, &index) in shown.iter().enumerate() {
        let Some(frame) = frames.get(index) else {
            continue;
        };
        let cell = cell as u32;
        let left = GAP + (cell % columns) * (cell_width + GAP);
        let top = GAP + (cell / columns) * (cell_height + LABEL_HEIGHT + GAP);
        let changed = steps.get(index).is_some_and(Difference::differs);
        let label = format!("#{index} +{}ms", frame.at_ms.round() as i64);
        let colour = if changed { LABEL_CHANGED } else { LABEL_SAME };
        super::label::draw(&mut rgba, width, left, top + 2, &label, colour, cell_width);
        blit_scaled(
            &mut rgba,
            width,
            (left, top + LABEL_HEIGHT),
            (cell_width, cell_height),
            frame,
        );
    }
    Sheet {
        width,
        height,
        rgba,
        columns,
        rows,
        shown,
    }
}

/// Draws `frame` into the cell at `origin` of `size`, each pixel of the
/// cell the mean of the block of the frame it covers.
fn blit_scaled(
    target: &mut [u8],
    target_width: u32,
    origin: (u32, u32),
    size: (u32, u32),
    frame: &Frame,
) {
    if !frame.is_whole() || frame.width == 0 || frame.height == 0 {
        return;
    }
    let (columns, rows) = (size.0 as usize, size.1 as usize);
    let (width, height) = (frame.width as usize, frame.height as usize);
    for row in 0..rows {
        let y0 = row * height / rows;
        let y1 = ((row + 1) * height / rows).clamp(y0 + 1, height);
        for column in 0..columns {
            let x0 = column * width / columns;
            let x1 = ((column + 1) * width / columns).clamp(x0 + 1, width);
            let mut sum = [0_u64; 3];
            for y in y0..y1 {
                let line = y * width * 4;
                for pixel in frame.rgba[line + x0 * 4..line + x1 * 4].chunks_exact(4) {
                    // Over the sheet's background where the frame is
                    // transparent (the corners of a rounded window).
                    let alpha = u64::from(pixel[3]);
                    for channel in 0..3 {
                        sum[channel] += u64::from(pixel[channel]) * alpha
                            + u64::from(BACKGROUND[channel]) * (255 - alpha);
                    }
                }
            }
            let count = ((y1 - y0) * (x1 - x0)) as u64 * 255;
            let at =
                ((origin.1 as usize + row) * target_width as usize + origin.0 as usize + column)
                    * 4;
            if let Some(pixel) = target.get_mut(at..at + 4) {
                for channel in 0..3 {
                    pixel[channel] = ((sum[channel] + count / 2) / count) as u8;
                }
                pixel[3] = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey frame of 20 by 10 with a white bar `bar` pixels wide.
    fn frame(at_ms: f64, bar: u32) -> Frame {
        let (width, height) = (20_u32, 10_u32);
        let mut rgba = Vec::new();
        for _ in 0..height {
            for x in 0..width {
                let value = if x < bar { 255 } else { 40 };
                rgba.extend_from_slice(&[value, value, value, 255]);
            }
        }
        Frame {
            at_ms,
            width,
            height,
            rgba,
        }
    }

    #[test]
    fn a_jump_cut_is_one_frame_that_carries_all_of_the_change() {
        // Before, then the end state at once, then nothing.
        let frames = [
            frame(0.0, 0),
            frame(0.0, 0),
            frame(400.0, 20),
            frame(416.0, 20),
        ];
        let measures = measure(&frames);
        assert_eq!(measures.changed_frames, 1);
        assert_eq!(measures.largest_step_frame, Some(2));
        assert_eq!(measures.largest_step_share, Some(1.0));
        assert_eq!(measures.largest_step_share_of_path, Some(1.0));
        assert_eq!(measures.first_change_ms, Some(400.0));
        assert_eq!(measures.last_change_ms, Some(400.0));
        // The wait before the change is not a frame time.
        assert_eq!(measures.frame_ms, Some((16.0, 16.0, 16.0)));
    }

    #[test]
    fn an_animation_spreads_the_change_over_its_frames() {
        let frames: Vec<Frame> = (0..=10)
            .map(|step| frame(f64::from(step) * 16.0, step * 2))
            .collect();
        let measures = measure(&frames);
        assert_eq!(measures.changed_frames, 10);
        let share = measures.largest_step_share.unwrap();
        assert!((share - 0.1).abs() < 1e-9, "{share}");
        assert_eq!(measures.first_change_ms, Some(16.0));
        assert_eq!(measures.last_change_ms, Some(160.0));
        assert_eq!(measures.frame_ms, Some((16.0, 16.0, 16.0)));
    }

    #[test]
    fn a_change_that_comes_and_goes_has_a_path_and_no_total() {
        let frames = [frame(0.0, 0), frame(16.0, 10), frame(32.0, 0)];
        let measures = measure(&frames);
        assert_eq!(measures.changed_frames, 2);
        assert_eq!(measures.largest_step_share, None);
        assert_eq!(measures.largest_step_share_of_path, Some(0.5));
    }

    #[test]
    fn nothing_and_one_frame_measure_as_nothing() {
        assert_eq!(measure(&[]), Measures::default());
        let one = measure(&[frame(0.0, 3)]);
        assert_eq!(one.changed_frames, 0);
        assert_eq!(one.frame_ms, None);
        assert_eq!(one.largest_step_share, None);
    }

    #[test]
    fn noise_below_the_tolerance_is_not_a_change() {
        let a = frame(0.0, 5);
        let mut b = frame(16.0, 5);
        for value in &mut b.rgba {
            *value = value.saturating_add(CHANNEL_TOLERANCE);
        }
        assert!(!difference(&a, &b).differs());
        // A resized window is a different picture altogether.
        let other = Frame {
            at_ms: 0.0,
            width: 2,
            height: 2,
            rgba: vec![0; 16],
        };
        assert!(difference(&a, &other).differs());
    }

    #[test]
    fn a_crop_keeps_what_the_frame_has() {
        let whole = frame(0.0, 10);
        let part = whole.cropped(Crop {
            x: 8,
            y: 2,
            width: 4,
            height: 3,
        });
        assert_eq!((part.width, part.height), (4, 3));
        assert_eq!(&part.rgba[..4], &[255, 255, 255, 255]);
        assert_eq!(&part.rgba[12..16], &[40, 40, 40, 255]);
        let over = whole.cropped(Crop {
            x: 18,
            y: 8,
            width: 100,
            height: 100,
        });
        assert_eq!((over.width, over.height), (2, 2));
        let outside = whole.cropped(Crop {
            x: 50,
            y: 50,
            width: 4,
            height: 4,
        });
        assert_eq!((outside.width, outside.height), (1, 1));
    }

    #[test]
    fn a_sheet_shows_every_stride_th_frame_and_the_last() {
        assert_eq!(shown_frames(10, 3), [0, 3, 6, 9]);
        assert_eq!(shown_frames(11, 3), [0, 3, 6, 9, 10]);
        assert_eq!(shown_frames(0, 3), Vec::<usize>::new());
        assert_eq!(shown_frames(3, 0), [0, 1, 2]);

        let frames: Vec<Frame> = (0..7)
            .map(|step| frame(f64::from(step) * 16.0, step * 3))
            .collect();
        let measures = measure(&frames);
        let sheet = contact_sheet(&frames, &measures.steps, 2, 2, 20);
        assert_eq!(sheet.shown, [0, 2, 4, 6]);
        assert_eq!((sheet.columns, sheet.rows), (2, 2));
        assert_eq!(sheet.width, 2 * (20 + GAP) + GAP);
        assert_eq!(sheet.height, 2 * (10 + LABEL_HEIGHT + GAP) + GAP);
        assert_eq!(
            sheet.rgba.len(),
            sheet.width as usize * sheet.height as usize * 4
        );
        // The last cell shows the last frame: its bar is 18 of 20 wide.
        let left = GAP + (20 + GAP);
        let top = GAP + (10 + LABEL_HEIGHT + GAP) + LABEL_HEIGHT;
        let pixel = |x: u32, y: u32| {
            let at = ((top + y) * sheet.width + left + x) as usize * 4;
            sheet.rgba[at]
        };
        assert_eq!(pixel(0, 0), 255);
        assert_eq!(pixel(19, 9), 40);
        // A label was drawn above the first cell, in the colour of a
        // frame that did not change.
        let label_row = &sheet.rgba[(GAP + 2) as usize * sheet.width as usize * 4..]
            [..sheet.width as usize * 4 * 14];
        assert!(label_row.chunks_exact(4).any(|pixel| pixel == LABEL_SAME));
    }

    #[test]
    fn a_sheet_of_many_large_frames_stays_within_its_bounds() {
        let big = Frame {
            at_ms: 0.0,
            width: 400,
            height: 300,
            rgba: vec![128; 400 * 300 * 4],
        };
        let frames = vec![big; 40];
        let sheet = contact_sheet(&frames, &[], 1, 40, 400);
        assert!(sheet.width <= MAX_SHEET_SIDE && sheet.height <= MAX_SHEET_SIDE);
        assert_eq!(sheet.shown.len(), 40);
        let auto = contact_sheet(&frames, &[], 1, 0, 100);
        assert!(auto.columns >= 5 && auto.columns <= 8, "{}", auto.columns);
    }
}

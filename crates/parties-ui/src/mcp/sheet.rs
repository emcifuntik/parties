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
    /// How far each frame is on the way from the first picture to the
    /// last, 0 to 1 ([`progress`]). Empty when the first and the last
    /// frame are the same picture: there is no way then.
    pub progress: Vec<f64>,
    /// The way from the first picture to the last, read from `progress`.
    pub transit: Option<Transit>,
}

/// Below this much of the way a frame still shows the first picture: a
/// pressed look, a pointer, a caret.
pub const TRANSIT_BEGINS: f64 = 0.1;
/// From this much of the way on a frame shows the last picture: what is
/// left is a curve that settles.
pub const TRANSIT_ENDS: f64 = 0.9;

/// How a recording got from its first picture to its last.
///
/// The count of frames that differ from their predecessor does not tell
/// an animation from a jump cut by itself: a press that changes the
/// picture at once also draws a pressed look before it and a pointer or a
/// caret after it. What tells them apart is whether any frame shows a
/// picture *between* the first and the last: a jump cut has none, however
/// many frames changed around it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transit {
    /// The frames that are between the first picture and the last: more
    /// than [`TRANSIT_BEGINS`] and less than [`TRANSIT_ENDS`] of the way.
    pub between_frames: usize,
    /// The most of the way one frame covered. A frame that came late
    /// while the window was drawing stands for the frame that was not
    /// presented before it as well, and its step counts for both
    /// ([`step_per_frame`]).
    pub largest_step: f64,
    /// When the way began, in milliseconds since the first frame: the
    /// first frame that had left the first picture. The frame before it
    /// may be much older (a recording begins before the press, and a
    /// window at rest presents nothing), so the way is timed from here:
    /// it is short by at most one frame.
    pub began_ms: f64,
    /// When the way ended: the first frame that showed the last picture.
    pub ended_ms: f64,
    /// The mean time between the frames of the way, in milliseconds; 0
    /// when one frame is the whole way. It stands for the frame the way
    /// is timed short by ([`Transit::took_ms`]).
    pub frame_ms: f64,
}

impl Transit {
    /// How long the way took, in milliseconds: from the first frame that
    /// had left the first picture to the first that showed the last, and
    /// one frame of the way more, for the one before it began. Without
    /// that frame a change of three steps would count two of them, and a
    /// short eased movement seen at sixty frames a second, whose middle
    /// takes three frames, would be timed like a cut.
    #[must_use]
    pub fn took_ms(&self) -> f64 {
        self.ended_ms - self.began_ms + self.frame_ms
    }
}

/// How far `frame` is on the way from the picture `first` to the picture
/// `last`, 0 to 1, when the two differ by `whole`.
///
/// It is where the frame falls on the line between the two pictures:
/// half of `(d(first, frame) - d(frame, last) + d(first, last)) /
/// d(first, last)`. A frame that only adds something of its own beside
/// the change (a pressed look, a caret, a notice elsewhere) is as far from
/// one end as from the other by that much, and stays where it was.
#[must_use]
pub fn progress(from_first: f64, to_last: f64, whole: f64) -> f64 {
    if whole <= 0.0 {
        return 0.0;
    }
    ((from_first - to_last + whole) / (2.0 * whole)).clamp(0.0, 1.0)
}

/// Reads the way from the first picture to the last out of how far each
/// frame is on it. `None` without frames.
#[must_use]
pub fn transit(progress: &[f64], times_ms: &[f64]) -> Option<Transit> {
    if progress.is_empty() || progress.len() != times_ms.len() {
        return None;
    }
    // The way begins with the first frame that left the first picture and
    // ends with the first one after it that shows the last.
    let left = progress
        .iter()
        .position(|&at| at > TRANSIT_BEGINS)
        .unwrap_or(progress.len() - 1);
    let arrived = (left..progress.len())
        .find(|&index| progress[index] >= TRANSIT_ENDS)
        .unwrap_or(progress.len() - 1);
    let mut transit = Transit {
        began_ms: times_ms[left],
        ended_ms: times_ms[arrived],
        frame_ms: if arrived > left {
            (times_ms[arrived] - times_ms[left]) / (arrived - left) as f64
        } else {
            0.0
        },
        ..Transit::default()
    };
    // The pace the window drew at on the way: the shortest time between
    // two frames of it. A way of one frame has none, and what came
    // before the way does not count: a recording begins with two frames
    // of its own, and a window at rest presents nothing.
    let pace = (left + 1..=arrived)
        .map(|index| times_ms[index] - times_ms[index - 1])
        .filter(|&between| between > 0.0)
        .fold(f64::INFINITY, f64::min);
    for index in left.max(1)..=arrived {
        let step = progress[index] - progress[index - 1];
        let came_after = times_ms[index] - times_ms[index - 1];
        // Whether the window was drawing just before: then a long time
        // since the frame before is a frame that was not presented, and
        // not a window at rest.
        let drawing =
            index >= 2 && times_ms[index - 1] - times_ms[index - 2] <= pace * DRAWING_WITHIN;
        transit.largest_step = transit.largest_step.max(if drawing {
            step_per_frame(step, came_after, pace)
        } else {
            step
        });
        if index < arrived && progress[index] > TRANSIT_BEGINS && progress[index] < TRANSIT_ENDS {
            transit.between_frames += 1;
        }
    }
    Some(transit)
}

/// A frame is late when it came this many times the pace of the window
/// after the one before it.
const LATE_AFTER: f64 = 1.6;
/// The window counts as drawing when the frame before came within this
/// many times its pace of the one before that.
const DRAWING_WITHIN: f64 = 3.0;

/// What a step of the way is per frame, when its frame came `came_after`
/// milliseconds after the one before and the window draws a frame every
/// `pace`: a frame that came late stands for the one that was not
/// presented too, so its step is shared between the two. Never more than
/// two: a longer gap is not a frame that was dropped.
#[must_use]
pub fn step_per_frame(step: f64, came_after: f64, pace: f64) -> f64 {
    if !pace.is_finite() || pace <= 0.0 || came_after < pace * LATE_AFTER {
        return step;
    }
    step * (pace / came_after).max(0.5)
}

/// How the picture changed while it was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No frame differs from its predecessor.
    Still,
    /// The picture changed at once: no frame shows it on its way.
    JumpCut,
    /// The change is spread over frames and time.
    Animated,
}

impl Verdict {
    /// Its name in the answer of `frames_sheet`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Still => "still",
            Self::JumpCut => "jump_cut",
            Self::Animated => "animated",
        }
    }
}

/// The fewest frames between the first picture and the last for the way
/// to count as animated. A jump cut has none; one alone is what a layout
/// that settles a frame late gives.
pub const MIN_BETWEEN_FRAMES: usize = 2;
/// The most of the way one frame may cover in an animation. A curve that
/// starts fast, seen at thirty frames a second, covers a little over 0.6
/// of a short fade in one frame; a jump cut behind a pressed look covers
/// 0.8 or more.
pub const MAX_TRANSIT_STEP: f64 = 0.7;
/// The shortest the way of an animation takes ([`Transit::took_ms`]), in
/// milliseconds. The shortest movement of the interface is 120 ms, of
/// which a curve that eases both ways spends about 50 between a tenth
/// and nine tenths. Three steps at 144 frames a second take 21: no
/// movement of the interface is that short.
pub const MIN_TRANSIT_MS: f64 = 40.0;
/// When the picture ends where it began (a notice that came and went, a
/// pulse), there is no way to follow and the frames are counted instead:
/// at least this many differ from their predecessor,
pub const MIN_ANIMATED_FRAMES: usize = 5;
/// none of them carries more than this much of all change,
pub const MAX_STEP_SHARE: f64 = 0.6;
/// and the first is at least this many milliseconds before the last.
pub const MIN_ANIMATED_MS: f64 = 60.0;
/// A picture that went this many times further from its first frame than
/// its last frame is counts as one that came back: its way is not judged.
const RETURNED_FROM: f64 = 4.0;

impl Measures {
    /// Whether the recording shows nothing, a jump cut or an animation.
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        if self.changed_frames == 0 {
            return Verdict::Still;
        }
        let animated = match self.transit {
            Some(transit) => {
                transit.between_frames >= MIN_BETWEEN_FRAMES
                    && transit.largest_step <= MAX_TRANSIT_STEP
                    && transit.took_ms() >= MIN_TRANSIT_MS
            }
            None => {
                let duration = match (self.first_change_ms, self.last_change_ms) {
                    (Some(first), Some(last)) => last - first,
                    _ => 0.0,
                };
                self.changed_frames >= MIN_ANIMATED_FRAMES
                    && self
                        .largest_step_share_of_path
                        .is_some_and(|share| share <= MAX_STEP_SHARE)
                    && duration >= MIN_ANIMATED_MS
            }
        };
        if animated {
            Verdict::Animated
        } else {
            Verdict::JumpCut
        }
    }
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
        if measures.total.differs() && measures.total.amount > 0.0 {
            let whole = measures.total.amount;
            let from_first: Vec<f64> = frames
                .iter()
                .map(|frame| difference(first, frame).amount)
                .collect();
            let furthest = from_first.iter().copied().fold(0.0, f64::max);
            // A picture that went far and came back nearly to where it
            // began has no way from its first frame to its last.
            if furthest <= whole * RETURNED_FROM {
                measures.progress = frames
                    .iter()
                    .zip(&from_first)
                    .map(|(frame, &from_first)| {
                        progress(from_first, difference(frame, last).amount, whole)
                    })
                    .collect();
                let times: Vec<f64> = frames.iter().map(|frame| frame.at_ms).collect();
                measures.transit = transit(&measures.progress, &times);
            }
        }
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

    /// A frame of 40 by 12: a dark track with a light knob 8 wide at
    /// `knob`, a `tint` added to the whole track (the pressed look), and a
    /// caret two pixels wide in the corner when `caret`.
    fn switch_frame(at_ms: f64, knob: u32, tint: u8, caret: bool) -> Frame {
        let (width, height) = (40_u32, 12_u32);
        let mut rgba = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let value = if caret && x < 2 && y < 2 {
                    255
                } else if (knob..knob + 8).contains(&x) {
                    230
                } else {
                    40 + tint
                };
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

    /// The eased position of `cubic-bezier(0.4, 0, 0.2, 1)` at `t`, near
    /// enough: the curve the thumb of a switch moves on.
    fn eased(t: f64) -> f64 {
        let t = t.clamp(0.0, 1.0);
        // Solve the curve's x for its parameter by bisection.
        let (x1, y1, x2, y2) = (0.4, 0.0, 0.2, 1.0);
        let at = |s: f64, a: f64, b: f64| {
            3.0 * (1.0 - s) * (1.0 - s) * s * a + 3.0 * (1.0 - s) * s * s * b + s * s * s
        };
        let (mut low, mut high) = (0.0_f64, 1.0_f64);
        for _ in 0..40 {
            let middle = f64::midpoint(low, high);
            if at(middle, x1, x2) < t {
                low = middle;
            } else {
                high = middle;
            }
        }
        at(f64::midpoint(low, high), y1, y2)
    }

    /// The knob of a switch going from 2 to 30 in `duration` ms, a frame
    /// every `every` ms, after a pressed look and before a caret.
    fn animated_switch(duration: f64, every: f64) -> Vec<Frame> {
        let mut frames = vec![
            switch_frame(0.0, 2, 0, false),
            switch_frame(5.0, 2, 0, false),
            // The pressed look comes a while later: the press.
            switch_frame(60.0, 2, 12, false),
        ];
        let mut at = every;
        loop {
            let position = 2.0 + 28.0 * eased(at / duration);
            frames.push(switch_frame(60.0 + at, position.round() as u32, 0, false));
            if at >= duration {
                break;
            }
            at += every;
        }
        frames.push(switch_frame(60.0 + at + 300.0, 30, 0, true));
        frames
    }

    #[test]
    fn a_switch_that_slides_is_animated_at_any_frame_rate() {
        for (duration, every) in [(180.0, 16.7), (180.0, 33.3), (120.0, 16.7), (120.0, 33.3)] {
            let frames = animated_switch(duration, every);
            let measures = measure(&frames);
            let transit = measures.transit.expect("a way");
            assert_eq!(
                measures.verdict(),
                Verdict::Animated,
                "{duration} ms at a frame every {every} ms: {transit:?}, {:?}",
                measures.progress
            );
            assert!(transit.between_frames >= MIN_BETWEEN_FRAMES);
        }
    }

    #[test]
    fn the_way_is_timed_with_the_frame_it_began_before() {
        // A short eased movement at sixty frames a second: its middle is
        // three steps, of which the frames show the last two.
        let eased = transit(
            &[0.0, 0.0, 0.33, 0.66, 1.0, 1.0],
            &[0.0, 300.0, 317.0, 333.0, 350.0, 367.0],
        )
        .expect("a way");
        assert_eq!(eased.between_frames, 2);
        assert!((eased.ended_ms - eased.began_ms - 33.0).abs() < 0.01);
        assert!((eased.took_ms() - 49.5).abs() < 0.01, "{eased:?}");
        assert!(eased.took_ms() >= MIN_TRANSIT_MS);
        // The same three steps at 144 frames a second are no movement of
        // the interface: 21 ms.
        let quick = transit(
            &[0.0, 0.0, 0.33, 0.66, 1.0, 1.0],
            &[0.0, 300.0, 307.0, 314.0, 321.0, 328.0],
        )
        .expect("a way");
        assert_eq!(quick.between_frames, 2);
        assert!(quick.took_ms() < MIN_TRANSIT_MS, "{quick:?}");
        // A cut is one frame, and takes no time at all.
        let cut = transit(&[0.0, 0.0, 1.0, 1.0], &[0.0, 300.0, 317.0, 333.0]).expect("a way");
        assert_eq!(cut.between_frames, 0);
        assert!(cut.took_ms() < 1.0, "{cut:?}");
    }

    #[test]
    fn a_frame_that_came_late_stands_for_the_one_that_was_dropped() {
        // A menu that drops in fast, over a hover that was animating: the
        // frame at 67 ms was not presented, and the one at 81 ms shows
        // 0.72 of the way at once. Then it goes on frame by frame.
        let progress = [0.0, 0.0, 0.01, 0.02, 0.03, 0.75, 0.86, 0.93, 1.0, 1.0];
        let late = [0.0, 3.0, 17.0, 34.0, 53.0, 81.0, 95.0, 109.0, 126.0, 142.0];
        let dropped = transit(&progress, &late).expect("a way");
        assert_eq!(dropped.between_frames, 2);
        assert!(dropped.largest_step <= MAX_TRANSIT_STEP, "{dropped:?}");
        // The same steps at an even pace are a jump: nothing was dropped.
        let even = [0.0, 3.0, 17.0, 34.0, 53.0, 67.0, 81.0, 95.0, 109.0, 126.0];
        let jumped = transit(&progress, &even).expect("a way");
        assert!(jumped.largest_step > MAX_TRANSIT_STEP, "{jumped:?}");
        // A window at rest that changes at once has a long time before
        // its change as well: that is no late frame, and it stays a cut.
        let cut =
            transit(&[0.0, 0.0, 1.0, 1.0, 1.0], &[0.0, 3.0, 400.0, 414.0, 428.0]).expect("a way");
        assert_eq!(cut.between_frames, 0);
        assert!(cut.largest_step > 0.99, "{cut:?}");
        // A late frame shares its step with one frame, not with many.
        assert!((step_per_frame(0.9, 300.0, 14.0) - 0.45).abs() < 1e-9);
        assert!((step_per_frame(0.9, 14.0, 14.0) - 0.9).abs() < 1e-9);
    }

    #[test]
    fn a_switch_that_jumps_is_a_jump_cut_whatever_is_drawn_around_it() {
        // A pressed look over two frames, the knob at its end at once, the
        // pressed look gone, a caret, a second caret frame: five frames
        // differ from their predecessor over 400 ms, and none of them
        // shows the knob on its way.
        let frames = [
            switch_frame(0.0, 2, 0, false),
            switch_frame(40.0, 2, 10, false),
            switch_frame(56.0, 2, 20, false),
            switch_frame(72.0, 30, 20, false),
            switch_frame(88.0, 30, 0, false),
            switch_frame(400.0, 30, 0, true),
            switch_frame(416.0, 30, 0, true),
        ];
        let measures = measure(&frames);
        assert!(measures.changed_frames >= 5, "{}", measures.changed_frames);
        let transit = measures.transit.expect("a way");
        assert_eq!(transit.between_frames, 0, "{:?}", measures.progress);
        assert!(transit.largest_step > 0.8, "{transit:?}");
        assert_eq!(measures.verdict(), Verdict::JumpCut);
        // The plain case: before, after.
        let plain = [
            switch_frame(0.0, 2, 0, false),
            switch_frame(50.0, 30, 0, false),
            switch_frame(66.0, 30, 0, false),
        ];
        assert_eq!(measure(&plain).verdict(), Verdict::JumpCut);
    }

    #[test]
    fn a_jump_in_two_steps_and_a_rush_of_frames_are_no_animation() {
        // The result, and a layout that settles a frame late.
        let late = [
            switch_frame(0.0, 2, 0, false),
            switch_frame(50.0, 16, 0, false),
            switch_frame(66.0, 30, 0, false),
        ];
        assert_eq!(measure(&late).verdict(), Verdict::JumpCut);
        // Positions on the way, all within a few milliseconds: nothing a
        // person sees move.
        let rush: Vec<Frame> = [2_u32, 9, 16, 23, 30]
            .into_iter()
            .enumerate()
            .map(|(index, knob)| switch_frame(index as f64 * 4.0, knob, 0, false))
            .collect();
        let measures = measure(&rush);
        assert!(measures.transit.expect("a way").between_frames >= MIN_BETWEEN_FRAMES);
        assert_eq!(measures.verdict(), Verdict::JumpCut);
    }

    #[test]
    fn something_that_changes_at_once_beside_an_animation_makes_it_a_jump_cut() {
        // The knob slides, and in the first frame of it a bar covers all
        // of the rectangle that was recorded but its first row: the
        // rectangle is the wrong one, and the verdict says that the
        // picture jumped, which it did.
        let mut frames = animated_switch(180.0, 16.7);
        for frame in frames.iter_mut().skip(3) {
            for pixel in frame.rgba.chunks_exact_mut(4).skip(40) {
                pixel[..3].copy_from_slice(&[90, 120, 110]);
            }
        }
        let measures = measure(&frames);
        assert!(
            measures.transit.expect("a way").largest_step > MAX_TRANSIT_STEP,
            "{:?}",
            measures.progress
        );
        assert_eq!(measures.verdict(), Verdict::JumpCut);
    }

    #[test]
    fn a_picture_that_comes_back_is_judged_by_its_frames() {
        // A bar grows and shrinks again, and a caret is left behind: the
        // first and the last frame differ by the caret only.
        let mut frames: Vec<Frame> = (0..=6)
            .chain((0..6).rev())
            .enumerate()
            .map(|(index, bar)| frame(index as f64 * 16.0, bar * 3))
            .collect();
        let last = frames.last_mut().expect("frames");
        last.rgba[..16].copy_from_slice(&[255; 16]);
        let measures = measure(&frames);
        assert!(measures.total.differs());
        assert_eq!(measures.transit, None);
        assert_eq!(measures.verdict(), Verdict::Animated);
        // The same in one step there and one step back is not.
        let mut blink = vec![frame(0.0, 0), frame(16.0, 18), frame(200.0, 0)];
        blink[2].rgba[..16].copy_from_slice(&[255; 16]);
        assert_eq!(measure(&blink).verdict(), Verdict::JumpCut);
        // And a recording in which nothing changed is still.
        assert_eq!(
            measure(&[frame(0.0, 4), frame(16.0, 4)]).verdict(),
            Verdict::Still
        );
    }

    #[test]
    fn a_frame_is_placed_on_the_way_between_the_two_pictures() {
        assert_eq!(progress(0.0, 1.0, 1.0), 0.0);
        assert_eq!(progress(1.0, 0.0, 1.0), 1.0);
        assert_eq!(progress(0.5, 0.5, 1.0), 0.5);
        // Something of its own beside the change moves it nowhere.
        assert_eq!(progress(0.2, 1.2, 1.0), 0.0);
        assert_eq!(progress(0.7, 0.7, 1.0), 0.5);
        // No way, no place on it.
        assert_eq!(progress(0.3, 0.3, 0.0), 0.0);
        // The way is read from the first frame that left to the first
        // that arrived.
        let way = transit(
            &[0.0, 0.05, 0.3, 0.6, 0.95, 1.0],
            &[0.0, 50.0, 66.0, 83.0, 100.0, 116.0],
        )
        .expect("a way");
        assert_eq!(way.between_frames, 2);
        assert_eq!((way.began_ms, way.ended_ms), (66.0, 100.0));
        assert!((way.largest_step - 0.35).abs() < 1e-9, "{way:?}");
        assert_eq!(transit(&[], &[]), None);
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

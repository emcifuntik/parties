//! What a recording of frames says: nothing moved, the picture jumped, or
//! it was animated.

use std::path::PathBuf;

use serde_json::Value;

/// The fewest frames that differ from their predecessor for a change to
/// count as animated. A press that changes the picture at once gives one
/// or two: the pressed look of the control, and the result.
pub const MIN_ANIMATED_FRAMES: usize = 5;
/// The largest part of all change one frame may carry in an animation.
pub const MAX_STEP_SHARE: f64 = 0.6;
/// The shortest an animation lasts, in milliseconds, from its first
/// changed frame to its last.
pub const MIN_ANIMATED_MS: f64 = 60.0;
/// The part of the pixels that must differ between the first and the
/// last frame for a press to have changed the picture.
pub const MIN_CHANGED_PIXELS: f64 = 0.000_02;

/// How the picture changed while it was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// No frame differs from its predecessor.
    Still,
    /// It changed in one step, or nearly.
    JumpCut,
    /// The change is spread over several frames.
    Animated,
}

/// What `frames_sheet` answered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// The contact sheet.
    pub sheet: PathBuf,
    pub frames: usize,
    pub changed_frames: usize,
    /// The largest step against the change from the first frame to the
    /// last.
    pub largest_step_share: Option<f64>,
    /// The largest step against the sum of all steps.
    pub largest_step_share_of_path: Option<f64>,
    /// The part of the pixels that differ between the first and the last
    /// frame.
    pub total_pixels: f64,
    pub first_change_ms: Option<f64>,
    pub last_change_ms: Option<f64>,
    /// Shortest, mean and longest time between frames from the first
    /// change on.
    pub frame_ms: Option<(f64, f64, f64)>,
    pub times_ms: Vec<f64>,
    pub changed: Vec<bool>,
}

impl Motion {
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let number = |name: &str| value[name].as_f64();
        Self {
            sheet: PathBuf::from(value["sheet"].as_str().unwrap_or_default()),
            frames: value["frames"].as_u64().unwrap_or(0) as usize,
            changed_frames: value["changed_frames"].as_u64().unwrap_or(0) as usize,
            largest_step_share: number("largest_step_share"),
            largest_step_share_of_path: number("largest_step_share_of_path"),
            total_pixels: number("total_pixels").unwrap_or(0.0),
            first_change_ms: number("first_change_ms"),
            last_change_ms: number("last_change_ms"),
            frame_ms: value["frame_ms"].as_object().and_then(|times| {
                Some((
                    times.get("min")?.as_f64()?,
                    times.get("avg")?.as_f64()?,
                    times.get("max")?.as_f64()?,
                ))
            }),
            times_ms: value["times_ms"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_f64)
                .collect(),
            changed: value["changed"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_bool)
                .collect(),
        }
    }

    /// How long the change took, from its first frame to its last.
    #[must_use]
    pub fn duration_ms(&self) -> f64 {
        match (self.first_change_ms, self.last_change_ms) {
            (Some(first), Some(last)) => last - first,
            _ => 0.0,
        }
    }

    /// Whether the last frame is another picture than the first.
    #[must_use]
    pub fn changed_the_picture(&self) -> bool {
        self.total_pixels >= MIN_CHANGED_PIXELS
    }

    #[must_use]
    pub fn verdict(&self) -> Verdict {
        if self.changed_frames == 0 {
            return Verdict::Still;
        }
        let spread = self
            .largest_step_share_of_path
            .is_some_and(|share| share <= MAX_STEP_SHARE);
        if self.changed_frames >= MIN_ANIMATED_FRAMES
            && spread
            && self.duration_ms() >= MIN_ANIMATED_MS
        {
            Verdict::Animated
        } else {
            Verdict::JumpCut
        }
    }

    /// The measures in a few words, for a report.
    #[must_use]
    pub fn summary(&self) -> String {
        let share = self.largest_step_share_of_path.map_or_else(
            || "none".to_owned(),
            |share| format!("{:.0} %", share * 100.0),
        );
        let pace = self.frame_ms.map_or_else(String::new, |(min, avg, max)| {
            format!(", frame times {min:.0}/{avg:.0}/{max:.0} ms (min/avg/max)")
        });
        format!(
            "{} of {} frames differ from the one before, over {:.0} ms; the largest step carries {share} of the change{pace}",
            self.changed_frames,
            self.frames,
            self.duration_ms()
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn one_frame_that_carries_the_change_is_a_jump_cut() {
        let motion = Motion::from_json(&json!({
            "sheet": "out/a.png", "frames": 3, "changed_frames": 1,
            "largest_step_share": 1.0, "largest_step_share_of_path": 1.0,
            "total_pixels": 0.01, "first_change_ms": 40.0, "last_change_ms": 40.0,
            "frame_ms": {"min": 7.0, "avg": 7.0, "max": 7.0},
            "times_ms": [0.0, 40.0, 47.0], "changed": [false, true, false],
        }));
        assert_eq!(motion.verdict(), Verdict::JumpCut);
        assert!(motion.changed_the_picture());
        assert_eq!(motion.frame_ms, Some((7.0, 7.0, 7.0)));
        assert!(
            motion.summary().contains("1 of 3 frames"),
            "{}",
            motion.summary()
        );
    }

    #[test]
    fn a_change_spread_over_frames_and_time_is_animated() {
        let mut value = json!({
            "frames": 14, "changed_frames": 12, "largest_step_share": 0.2,
            "largest_step_share_of_path": 0.18, "total_pixels": 0.02,
            "first_change_ms": 20.0, "last_change_ms": 200.0,
        });
        assert_eq!(Motion::from_json(&value).verdict(), Verdict::Animated);
        // The same frames within a few milliseconds are no animation a
        // person sees.
        value["last_change_ms"] = json!(30.0);
        assert_eq!(Motion::from_json(&value).verdict(), Verdict::JumpCut);
        // A pressed look, the result and a caret: three frames, most of
        // the change in one.
        let press = json!({
            "frames": 4, "changed_frames": 3, "largest_step_share_of_path": 0.9,
            "total_pixels": 0.2, "first_change_ms": 10.0, "last_change_ms": 300.0,
        });
        assert_eq!(Motion::from_json(&press).verdict(), Verdict::JumpCut);
    }

    #[test]
    fn no_changed_frame_is_still() {
        let motion =
            Motion::from_json(&json!({"frames": 2, "changed_frames": 0, "total_pixels": 0.0}));
        assert_eq!(motion.verdict(), Verdict::Still);
        assert!(!motion.changed_the_picture());
        assert_eq!(motion.duration_ms(), 0.0);
    }
}

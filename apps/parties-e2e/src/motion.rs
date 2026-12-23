//! What a recording of frames says: nothing moved, the picture jumped, or
//! it was animated.
//!
//! The verdict is made where the frames are, in the client
//! (`parties_ui::mcp::sheet`, with tests on pictures of a switch that
//! slides and of one that jumps): `frames_sheet` answers with it and with
//! the numbers it is made of. Here it is read and put into words.
//!
//! The rule, in short. Each frame is placed on the way from the first
//! picture to the last, 0 to 1. An animation has frames *between* the two
//! pictures (at least two, none of which covers more than 0.7 of the
//! way, over at least 40 ms); a jump cut has none, however many frames
//! changed around it (a pressed look, a pointer, a caret). Counting the
//! frames that differ, as this runner did at first, called a jump behind
//! a pressed look an animation when there were five of them, and an
//! animation at thirty frames a second a jump. What is recorded matters
//! as much: something else that changes at once in the same rectangle
//! (a bar that comes over the row) makes a jump cut of an animation, so a
//! control is recorded by its own rectangle.

use std::path::PathBuf;

use serde_json::Value;

/// The part of the pixels that must differ between the first and the
/// last frame for a press to have changed the picture.
pub const MIN_CHANGED_PIXELS: f64 = 0.000_02;

/// How the picture changed while it was recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Verdict {
    /// No frame differs from its predecessor.
    #[default]
    Still,
    /// It changed at once: no frame shows it on its way.
    JumpCut,
    /// The change is spread over frames and time.
    Animated,
}

/// The way from the first picture to the last, as the client read it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transit {
    /// The frames that show a picture between the first and the last.
    pub between_frames: usize,
    /// The most of the way one frame covered, 0 to 1.
    pub largest_step: f64,
    /// How long the way took, in milliseconds, as the client times it:
    /// from the first frame that left the first picture to the first
    /// that shows the last, and one frame of the way more.
    pub took_ms: f64,
}

/// What `frames_sheet` answered.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Motion {
    /// The contact sheet.
    pub sheet: PathBuf,
    pub frames: usize,
    pub changed_frames: usize,
    pub verdict: Verdict,
    /// `None` when the picture ended where it began: the frames were
    /// counted instead.
    pub transit: Option<Transit>,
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
    /// Why the recording ended: "idle" (the window came to rest),
    /// "frames" (it had as many as were asked for), "timeout", "limit"
    /// (the memory of a recording), "closed".
    pub ended_by: String,
    /// The frames the window drew while it was recorded, when the runner
    /// counted them.
    pub drawn: Option<u64>,
}

/// From how many frames drawn on a recording is asked whether it saw
/// them.
const UNSEEN_FROM: u64 = 16;

/// The fewest frames between the first picture and the last, and the
/// shortest they take, for a jump cut to count as one beside an
/// animation ([`Motion::mixed`]): what the toolkit's verdict asks of an
/// animation.
const MIXED_BETWEEN_FRAMES: usize = 2;
const MIXED_MS: f64 = 40.0;

impl Motion {
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let number = |name: &str| value[name].as_f64();
        Self {
            sheet: PathBuf::from(value["sheet"].as_str().unwrap_or_default()),
            frames: value["frames"].as_u64().unwrap_or(0) as usize,
            changed_frames: value["changed_frames"].as_u64().unwrap_or(0) as usize,
            verdict: match value["verdict"].as_str() {
                Some("animated") => Verdict::Animated,
                Some("jump_cut") => Verdict::JumpCut,
                _ => Verdict::Still,
            },
            transit: value["transit"].as_object().and_then(|transit| {
                Some(Transit {
                    between_frames: transit.get("between_frames")?.as_u64()? as usize,
                    largest_step: transit.get("largest_step")?.as_f64()?,
                    took_ms: transit.get("took_ms")?.as_f64()?,
                })
            }),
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
            ended_by: value["ended_by"].as_str().unwrap_or_default().to_owned(),
            drawn: None,
        }
    }

    /// Whether the recording missed what the window showed: the window
    /// drew many frames and the recording kept less than a third of
    /// them.
    ///
    /// The toolkit takes the picture of a frame only when it lays the
    /// window out and paints it anew. While a live picture shows (a
    /// camera preview, a stream, the own preview of a share) it draws
    /// from the list it kept, and of those frames a recording gets none,
    /// nor of what changes around the picture meanwhile. Such a
    /// recording says nothing about motion, in either direction.
    #[must_use]
    pub fn unseen(&self) -> Option<String> {
        let drawn = self.drawn?;
        (drawn >= UNSEEN_FROM && (self.frames as u64) * 3 < drawn).then(|| {
            format!(
                "the recording kept {} of the {drawn} frames the window drew: the toolkit takes no picture of \
                 the frames of a window that shows a live picture",
                self.frames
            )
        })
    }

    /// Whether the recording holds an animation and, beside it, one frame
    /// that carries most of the change: frames lie between the first
    /// picture and the last for long enough, and only the size of one
    /// step makes it a jump cut. A recording of a whole window is like
    /// that when what was pressed changes at once and something else
    /// fades in: which of the two jumped cannot be told from it.
    #[must_use]
    pub fn mixed(&self) -> bool {
        self.verdict == Verdict::JumpCut
            && self.transit.is_some_and(|transit| {
                transit.between_frames >= MIXED_BETWEEN_FRAMES && transit.took_ms >= MIXED_MS
            })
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
    pub const fn verdict(&self) -> Verdict {
        self.verdict
    }

    /// The measures in a few words, for a report.
    #[must_use]
    pub fn summary(&self) -> String {
        let way = match self.transit {
            Some(transit) => format!(
                "{} frames show a picture between the first and the last, over {:.0} ms, and the largest step covers {:.0} % of the way",
                transit.between_frames,
                transit.took_ms,
                transit.largest_step * 100.0
            ),
            None => format!(
                "the picture ends where it began; the largest step carries {} of all change",
                self.largest_step_share_of_path.map_or_else(
                    || "none".to_owned(),
                    |share| format!("{:.0} %", share * 100.0),
                )
            ),
        };
        let pace = self.frame_ms.map_or_else(String::new, |(min, avg, max)| {
            format!(", frame times {min:.0}/{avg:.0}/{max:.0} ms (min/avg/max)")
        });
        let ended = match self.ended_by.as_str() {
            "" | "idle" => String::new(),
            other => format!("; the recording ended by {other}"),
        };
        format!(
            "{way}; {} of {} frames differ from the one before, over {:.0} ms{pace}{ended}",
            self.changed_frames,
            self.frames,
            self.duration_ms()
        )
    }
}

/// What the toolkit said about its own animations at one moment after a
/// change was set off: one look of a watch ([`watched`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// Milliseconds since the change was set off.
    pub at_ms: f64,
    /// An animation or a transition runs (`window.animating` of
    /// `app_state`).
    pub animating: bool,
    /// The element that goes is still in the window, or the one that
    /// comes is there already.
    pub there: bool,
}

/// The shortest an animation runs to be one: the fastest of the client
/// takes 140 ms.
pub const MIN_WATCHED_MS: f64 = 60.0;

/// The verdict for a window that cannot be recorded frame by frame,
/// from looks at the toolkit's own animations while an element came or
/// went (`comes` says which): animated when an animation ran for
/// [`MIN_WATCHED_MS`] or more and the element changed during it or at
/// its end; a jump cut when the element changed with no animation
/// around it; still when it never changed.
///
/// This is weaker than a recording: it says that the toolkit animated
/// something while the element changed, not what the frames showed. It
/// tells a fade from a cut all the same, since a cut runs no animation.
#[must_use]
pub fn watched(looks: &[Look], comes: bool) -> (Verdict, f64) {
    let Some(changed) = looks.iter().position(|look| look.there == comes) else {
        return (Verdict::Still, 0.0);
    };
    // The run of animation that holds the change, or ends right at it.
    let mut began = None;
    let mut ran = 0.0_f64;
    for (index, look) in looks.iter().enumerate() {
        if look.animating {
            let start = *began.get_or_insert(look.at_ms);
            if index + 1 >= changed.saturating_sub(1) {
                ran = ran.max(look.at_ms - start);
            }
        } else {
            if index > changed {
                break;
            }
            began = None;
        }
    }
    if ran >= MIN_WATCHED_MS {
        (Verdict::Animated, ran)
    } else {
        (Verdict::JumpCut, ran)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn looks(spec: &[(f64, bool, bool)]) -> Vec<Look> {
        spec.iter()
            .map(|&(at_ms, animating, there)| Look {
                at_ms,
                animating,
                there,
            })
            .collect()
    }

    #[test]
    fn a_fade_and_a_cut_are_told_apart_without_frames() {
        // A bar that fades for 240 ms and is then taken out of the tree.
        let fade = looks(&[
            (0.0, false, true),
            (15.0, true, true),
            (60.0, true, true),
            (130.0, true, true),
            (250.0, true, true),
            (265.0, false, false),
            (280.0, false, false),
        ]);
        let (verdict, ran) = watched(&fade, false);
        assert_eq!(verdict, Verdict::Animated);
        assert!((ran - 235.0).abs() < 1.0, "{ran}");
        // The same bar taken out at once.
        let cut = looks(&[
            (0.0, false, true),
            (15.0, false, false),
            (30.0, false, false),
        ]);
        assert_eq!(watched(&cut, false).0, Verdict::JumpCut);
        // An animation of something else, long before the bar goes at
        // once, does not make the cut a fade.
        let unrelated = looks(&[
            (0.0, true, true),
            (100.0, true, true),
            (120.0, false, true),
            (900.0, false, true),
            (915.0, false, false),
        ]);
        assert_eq!(watched(&unrelated, false).0, Verdict::JumpCut);
        // A bar that comes: there from the first frame of its fade.
        let comes = looks(&[
            (0.0, false, false),
            (14.0, true, true),
            (90.0, true, true),
            (170.0, true, true),
            (190.0, false, true),
        ]);
        assert_eq!(watched(&comes, true).0, Verdict::Animated);
        // Nothing happened at all.
        let nothing = looks(&[(0.0, false, true), (500.0, false, true)]);
        assert_eq!(watched(&nothing, false).0, Verdict::Still);
    }

    #[test]
    fn a_jump_beside_an_animation_is_told_from_a_jump_alone() {
        let jump = |between_frames, took_ms| Motion {
            verdict: Verdict::JumpCut,
            transit: Some(Transit {
                between_frames,
                largest_step: 0.8,
                took_ms,
            }),
            ..Motion::default()
        };
        // A picture that changes at once while a notice fades in.
        assert!(jump(5, 60.0).mixed());
        // A cut, and a cut that settles a frame late.
        assert!(!jump(0, 0.0).mixed());
        assert!(!jump(1, 13.0).mixed());
        // An animation is not a jump at all.
        let animated = Motion {
            verdict: Verdict::Animated,
            ..jump(5, 60.0)
        };
        assert!(!animated.mixed());
    }

    #[test]
    fn a_recording_that_missed_the_frames_says_so() {
        let mut motion = Motion {
            frames: 3,
            drawn: Some(140),
            ..Motion::default()
        };
        assert!(
            motion
                .unseen()
                .is_some_and(|said| said.contains("3 of the 140"))
        );
        // A recording that kept what was drawn, and a short one.
        motion.frames = 60;
        assert_eq!(motion.unseen(), None);
        motion.frames = 3;
        motion.drawn = Some(9);
        assert_eq!(motion.unseen(), None);
        motion.drawn = None;
        assert_eq!(motion.unseen(), None);
    }

    #[test]
    fn the_verdict_and_its_numbers_are_read_from_what_the_client_answered() {
        let motion = Motion::from_json(&json!({
            "sheet": "out/a.png", "frames": 7, "changed_frames": 5,
            "verdict": "jump_cut",
            "transit": {"between_frames": 0, "largest_step": 0.97, "began_ms": 72.0, "ended_ms": 72.0, "took_ms": 0.0},
            "largest_step_share_of_path": 0.55,
            "total_pixels": 0.01, "first_change_ms": 40.0, "last_change_ms": 416.0,
            "frame_ms": {"min": 7.0, "avg": 60.0, "max": 312.0},
            "times_ms": [0.0, 40.0, 47.0], "changed": [false, true, false],
            "ended_by": "idle",
        }));
        // Five frames changed, over 376 ms, none with more than 55 % of
        // the change: what counting frames called an animation. No frame
        // is between the two pictures, and that is what decides.
        assert_eq!(motion.verdict(), Verdict::JumpCut);
        assert!(motion.changed_the_picture());
        assert_eq!(motion.frame_ms, Some((7.0, 60.0, 312.0)));
        let summary = motion.summary();
        assert!(
            summary.starts_with("0 frames show a picture between the first and the last, over 0 ms, and the largest step covers 97 % of the way; 5 of 7 frames differ"),
            "{summary}"
        );
        assert!(!summary.contains("ended by"), "{summary}");
    }

    #[test]
    fn an_animation_is_told_with_its_way() {
        let motion = Motion::from_json(&json!({
            "frames": 14, "changed_frames": 12, "verdict": "animated",
            "transit": {
                "between_frames": 6, "largest_step": 0.31,
                "began_ms": 33.0, "ended_ms": 150.0, "took_ms": 133.7
            },
            "total_pixels": 0.02, "first_change_ms": 20.0, "last_change_ms": 200.0,
            "ended_by": "frames",
        }));
        assert_eq!(motion.verdict(), Verdict::Animated);
        assert_eq!(
            motion.transit,
            Some(Transit {
                between_frames: 6,
                largest_step: 0.31,
                took_ms: 133.7
            })
        );
        let summary = motion.summary();
        assert!(
            summary.contains("6 frames show a picture between"),
            "{summary}"
        );
        assert!(
            summary.ends_with("the recording ended by frames"),
            "{summary}"
        );
    }

    #[test]
    fn no_changed_frame_is_still_and_a_picture_that_came_back_has_no_way() {
        let motion =
            Motion::from_json(&json!({"frames": 2, "changed_frames": 0, "total_pixels": 0.0}));
        assert_eq!(motion.verdict(), Verdict::Still);
        assert!(!motion.changed_the_picture());
        assert_eq!(motion.duration_ms(), 0.0);
        let pulse = Motion::from_json(&json!({
            "frames": 12, "changed_frames": 10, "verdict": "animated", "transit": null,
            "largest_step_share_of_path": 0.2, "total_pixels": 0.0,
        }));
        assert_eq!(pulse.transit, None);
        assert!(
            pulse.summary().contains("ends where it began"),
            "{}",
            pulse.summary()
        );
    }
}

//! The layout audit: what a laid-out window must not do.
//!
//! It reads the tree `layout_tree` answers with and looks for what a
//! person would call broken at a glance:
//!
//! | Rule | What it finds |
//! |---|---|
//! | [`Rule::OutsideWindow`] | A text, an icon, an input or an element with an id that reaches out of the window and is in nothing that scrolls |
//! | [`Rule::TextOverflow`] | A text that reaches out of the box it is in |
//! | [`Rule::TextCut`] | A single line of text that got far less width than its length needs: cut off, or ended in an ellipsis. Not a text of the class [`EXCERPT`], which is cut by design |
//! | [`Rule::TextSpaced`] | A single line of text far wider than its length needs: letters set apart |
//! | [`Rule::TextCollapsed`] | A text that got no room at all |
//! | [`Rule::Overlap`] | Two elements of a row or a column that cover each other |
//!
//! The toolkit does not say how wide a text would like to be, so the two
//! rules about the width of a text are estimates: the window's own short
//! texts say how high a line is, its other single lines say how wide a
//! character of a line that high usually is ([`TextScale`]), and a text
//! is reported when it is far from that. "Far" is generous
//! ([`CUT_BELOW`], [`SPACED_ABOVE`]): a text that lost its last two
//! letters is not found, a text that lost half of itself is.

use crate::tree::{Layout, Node, Rect};

/// How far an element may reach out of where it should be before it is
/// reported, in screenshot pixels: rounding, and the hairline of a border.
pub const TOLERANCE: f32 = 1.5;
/// How far a text may reach below or above its box: a line box is higher
/// than the letters in it.
pub const TEXT_VERTICAL_TOLERANCE: f32 = 4.0;
/// A text is reported as cut when it got less than this part of the
/// width its length usually takes.
pub const CUT_BELOW: f32 = 0.6;
/// A text is reported as set apart when it got more than this many times
/// the width its length usually takes.
pub const SPACED_ABOVE: f32 = 1.5;
/// And below this many times: a text that got several times the room of
/// its letters was given the width of its box, and nothing is said about
/// its letters. The rule is for text with letters outside ASCII only:
/// that is where a font that stands in for the missing letters sets them
/// apart, and a text in plain Latin letters that is this wide was given
/// its width.
pub const SPACED_BELOW: f32 = 2.6;
/// The width of a character against the height of its line, where the
/// window has too few texts to say.
pub const DEFAULT_CHARACTER_WIDTH: f32 = 0.37;
/// The shortest text the two width rules judge, in characters: below it
/// one wide or narrow letter decides.
pub const MIN_JUDGED_CHARACTERS: usize = 6;

/// The class of a text that is the start of something shown whole
/// somewhere else (the message a reply answers, the note of a stream
/// tile, a line of the pinned messages): one line that ends in an
/// ellipsis wherever its row ends. The client marks it so
/// (`theme::typography::EXCERPT_CLASS`), and [`Rule::TextCut`] leaves it
/// alone.
pub const EXCERPT: &str = "excerpt";

/// What a finding is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Rule {
    OutsideWindow,
    TextOverflow,
    TextCut,
    TextSpaced,
    TextCollapsed,
    Overlap,
}

impl Rule {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::OutsideWindow => "outside the window",
            Self::TextOverflow => "text out of its box",
            Self::TextCut => "text cut",
            Self::TextSpaced => "text set apart",
            Self::TextCollapsed => "text without room",
            Self::Overlap => "overlap",
        }
    }
}

/// One thing the audit found.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    pub rule: Rule,
    /// The element, as a report names it.
    pub element: String,
    /// The id of the element or of the nearest one above it that has one.
    pub owner: Option<String>,
    pub detail: String,
    /// Where it is, for a picture of it.
    pub rect: Rect,
}

impl Finding {
    /// One line for a report.
    #[must_use]
    pub fn line(&self) -> String {
        let place = self
            .owner
            .as_deref()
            .map_or_else(String::new, |owner| format!(" in #{owner}"));
        format!(
            "{}: {}{place}: {}",
            self.rule.name(),
            self.element,
            self.detail
        )
    }
}

/// What an audit leaves alone.
#[derive(Clone, Debug, Default)]
pub struct Options<'a> {
    /// Ids whose element and everything in it is not judged.
    pub ignore: &'a [&'a str],
}

/// Ids of elements that are larger than the window by design: what dims
/// or tints it.
const BACKDROPS: [&str; 3] = ["backdrop", "dialog-scrim", "profile-card-outside"];

fn is_text(node: &Node) -> bool {
    node.tag == "Text"
        && node
            .text
            .as_deref()
            .is_some_and(|text| !text.trim().is_empty())
}

/// What a person sees of an element by itself: a text, an icon, an input.
fn is_content(node: &Node) -> bool {
    is_text(node) || matches!(node.tag.as_str(), "Svg" | "TextInput" | "Image" | "Picture")
}

/// What only takes room.
fn is_filler(node: &Node) -> bool {
    matches!(node.tag.as_str(), "Rect" | "Spacer" | "Node")
}

/// How wide the characters of a window's single lines are.
#[derive(Clone, Debug, PartialEq)]
pub struct TextScale {
    /// The heights a single line has, rounded.
    pub line_heights: Vec<i32>,
    /// The width of a character against the height of its line.
    pub character_width: f32,
}

/// A text the width rules cannot judge: its characters are not of one
/// width class (emoji, CJK).
fn judgeable(text: &str) -> bool {
    text.chars().all(|character| {
        (character as u32) < 0x2000 || ('\u{2010}'..='\u{2027}').contains(&character)
    })
}

fn characters(text: &str) -> usize {
    text.chars().count()
}

impl TextScale {
    /// Reads the scale off the texts of `layout`.
    #[must_use]
    pub fn of(layout: &Layout) -> Self {
        // A short word cannot wrap: its height is the height of a line.
        let mut line_heights: Vec<i32> = layout
            .nodes
            .iter()
            .filter(|node| is_text(node) && !node.dropped && node.rect.h > 0.5)
            .filter(|node| {
                let text = node.text.as_deref().unwrap_or_default();
                characters(text) <= 10 && !text.contains(char::is_whitespace)
            })
            .map(|node| node.rect.h.round() as i32)
            .collect();
        line_heights.sort_unstable();
        line_heights.dedup();
        let mut scale = Self {
            line_heights,
            character_width: DEFAULT_CHARACTER_WIDTH,
        };
        let mut widths: Vec<f32> = layout
            .nodes
            .iter()
            // An excerpt is cut by design: it says nothing about how wide
            // a character is.
            .filter(|node| is_text(node) && !node.dropped && !node.has_class(EXCERPT))
            .filter_map(|node| {
                let text = node.text.as_deref()?;
                let count = characters(text);
                (count >= 8 && judgeable(text) && scale.lines(node, count) == Some(1))
                    .then(|| node.rect.w / (node.rect.h * count as f32))
            })
            .collect();
        if widths.len() >= 5 {
            widths.sort_by(f32::total_cmp);
            scale.character_width = widths[widths.len() / 2];
        }
        scale
    }

    fn is_line_height(&self, height: f32) -> bool {
        self.line_heights
            .iter()
            .any(|line| (*line as f32 - height).abs() <= 1.0)
    }

    /// How many lines the text of `node` takes, as far as its box says:
    /// one when it is as high as a line and no number of shorter lines
    /// explains its width as well; `None` when its height is no known
    /// number of lines.
    fn lines(&self, node: &Node, count: usize) -> Option<u32> {
        let (width, height) = (node.rect.w, node.rect.h);
        if node.text.as_deref().is_some_and(|text| text.contains('\n')) {
            return None;
        }
        // A text of several lines is about as wide as its characters
        // spread over them take.
        for lines in 2..=8_u32 {
            let line = height / lines as f32;
            if !self.is_line_height(line) {
                continue;
            }
            let needed = self.character_width * line * count as f32;
            if needed / lines as f32 <= width * 1.5 && needed >= width * 0.9 {
                return Some(lines);
            }
        }
        self.is_line_height(height).then_some(1)
    }

    /// The width a single line of `count` characters usually takes at
    /// `height`.
    fn usual_width(&self, height: f32, count: usize) -> f32 {
        self.character_width * height * count as f32
    }
}

/// Whether a text is as wide as the box it is in, or as a text beside
/// it: a text that was given the width of its box (one that may wrap)
/// rather than the width of its letters. How its letters are set cannot
/// be told from such a width.
fn fills_its_box(layout: &Layout, node: &Node) -> bool {
    let Some(parent) = layout.parent(node) else {
        return false;
    };
    if (parent.rect.w - node.rect.w).abs() <= 2.0 * TOLERANCE {
        return true;
    }
    // Another text of the window with other words, at the same place
    // from the left and exactly as wide: the rows of a menu, the lines
    // of a list. Widths that follow the letters do not agree like that.
    layout.nodes.iter().any(|other| {
        other.index != node.index
            && other.text.is_some()
            && other.text != node.text
            && other.rect.w > 1.0
            && (other.rect.w - node.rect.w).abs() <= 1.0
            && (other.rect.x - node.rect.x).abs() <= 1.0
    })
}

/// Audits `layout`.
#[must_use]
pub fn audit(layout: &Layout, options: &Options<'_>) -> Vec<Finding> {
    let window = layout.window();
    let scale = TextScale::of(layout);
    let mut findings = Vec::new();
    let mut skip_below: Option<usize> = None;
    for node in &layout.nodes {
        if let Some(depth) = skip_below {
            if node.depth > depth {
                continue;
            }
            skip_below = None;
        }
        if node
            .id
            .as_deref()
            .is_some_and(|id| options.ignore.contains(&id))
        {
            skip_below = Some(node.depth);
            continue;
        }
        if node.dropped {
            // Dropped from its line on purpose, with everything in it.
            skip_below = Some(node.depth);
            continue;
        }
        let finding = |rule, detail: String| Finding {
            rule,
            element: node.label(),
            owner: layout
                .owner(node)
                .and_then(|owner| owner.id.clone())
                .filter(|owner| node.id.as_ref() != Some(owner)),
            detail,
            rect: node.rect,
        };
        let scrolls = layout.ancestors(node).any(Node::is_scroll);

        // Out of the window, with nothing that would scroll it back.
        let judged = is_content(node)
            || node
                .id
                .as_deref()
                .is_some_and(|id| !is_filler(node) && !BACKDROPS.contains(&id));
        if judged && !scrolls && node.rect.area() > 0.0 {
            let out = node.rect.outside(&window);
            if out.iter().any(|side| *side > TOLERANCE) {
                findings.push(finding(
                    Rule::OutsideWindow,
                    format!(
                        "reaches {} out of the window of {:.0}x{:.0} (it is at {:.0},{:.0}, {:.0}x{:.0})",
                        sides(out),
                        window.w,
                        window.h,
                        node.rect.x,
                        node.rect.y,
                        node.rect.w,
                        node.rect.h
                    ),
                ));
            }
        }

        if is_text(node) {
            let text = node.text.as_deref().unwrap_or_default();
            let count = characters(text);
            if node.rect.w < 1.0 || node.rect.h < 1.0 {
                findings.push(finding(
                    Rule::TextCollapsed,
                    format!("got {:.0}x{:.0} pixels", node.rect.w, node.rect.h),
                ));
                continue;
            }
            // Out of the box it is in.
            if let Some(parent) = layout
                .parent(node)
                .filter(|parent| !parent.is_scroll() && parent.rect.w > 0.5 && parent.rect.h > 0.5)
            {
                let out = node.rect.outside(&parent.rect);
                if out[0] > TOLERANCE
                    || out[2] > TOLERANCE
                    || out[1] > TEXT_VERTICAL_TOLERANCE
                    || out[3] > TEXT_VERTICAL_TOLERANCE
                {
                    findings.push(finding(
                        Rule::TextOverflow,
                        format!(
                            "reaches {} out of its box of {:.0}x{:.0}",
                            sides(out),
                            parent.rect.w,
                            parent.rect.h
                        ),
                    ));
                }
            }
            // Far narrower or far wider than its length needs.
            if count >= MIN_JUDGED_CHARACTERS
                && judgeable(text)
                && scale.lines(node, count) == Some(1)
            {
                let usual = scale.usual_width(node.rect.h, count);
                let part = node.rect.w / usual;
                // An excerpt is cut by design, and marked so.
                if part < CUT_BELOW && !node.has_class(EXCERPT) {
                    findings.push(finding(
                        Rule::TextCut,
                        format!(
                            "{count} characters got {:.0} pixels, where a line this high usually takes about {usual:.0}: it is cut off or ends in an ellipsis",
                            node.rect.w
                        ),
                    ));
                } else if part > SPACED_ABOVE
                    && part < SPACED_BELOW
                    && !text.is_ascii()
                    && !fills_its_box(layout, node)
                {
                    findings.push(finding(
                        Rule::TextSpaced,
                        format!(
                            "{count} characters take {:.0} pixels, where a line this high usually takes about {usual:.0}: the letters stand apart",
                            node.rect.w
                        ),
                    ));
                }
            }
        }

        // Two elements of one row or column that cover each other.
        if matches!(node.tag.as_str(), "Row" | "Column") {
            let children: Vec<&Node> = layout
                .children(node)
                .filter(|child| !is_filler(child) && !child.dropped && child.rect.area() > 4.0)
                .collect();
            for (index, first) in children.iter().enumerate() {
                for second in &children[index + 1..] {
                    let shared = first.rect.intersection(&second.rect);
                    if shared.w > 2.0 && shared.h > 2.0 {
                        findings.push(Finding {
                            rule: Rule::Overlap,
                            element: format!("{} and {}", first.label(), second.label()),
                            owner: layout.owner(node).and_then(|owner| owner.id.clone()),
                            detail: format!(
                                "cover each other by {:.0}x{:.0} pixels in a {}",
                                shared.w,
                                shared.h,
                                node.tag.to_lowercase()
                            ),
                            rect: shared,
                        });
                    }
                }
            }
        }
    }
    findings
}

/// "12 px right and 3 px below".
fn sides(out: [f32; 4]) -> String {
    let names = ["left", "above", "right", "below"];
    let parts: Vec<String> = out
        .iter()
        .zip(names)
        .filter(|(side, _)| **side > 0.5)
        .map(|(side, name)| format!("{side:.0} px {name}"))
        .collect();
    if parts.is_empty() {
        "nowhere".to_owned()
    } else {
        parts.join(" and ")
    }
}

/// What scrolls in a window: each scrolling element with what is in it,
/// and whether that is more than it shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Scroller {
    pub label: String,
    pub rect: Rect,
    /// How much higher its content is than itself, in pixels.
    pub hidden: f32,
    /// The index of its first child, whose place tells whether a wheel
    /// moved it.
    pub content: Option<usize>,
}

/// The scrolling elements of `layout` that a person can reach.
#[must_use]
pub fn scrollers(layout: &Layout) -> Vec<Scroller> {
    layout
        .nodes
        .iter()
        .filter(|node| node.tag == "ScrollVertical" && layout.visible_part(node).area() > 16.0)
        .map(|node| {
            let content: Vec<&Node> = layout.children(node).collect();
            let top = content
                .iter()
                .map(|child| child.rect.y)
                .fold(f32::INFINITY, f32::min);
            let bottom = content
                .iter()
                .map(|child| child.rect.bottom())
                .fold(f32::NEG_INFINITY, f32::max);
            Scroller {
                label: node.label(),
                rect: node.rect,
                hidden: if content.is_empty() {
                    0.0
                } else {
                    (bottom - top - node.rect.h).max(0.0)
                },
                content: content.first().map(|child| child.index),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn node(index: usize, parent: Option<usize>, depth: usize, tag: &str, rect: [f32; 4]) -> Value {
        json!({"i": index, "p": parent, "d": depth, "tag": tag,
               "x": rect[0], "y": rect[1], "w": rect[2], "h": rect[3]})
    }

    fn text(index: usize, parent: usize, depth: usize, content: &str, rect: [f32; 4]) -> Value {
        let mut value = node(index, Some(parent), depth, "Text", rect);
        value["text"] = json!(content);
        value
    }

    /// A window of 800 by 600 with enough ordinary lines of text for the
    /// scale: lines 20 high, characters 8 wide.
    fn window(extra: Vec<Value>) -> Layout {
        let mut nodes = vec![node(0, None, 0, "Column", [0.0, 0.0, 800.0, 600.0])];
        let words = [
            "Settings",
            "Voice and audio",
            "Video and sharing",
            "Appearance",
            "Noise suppression",
            "Echo cancellation",
            "Input device",
        ];
        for (line, word) in words.iter().enumerate() {
            let width = word.chars().count() as f32 * 8.0;
            nodes.push(text(
                nodes.len(),
                0,
                1,
                word,
                [10.0, 10.0 + line as f32 * 24.0, width, 20.0],
            ));
        }
        let first = nodes.len();
        for (offset, mut value) in extra.into_iter().enumerate() {
            value["i"] = json!(first + offset);
            nodes.push(value);
        }
        Layout::from_json(
            &json!({"scale_factor": 1.0, "width": 800.0, "height": 600.0, "nodes": nodes}),
        )
    }

    fn rules(layout: &Layout) -> Vec<Rule> {
        audit(layout, &Options::default())
            .into_iter()
            .map(|finding| finding.rule)
            .collect()
    }

    #[test]
    fn an_ordinary_window_has_no_findings() {
        let layout = window(vec![
            // Two lines of 20: a paragraph that wrapped.
            text(
                0,
                0,
                1,
                "A join code names the party's address and key. Ask a member for one.",
                [10.0, 300.0, 300.0, 40.0],
            ),
            // A short word is never judged by its width.
            text(0, 0, 1, "Mic", [10.0, 400.0, 40.0, 20.0]),
        ]);
        let scale = TextScale::of(&layout);
        assert_eq!(scale.line_heights, [20]);
        assert!((scale.character_width - 0.4).abs() < 0.001);
        assert_eq!(audit(&layout, &Options::default()), []);
    }

    #[test]
    fn a_text_far_narrower_than_its_length_is_cut() {
        let layout = window(vec![text(
            0,
            0,
            1,
            "60 frames per second",
            [10.0, 300.0, 60.0, 20.0],
        )]);
        assert_eq!(rules(&layout), [Rule::TextCut]);
        let finding = &audit(&layout, &Options::default())[0];
        assert!(
            finding.line().contains("20 characters got 60 pixels"),
            "{}",
            finding.line()
        );
    }

    #[test]
    fn an_excerpt_is_cut_by_design() {
        let mut excerpt = text(
            0,
            0,
            1,
            "The start of a long message that goes on",
            [10.0, 300.0, 90.0, 20.0],
        );
        assert_eq!(rules(&window(vec![excerpt.clone()])), [Rule::TextCut]);
        excerpt["cls"] = json!([EXCERPT]);
        assert_eq!(rules(&window(vec![excerpt])), []);
    }

    #[test]
    fn a_text_far_wider_than_its_length_is_set_apart() {
        // Nine Cyrillic letters that take the room of eighteen.
        let layout = window(vec![text(0, 0, 1, "Общий чат", [10.0, 300.0, 140.0, 20.0])]);
        assert_eq!(rules(&layout), [Rule::TextSpaced]);
        // Far more room than letters set apart take is a text that was
        // given the width of its box.
        let layout = window(vec![text(0, 0, 1, "Общий чат", [10.0, 300.0, 200.0, 20.0])]);
        assert_eq!(rules(&layout), []);
        // Letters of ASCII are not set apart by the fault this looks for.
        let layout = window(vec![text(0, 0, 1, "Main room", [10.0, 300.0, 140.0, 20.0])]);
        assert_eq!(rules(&layout), []);
        // The same letters at their usual width are fine.
        let layout = window(vec![text(0, 0, 1, "Общий чат", [10.0, 300.0, 80.0, 20.0])]);
        assert_eq!(rules(&layout), []);
        // Emoji are wider than letters and are not judged.
        let layout = window(vec![text(
            0,
            0,
            1,
            "🎉🎉🎉🎉🎉🎉",
            [10.0, 300.0, 160.0, 20.0],
        )]);
        assert_eq!(rules(&layout), []);
    }

    #[test]
    fn what_leaves_the_window_is_found_unless_it_scrolls() {
        let mut button = node(0, Some(0), 1, "Row", [700.0, 300.0, 140.0, 40.0]);
        button["id"] = json!("save");
        let layout = window(vec![button]);
        let findings = audit(&layout, &Options::default());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].rule, Rule::OutsideWindow);
        assert!(
            findings[0].detail.contains("40 px right"),
            "{}",
            findings[0].detail
        );
        // Ignored by its id.
        assert_eq!(audit(&layout, &Options { ignore: &["save"] }), []);

        // The same button in a list that scrolls is content to scroll to.
        let mut button = node(0, Some(8), 2, "Row", [10.0, 700.0, 140.0, 40.0]);
        button["id"] = json!("save");
        let layout = window(vec![
            node(0, Some(0), 1, "ScrollVertical", [10.0, 300.0, 400.0, 200.0]),
            button,
        ]);
        let lines: Vec<String> = audit(&layout, &Options::default())
            .iter()
            .map(Finding::line)
            .collect();
        assert_eq!(lines, Vec::<String>::new());
        let found = scrollers(&layout);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].hidden, 0.0);

        // What dims the window is larger than it by design.
        let mut scrim = node(0, Some(0), 1, "Stack", [0.0, 200.0, 800.0, 600.0]);
        scrim["id"] = json!("dialog-scrim");
        assert_eq!(rules(&window(vec![scrim])), []);
    }

    #[test]
    fn a_text_out_of_its_box_and_a_text_without_room_are_found() {
        let layout = window(vec![
            node(0, Some(0), 1, "Row", [10.0, 300.0, 100.0, 24.0]),
            text(0, 8, 2, "Screen and window", [14.0, 302.0, 136.0, 20.0]),
            text(0, 0, 1, "Hidden label", [10.0, 400.0, 0.0, 20.0]),
        ]);
        assert_eq!(rules(&layout), [Rule::TextOverflow, Rule::TextCollapsed]);
    }

    #[test]
    fn two_elements_of_a_row_that_cover_each_other_are_found() {
        let layout = window(vec![
            node(0, Some(0), 1, "Row", [10.0, 300.0, 300.0, 40.0]),
            node(0, Some(8), 2, "Row", [10.0, 300.0, 120.0, 40.0]),
            node(0, Some(8), 2, "Row", [100.0, 300.0, 120.0, 40.0]),
            // A rectangle is paint, and what a stack holds lies on top of
            // each other by design.
            node(0, Some(8), 2, "Rect", [10.0, 300.0, 300.0, 40.0]),
            node(0, Some(0), 1, "Stack", [10.0, 400.0, 300.0, 40.0]),
            node(0, Some(12), 2, "Row", [10.0, 400.0, 120.0, 40.0]),
            node(0, Some(12), 2, "Row", [10.0, 400.0, 120.0, 40.0]),
        ]);
        let findings = audit(&layout, &Options::default());
        assert_eq!(findings.len(), 1, "{findings:?}");
        assert_eq!(findings[0].rule, Rule::Overlap);
        assert!(
            findings[0].detail.contains("30x40"),
            "{}",
            findings[0].detail
        );
    }

    #[test]
    fn a_list_higher_than_its_room_says_how_much_is_hidden() {
        let layout = window(vec![
            node(0, Some(0), 1, "ScrollVertical", [10.0, 300.0, 400.0, 200.0]),
            node(0, Some(8), 2, "Column", [10.0, 300.0, 400.0, 500.0]),
        ]);
        let found = scrollers(&layout);
        assert_eq!(found[0].hidden, 300.0);
        assert_eq!(found[0].content, Some(9));
    }
}

//! What is wrong with the layout of a tree: something leaves the window, a
//! text leaves its box, is left without room or loses much of itself to an
//! ellipsis, or two children of a row or a column lie over each other. The
//! rules are the ones the end-to-end runner audits a running client by
//! (`apps/parties-e2e/src/audit.rs`).

use lurq::{
    app::Tree,
    core::NodeId,
    layout::{layout_result::LayoutResult, quad::QuadContent},
    node::ElementRef,
};
use parties_ui::theme::typography::EXCERPT_CLASS;

/// How far an element may reach out of where it should be, in logical
/// pixels: rounding, and the hairline of a border.
const TOLERANCE: f32 = 1.0;
/// How far a text may reach above or below its box: a line box is higher
/// than the letters in it.
const TEXT_VERTICAL_TOLERANCE: f32 = 2.7;

/// What dims or tints the window and is larger than it by design. A sheet is:
/// it reaches under the lower edge, for a finger that pulls it up.
const BACKDROPS: [&str; 4] = ["backdrop", "dialog-scrim", "phone-page-backdrop", "sheet"];

#[derive(Clone, Copy, Debug)]
pub struct Rect {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

impl Rect {
    /// Whether nothing of it reaches out of `of`.
    pub fn is_within(&self, of: &Self) -> bool {
        self.outside(of).iter().all(|side| *side <= 0.01)
    }

    fn holds(&self, (x, y): (f32, f32)) -> bool {
        (self.x..self.x + self.w).contains(&x) && (self.y..self.y + self.h).contains(&y)
    }

    fn outside(&self, of: &Self) -> [f32; 4] {
        [
            (of.x - self.x).max(0.0),
            (of.y - self.y).max(0.0),
            (self.x + self.w - of.x - of.w).max(0.0),
            (self.y + self.h - of.y - of.h).max(0.0),
        ]
    }

    fn shared(&self, other: &Self) -> (f32, f32) {
        let left = self.x.max(other.x);
        let top = self.y.max(other.y);
        let right = (self.x + self.w).min(other.x + other.w);
        let bottom = (self.y + self.h).min(other.y + other.h);
        ((right - left).max(0.0), (bottom - top).max(0.0))
    }
}

pub struct Node {
    parent: Option<usize>,
    /// What the toolkit knows the element by.
    pub node: NodeId,
    pub tag: String,
    pub id: Option<String>,
    pub text: Option<String>,
    pub rect: Rect,
    /// It found no room and is not drawn.
    pub dropped: bool,
    /// The window says that there is nothing here to act on now.
    inert: bool,
    /// Inside something that scrolls.
    scrolls: bool,
    /// The start of a text that is shown whole somewhere else: it ends in
    /// an ellipsis by design (`typography::excerpt`).
    excerpt: bool,
}

impl Node {
    pub fn is_text(&self) -> bool {
        self.tag == "Text"
            && self
                .text
                .as_deref()
                .is_some_and(|text| !text.trim().is_empty())
    }

    pub fn width(&self) -> f32 {
        self.rect.w
    }

    pub fn height(&self) -> f32 {
        self.rect.h
    }

    pub fn middle(&self) -> (f32, f32) {
        let Rect { x, y, w, h } = self.rect;
        (x + w / 2.0, y + h / 2.0)
    }

    fn is_content(&self) -> bool {
        self.is_text() || matches!(self.tag.as_str(), "Svg" | "TextInput" | "Image" | "Picture")
    }

    fn is_filler(&self) -> bool {
        matches!(self.tag.as_str(), "Rect" | "Spacer" | "Node")
    }

    fn is_scroll(&self) -> bool {
        // What scrolls in the toolkit's list of rows built as they come into
        // view has the name of the component that builds them.
        self.tag.starts_with("Scroll") || self.tag == "VirtualizedMountList"
    }

    fn label(&self) -> String {
        let mut label = self.tag.clone();
        if let Some(id) = &self.id {
            label.push_str(&format!(" #{id}"));
        }
        if let Some(text) = &self.text {
            let cut: String = text.chars().take(40).collect();
            label.push_str(&format!(" {cut:?}"));
        }
        label
    }
}

fn walk(
    nodes: &mut Vec<Node>,
    element: ElementRef<'_>,
    layout: Option<&LayoutResult>,
    origin: (f32, f32),
    parent: Option<usize>,
    scrolls: bool,
    dropped: bool,
) {
    let Some(layout) = layout else { return };
    let index = nodes.len();
    let dropped = dropped || layout.is_dropped();
    let node = Node {
        parent,
        node: element.node_id(),
        tag: element.tag_name().to_owned(),
        id: element.id().map(str::to_owned),
        text: element
            .children()
            .is_empty()
            .then(|| element.text_content().map(str::to_owned))
            .flatten(),
        rect: Rect {
            x: origin.0,
            y: origin.1,
            w: layout.size.width,
            h: layout.size.height,
        },
        dropped,
        inert: element.has_class("inert"),
        scrolls,
        excerpt: element.has_class(EXCERPT_CLASS),
    };
    let scrolls = scrolls || node.is_scroll();
    nodes.push(node);
    for (number, child) in element.children().iter().enumerate() {
        let child_layout = layout.children.get(number);
        let child_origin = child_layout.map_or(origin, |child| {
            (origin.0 + child.offset.x, origin.1 + child.offset.y)
        });
        walk(
            nodes,
            child,
            child_layout.map(|child| child.result.as_ref()),
            child_origin,
            Some(index),
            scrolls,
            dropped,
        );
    }
}

/// A text is cut when it got less than this part of the width its length
/// usually takes: it ends in an ellipsis and lost much of itself.
const CUT_BELOW: f32 = 0.6;
/// The shortest text that rule judges, in characters.
const MIN_JUDGED_CHARACTERS: usize = 6;
/// The width of a character against the height of its line, where the
/// window has too few texts to say.
const DEFAULT_CHARACTER_WIDTH: f32 = 0.37;

/// How wide the characters of a window's single lines are: the toolkit
/// does not say how wide a text would like to be, so the window's own
/// short words say how high a line is and its other single lines how wide
/// a character of a line that high usually is. The estimate is the one
/// the end-to-end runner judges the running client by, so that what
/// holds here holds there.
struct TextScale {
    line_heights: Vec<i32>,
    character_width: f32,
}

/// A text whose characters are of one width class (no emoji, no CJK).
fn judgeable(text: &str) -> bool {
    text.chars().all(|character| {
        (character as u32) < 0x2000 || ('\u{2010}'..='\u{2027}').contains(&character)
    })
}

impl TextScale {
    fn of(nodes: &[Node]) -> Self {
        let texts = || nodes.iter().filter(|node| node.is_text() && !node.dropped);
        let mut line_heights: Vec<i32> = texts()
            .filter(|node| node.rect.h > 0.5)
            .filter(|node| {
                let text = node.text.as_deref().unwrap_or_default();
                text.chars().count() <= 10 && !text.contains(char::is_whitespace)
            })
            .map(|node| node.rect.h.round() as i32)
            .collect();
        line_heights.sort_unstable();
        line_heights.dedup();
        let mut scale = Self {
            line_heights,
            character_width: DEFAULT_CHARACTER_WIDTH,
        };
        let mut widths: Vec<f32> = texts()
            .filter_map(|node| {
                let text = node.text.as_deref()?;
                let count = text.chars().count();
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
    /// explains its width as well.
    fn lines(&self, node: &Node, count: usize) -> Option<u32> {
        let (width, height) = (node.rect.w, node.rect.h);
        if node.text.as_deref().is_some_and(|text| text.contains('\n')) {
            return None;
        }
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
}

/// The id of the nearest element above `index` that has one.
pub fn owner(nodes: &[Node], index: usize) -> String {
    let mut at = nodes[index].parent;
    while let Some(parent) = at {
        if let Some(id) = &nodes[parent].id {
            return format!(" in #{id}");
        }
        at = nodes[parent].parent;
    }
    String::new()
}

/// The id of the element at `index`, or of the nearest one around it that
/// has one.
pub fn name(nodes: &[Node], index: usize) -> String {
    around(nodes, index)
        .find_map(|node| node.id.clone())
        .unwrap_or_else(|| "the window".to_owned())
}

/// Whether the element at `index` is the one called `id` or in it.
pub fn is_in(nodes: &[Node], index: usize, id: &str) -> bool {
    around(nodes, index).any(|node| node.id.as_deref() == Some(id))
}

/// Whether the element at `index` is or is in a part of the window that has
/// nothing to act on now.
pub fn is_inert(nodes: &[Node], index: usize) -> bool {
    around(nodes, index).any(|node| node.inert)
}

/// Whether there is a text in the element at `index`.
pub fn has_text(nodes: &[Node], index: usize) -> bool {
    (index..nodes.len()).any(|inner| {
        nodes[inner].is_text() && around(nodes, inner).any(|node| node.node == nodes[index].node)
    })
}

/// The element at `index` and all it is in, from the inside out.
fn around(nodes: &[Node], index: usize) -> impl Iterator<Item = &Node> {
    std::iter::successors(Some(&nodes[index]), |node| {
        node.parent.map(|parent| &nodes[parent])
    })
}

fn sides(out: [f32; 4]) -> String {
    let names = ["left", "above", "right", "below"];
    out.iter()
        .zip(names)
        .filter(|(side, _)| **side > 0.5)
        .map(|(side, name)| format!("{side:.0} px {name}"))
        .collect::<Vec<_>>()
        .join(" and ")
}

/// Whether a press in the middle of the element at `index` is one on a
/// field, or on a slider that is the element or lies in it.
pub fn takes_a_value(nodes: &[Node], index: usize) -> bool {
    let pressed = &nodes[index];
    pressed.tag == "TextInput"
        || (0..nodes.len()).any(|slider| {
            nodes[slider].tag == "Slider"
                && nodes[slider].rect.holds(pressed.middle())
                && around(nodes, slider).any(|node| node.node == pressed.node)
        })
}

/// Everything `tree` has laid out, an element before what is in it.
pub fn nodes(tree: &Tree) -> Vec<Node> {
    let mut nodes = Vec::new();
    if let Some(root) = tree.root() {
        let layout = tree.last_layout();
        walk(&mut nodes, root, layout, (0.0, 0.0), None, false, false);
    }
    nodes
}

/// The texts of `tree` that lost their end to an ellipsis, by their places
/// in `nodes`: what is painted says so, whichever way a view cuts.
pub fn cut_short(tree: &Tree, nodes: &[Node]) -> Vec<usize> {
    let is_cut = |whole: &str, text: &str| {
        let start = text.strip_suffix('\u{2026}');
        // A text that ends in an ellipsis by itself is whole.
        whole != text && start.is_some_and(|start| whole.starts_with(start.trim_end()))
    };
    painted_as(tree, nodes, is_cut)
}

/// The texts of `tree` that are painted, whole or cut short, by their places
/// in `nodes`.
fn painted(tree: &Tree, nodes: &[Node]) -> Vec<usize> {
    painted_as(tree, nodes, |_, _| true)
}

/// The texts of which `is_meant` says so of the whole and of what is painted
/// of it.
fn painted_as(tree: &Tree, nodes: &[Node], is_meant: impl Fn(&str, &str) -> bool) -> Vec<usize> {
    let Some(layout) = tree.last_layout() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for quad in tree.resolve_quads(layout) {
        let QuadContent::Text { text, .. } = &quad.content else {
            continue;
        };
        found.extend(nodes.iter().position(|node| {
            node.is_text()
                && !node.excerpt
                && (node.rect.x - quad.x).abs() < 1.0
                && (node.rect.y - quad.y).abs() < 1.0
                && node
                    .text
                    .as_deref()
                    .is_some_and(|whole| is_meant(whole, text))
        }));
    }
    found
}

/// What is wrong with the layout of `tree`, one line each.
pub fn audit(tree: &Tree, long: bool) -> Vec<String> {
    audit_but(tree, long, &[])
}

/// [`audit`] for who asks [`cut_short`] as well: whether a text is cut is
/// guessed only of those that are not painted, as those a page has to be
/// scrolled for.
pub fn audit_unseen(tree: &Tree, long: bool) -> Vec<String> {
    audit_but(tree, long, &painted(tree, &nodes(tree)))
}

fn audit_but(tree: &Tree, long: bool, seen: &[usize]) -> Vec<String> {
    let nodes = nodes(tree);
    let Some(layout) = tree.last_layout() else {
        return vec!["the window is not laid out".to_owned()];
    };
    let window = Rect {
        x: 0.0,
        y: 0.0,
        w: layout.size.width,
        h: layout.size.height,
    };
    let scale = TextScale::of(&nodes);
    let mut findings = Vec::new();
    for (index, node) in nodes.iter().enumerate() {
        if node.dropped {
            continue;
        }
        let judged = node.is_content()
            || node
                .id
                .as_deref()
                .is_some_and(|id| !node.is_filler() && !BACKDROPS.contains(&id));
        if judged && !node.scrolls && node.rect.w * node.rect.h > 0.0 {
            let out = node.rect.outside(&window);
            if out.iter().any(|side| *side > TOLERANCE) {
                findings.push(format!(
                    "outside the window: {}{}: reaches {} out (it is at {:.0},{:.0}, {:.0}x{:.0})",
                    node.label(),
                    owner(&nodes, index),
                    sides(out),
                    node.rect.x,
                    node.rect.y,
                    node.rect.w,
                    node.rect.h
                ));
            }
        }
        if node.is_text() {
            if node.rect.w < 1.0 || node.rect.h < 1.0 {
                findings.push(format!(
                    "text without room: {}{}: got {:.0}x{:.0}",
                    node.label(),
                    owner(&nodes, index),
                    node.rect.w,
                    node.rect.h
                ));
                continue;
            }
            if let Some(parent) = node
                .parent
                .map(|parent| &nodes[parent])
                .filter(|parent| !parent.is_scroll() && parent.rect.w > 0.5 && parent.rect.h > 0.5)
            {
                let out = node.rect.outside(&parent.rect);
                if out[0] > TOLERANCE
                    || out[2] > TOLERANCE
                    || out[1] > TEXT_VERTICAL_TOLERANCE
                    || out[3] > TEXT_VERTICAL_TOLERANCE
                {
                    findings.push(format!(
                        "text out of its box: {}{}: reaches {} out of its box of {:.0}x{:.0}",
                        node.label(),
                        owner(&nodes, index),
                        sides(out),
                        parent.rect.w,
                        parent.rect.h
                    ));
                }
            }
        }
        if node.is_text() {
            let text = node.text.as_deref().unwrap_or_default();
            let count = text.chars().count();
            // Names of 64 characters end in an ellipsis wherever they
            // stand: with them the other rules are what is asked.
            if !long
                && !seen.contains(&index)
                && count >= MIN_JUDGED_CHARACTERS
                && judgeable(text)
                && !node.excerpt
                && scale.lines(node, count) == Some(1)
            {
                let usual = scale.character_width * node.rect.h * count as f32;
                if node.rect.w / usual < CUT_BELOW {
                    findings.push(format!(
                        "text cut: {}{}: {count} characters got {:.0} px, where a line this high usually takes about {usual:.0}",
                        node.label(),
                        owner(&nodes, index),
                        node.rect.w
                    ));
                }
            }
        }
        if matches!(node.tag.as_str(), "Row" | "Column") {
            let children: Vec<&Node> = nodes
                .iter()
                .filter(|child| child.parent == Some(index))
                .filter(|child| {
                    !child.is_filler() && !child.dropped && child.rect.w * child.rect.h > 4.0
                })
                .collect();
            for (number, first) in children.iter().enumerate() {
                for second in &children[number + 1..] {
                    let (width, height) = first.rect.shared(&second.rect);
                    if width > 2.0 && height > 2.0 {
                        findings.push(format!(
                            "overlap: {} and {}{}: cover each other by {width:.0}x{height:.0} in a {}",
                            first.label(),
                            second.label(),
                            owner(&nodes, index),
                            node.tag.to_lowercase()
                        ));
                    }
                }
            }
        }
    }
    findings
}

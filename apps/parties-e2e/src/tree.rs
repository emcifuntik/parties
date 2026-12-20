//! The elements of a window as `layout_tree` lists them.

use serde_json::Value;

/// A rectangle in screenshot pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    #[must_use]
    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    #[must_use]
    pub fn area(&self) -> f32 {
        self.w.max(0.0) * self.h.max(0.0)
    }

    #[must_use]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// How far `self` reaches out of `other` on each side, at least 0:
    /// left, top, right, bottom.
    #[must_use]
    pub fn outside(&self, other: &Self) -> [f32; 4] {
        [
            (other.x - self.x).max(0.0),
            (other.y - self.y).max(0.0),
            (self.right() - other.right()).max(0.0),
            (self.bottom() - other.bottom()).max(0.0),
        ]
    }

    /// The part both rectangles cover.
    #[must_use]
    pub fn intersection(&self, other: &Self) -> Self {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        Self {
            x,
            y,
            w: (self.right().min(other.right()) - x).max(0.0),
            h: (self.bottom().min(other.bottom()) - y).max(0.0),
        }
    }
}

/// One element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Node {
    pub index: usize,
    pub parent: Option<usize>,
    pub depth: usize,
    pub tag: String,
    pub id: Option<String>,
    pub classes: Vec<String>,
    /// A text element's own text.
    pub text: Option<String>,
    pub rect: Rect,
    /// Dropped from its line for lack of room: laid out at no size.
    pub dropped: bool,
}

impl Node {
    #[must_use]
    pub fn has_class(&self, class: &str) -> bool {
        self.classes.iter().any(|own| own == class)
    }

    #[must_use]
    pub fn is_scroll(&self) -> bool {
        self.tag.starts_with("Scroll")
    }

    /// How a report names it: its tag, its id, the start of its text.
    #[must_use]
    pub fn label(&self) -> String {
        let mut label = self.tag.clone();
        if let Some(id) = &self.id {
            label.push_str(&format!(" #{id}"));
        }
        if let Some(text) = self.text.as_deref().filter(|text| !text.is_empty()) {
            let short: String = text.chars().take(40).collect();
            let more = if short.len() < text.len() { "…" } else { "" };
            label.push_str(&format!(" \"{short}{more}\""));
        }
        label
    }
}

/// The elements of a window, in tree order.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub nodes: Vec<Node>,
}

impl Layout {
    /// What `layout_tree` answered.
    #[must_use]
    pub fn from_json(value: &Value) -> Self {
        let number = |value: &Value| value.as_f64().unwrap_or(0.0) as f32;
        let nodes = value["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(index, node)| Node {
                index,
                parent: node["p"].as_u64().map(|parent| parent as usize),
                depth: node["d"].as_u64().unwrap_or(0) as usize,
                tag: node["tag"].as_str().unwrap_or_default().to_owned(),
                id: node["id"].as_str().map(str::to_owned),
                classes: node["cls"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
                text: node["text"].as_str().map(str::to_owned),
                rect: Rect::new(
                    number(&node["x"]),
                    number(&node["y"]),
                    number(&node["w"]),
                    number(&node["h"]),
                ),
                dropped: node["dropped"].as_bool() == Some(true),
            })
            .collect();
        Self {
            width: number(&value["width"]),
            height: number(&value["height"]),
            scale: number(&value["scale_factor"]).max(0.1),
            nodes,
        }
    }

    #[must_use]
    pub fn window(&self) -> Rect {
        Rect::new(0.0, 0.0, self.width, self.height)
    }

    #[must_use]
    pub fn by_id(&self, id: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| node.id.as_deref() == Some(id))
    }

    #[must_use]
    pub fn has(&self, id: &str) -> bool {
        self.by_id(id).is_some()
    }

    /// The elements whose id starts with `prefix`, in tree order.
    #[must_use]
    pub fn with_prefix(&self, prefix: &str) -> Vec<&Node> {
        self.nodes
            .iter()
            .filter(|node| node.id.as_deref().is_some_and(|id| id.starts_with(prefix)))
            .collect()
    }

    #[must_use]
    pub fn parent(&self, node: &Node) -> Option<&Node> {
        node.parent.and_then(|parent| self.nodes.get(parent))
    }

    /// The elements above `node`, nearest first.
    pub fn ancestors<'a>(&'a self, node: &'a Node) -> impl Iterator<Item = &'a Node> {
        std::iter::successors(self.parent(node), |above| self.parent(above))
    }

    /// The elements inside `node`, in tree order. The tree is listed
    /// depth first, so they follow it until the depth comes back.
    pub fn descendants<'a>(&'a self, node: &'a Node) -> impl Iterator<Item = &'a Node> {
        self.nodes[node.index + 1..]
            .iter()
            .take_while(move |below| below.depth > node.depth)
    }

    pub fn children<'a>(&'a self, node: &'a Node) -> impl Iterator<Item = &'a Node> {
        self.descendants(node)
            .filter(move |below| below.parent == Some(node.index))
    }

    /// The texts inside the element with `id`, joined by a space.
    #[must_use]
    pub fn text_in(&self, id: &str) -> String {
        self.by_id(id)
            .map_or_else(String::new, |node| self.text_of(node))
    }

    /// The text of `node` and of what is inside it, joined by a space.
    #[must_use]
    pub fn text_of(&self, node: &Node) -> String {
        std::iter::once(node)
            .chain(self.descendants(node))
            .filter_map(|node| node.text.as_deref())
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The nearest element above `node` that has an id, or `node` when it
    /// has one.
    #[must_use]
    pub fn owner<'a>(&'a self, node: &'a Node) -> Option<&'a Node> {
        std::iter::once(node)
            .chain(self.ancestors(node))
            .find(|node| node.id.is_some())
    }

    /// The part of `node` a person can see and press: inside the window
    /// and inside every scrolling element above it.
    #[must_use]
    pub fn visible_part(&self, node: &Node) -> Rect {
        let mut seen = node.rect.intersection(&self.window());
        for above in self.ancestors(node).filter(|above| above.is_scroll()) {
            seen = seen.intersection(&above.rect);
        }
        seen
    }

    /// The tree as text, for a report: every element with an id or a
    /// text.
    #[must_use]
    pub fn outline(&self) -> String {
        let mut out = String::new();
        for node in &self.nodes {
            if node.id.is_none() && node.text.as_deref().is_none_or(str::is_empty) {
                continue;
            }
            out.push_str(&format!(
                "{}{}{} @{:.0},{:.0} {:.0}x{:.0}\n",
                " ".repeat(node.depth.min(40)),
                node.label(),
                node.classes
                    .iter()
                    .map(|class| format!(" .{class}"))
                    .collect::<String>(),
                node.rect.x,
                node.rect.y,
                node.rect.w,
                node.rect.h
            ));
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::json;

    use super::*;

    /// A small tree: a window of 400 by 300 with a panel, a scrolling
    /// list in it and a row that reaches below the list.
    pub(crate) fn sample() -> Layout {
        Layout::from_json(&json!({
            "scale_factor": 1.0, "width": 400.0, "height": 300.0,
            "nodes": [
                {"i": 0, "p": null, "d": 0, "tag": "Shell", "id": "backdrop", "x": 0, "y": 0, "w": 400, "h": 300},
                {"i": 1, "p": 0, "d": 1, "tag": "Column", "id": "panel", "x": 10, "y": 10, "w": 200, "h": 280},
                {"i": 2, "p": 1, "d": 2, "tag": "Text", "text": "Members", "x": 20, "y": 20, "w": 70, "h": 20},
                {"i": 3, "p": 1, "d": 2, "tag": "ScrollVertical", "id": "list", "x": 10, "y": 50, "w": 200, "h": 100},
                {"i": 4, "p": 3, "d": 3, "tag": "Row", "id": "row-1", "cls": ["on"], "x": 10, "y": 50, "w": 200, "h": 60},
                {"i": 5, "p": 4, "d": 4, "tag": "Text", "text": "Mila", "x": 20, "y": 70, "w": 40, "h": 20},
                {"i": 6, "p": 3, "d": 3, "tag": "Row", "id": "row-2", "x": 10, "y": 110, "w": 200, "h": 60},
                {"i": 7, "p": 0, "d": 1, "tag": "Row", "id": "bar", "x": 220, "y": 10, "w": 170, "h": 40}
            ]
        }))
    }

    #[test]
    fn a_tree_is_read_and_walked() {
        let layout = sample();
        assert_eq!(layout.nodes.len(), 8);
        let list = layout.by_id("list").unwrap();
        assert!(list.is_scroll());
        let inside: Vec<&str> = layout
            .descendants(list)
            .filter_map(|node| node.id.as_deref())
            .collect();
        assert_eq!(inside, ["row-1", "row-2"]);
        assert_eq!(
            layout.children(layout.by_id("backdrop").unwrap()).count(),
            2
        );
        assert_eq!(layout.text_in("panel"), "Members Mila");
        assert!(layout.by_id("row-1").unwrap().has_class("on"));
        assert_eq!(layout.with_prefix("row-").len(), 2);
        let mila = layout
            .nodes
            .iter()
            .find(|node| node.text.as_deref() == Some("Mila"))
            .unwrap();
        assert_eq!(layout.owner(mila).unwrap().id.as_deref(), Some("row-1"));
        assert_eq!(mila.label(), "Text \"Mila\"");
    }

    #[test]
    fn what_scrolls_out_of_its_list_is_not_seen() {
        let layout = sample();
        let second = layout.by_id("row-2").unwrap();
        // The list ends at y 150; the row goes on to 170.
        assert_eq!(
            layout.visible_part(second),
            Rect::new(10.0, 110.0, 200.0, 40.0)
        );
        let outside = second.rect.outside(&layout.by_id("list").unwrap().rect);
        assert_eq!(outside, [0.0, 0.0, 0.0, 20.0]);
    }

    #[test]
    fn the_outline_names_an_element_with_its_classes_and_its_place() {
        let layout = sample();
        assert!(layout.outline().contains("Row #row-1 .on @10,50 200x60"));
    }
}

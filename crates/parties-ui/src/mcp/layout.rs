//! `layout_tree` and `window_mode`: where every element is, and the mode
//! of the window.

use lurq::layout::layout_result::LayoutResult;
use lurq::mcp::McpTool;
use lurq::node::ElementRef;
use serde_json::{Value, json};

use super::{SCOPE, text};
use crate::window::Host;

/// The most elements `layout_tree` lists.
pub const MAX_LAYOUT_NODES: usize = 20_000;
/// The longest text of an element `layout_tree` repeats, in characters.
pub const MAX_LAYOUT_TEXT: usize = 240;

pub(super) fn tree_tool() -> McpTool {
    McpTool::new("layout_tree")
        .description(
            "Every element of the main window as it was last laid out, in tree order: \
             `i` (its number), `p` (its parent's number), `d` (depth), `tag`, `id`, \
             `cls`, `text` (a text element's own text), and `x`, `y`, `w`, `h` in \
             screenshot pixels, not rounded. With `root_id`, only that element and what \
             is in it. Unlike lurq_read_tree it leaves nothing out and mints no refs.",
        )
        .scope(SCOPE)
        .read_only()
        .input_schema(json!({
            "type": "object",
            "properties": {
                "root_id": { "type": "string", "description": "List only the element with this id and its descendants" }
            }
        }))
        .handler(|ctx, args| {
            let scale = ctx.tree.scale_factor();
            let root_id = text(&args, "root_id");
            let (Some(root), Some(layout)) = (ctx.tree.root(), ctx.tree.last_layout()) else {
                return Err("the window is not laid out yet".to_owned());
            };
            let mut walk = Walk {
                scale,
                nodes: Vec::new(),
                root_id,
                truncated: false,
            };
            walk.element(root, Some(layout), (0.0, 0.0), None, 0, root_id.is_none());
            if let Some(id) = root_id
                && walk.nodes.is_empty()
            {
                return Err(format!("no element with id {id:?}"));
            }
            Ok(json!({
                "scale_factor": scale,
                "width": layout.size.width * scale,
                "height": layout.size.height * scale,
                "truncated": walk.truncated,
                "nodes": walk.nodes,
            }))
        })
}

struct Walk<'a> {
    scale: f32,
    nodes: Vec<Value>,
    root_id: Option<&'a str>,
    truncated: bool,
}

impl Walk<'_> {
    fn element(
        &mut self,
        element: ElementRef<'_>,
        layout: Option<&LayoutResult>,
        origin: (f32, f32),
        parent: Option<usize>,
        depth: usize,
        listed: bool,
    ) {
        let listed = listed || (self.root_id.is_some() && element.id() == self.root_id);
        let mut own = parent;
        if listed {
            if self.nodes.len() >= MAX_LAYOUT_NODES {
                self.truncated = true;
                return;
            }
            let index = self.nodes.len();
            let mut node = json!({
                "i": index,
                "p": parent,
                "d": depth,
                "tag": element.tag_name(),
            });
            if let Some(id) = element.id() {
                node["id"] = json!(id);
            }
            let classes: Vec<&str> = element.classes().collect();
            if !classes.is_empty() {
                node["cls"] = json!(classes);
            }
            // A container's text is its children's; only a leaf has its own.
            if element.children().is_empty()
                && let Some(text) = element.text_content()
            {
                let mut cut: String = text.chars().take(MAX_LAYOUT_TEXT).collect();
                if cut.len() < text.len() {
                    cut.push('\u{2026}');
                }
                node["text"] = json!(cut);
            }
            if let Some(layout) = layout {
                node["x"] = json!(origin.0 * self.scale);
                node["y"] = json!(origin.1 * self.scale);
                node["w"] = json!(layout.size.width * self.scale);
                node["h"] = json!(layout.size.height * self.scale);
                if layout.is_dropped() {
                    node["dropped"] = json!(true);
                }
            } else {
                node["unlaid"] = json!(true);
            }
            self.nodes.push(node);
            own = Some(index);
        }
        for (index, child) in element.children().iter().enumerate() {
            let child_layout = layout.and_then(|layout| layout.children.get(index));
            let child_origin = child_layout.map_or(origin, |child| {
                (origin.0 + child.offset.x, origin.1 + child.offset.y)
            });
            self.element(
                child,
                child_layout.map(|child| child.result.as_ref()),
                child_origin,
                own,
                depth + 1,
                listed,
            );
        }
    }
}

pub(super) fn window_mode_tool(host: Host) -> McpTool {
    McpTool::new("window_mode")
        .description(
            "Put the main window into a mode: `maximized`, `full_screen` (borderless, on \
             the monitor it is on), `minimized`, or `normal` (out of all three). With \
             `x` and `y` the window is moved there first: its top left corner, in \
             physical pixels of the virtual screen. A window that is on no monitor \
             lands on the main one when it is maximised or made to fill a screen: move \
             it onto the monitor it is meant for before. The change is asked of the \
             system and happens a moment later: read it back with lurq_windows.",
        )
        .scope(SCOPE)
        .input_schema(json!({
            "type": "object",
            "properties": {
                "mode": { "type": "string", "enum": ["normal", "maximized", "full_screen", "minimized"] },
                "x": { "type": "integer" },
                "y": { "type": "integer" }
            },
            "required": ["mode"]
        }))
        .handler(move |ctx, args| {
            let window = &host.window;
            let coordinate = |name: &str| {
                args.get(name)
                    .and_then(Value::as_i64)
                    .and_then(|value| i32::try_from(value).ok())
            };
            match (args.get("x"), args.get("y"), coordinate("x"), coordinate("y")) {
                (None, None, ..) => {}
                (Some(_), Some(_), Some(x), Some(y)) => window.move_to(x, y),
                _ => return Err("x and y are whole numbers, and come together".to_owned()),
            }
            match text(&args, "mode") {
                Some("normal") => {
                    // A minimised window leaves full screen once it is open.
                    host.set_full_screen_and(false, |window| window.set_maximized(false));
                    window.set_minimized(false);
                }
                Some("maximized") => window.set_maximized(true),
                Some("full_screen") => host.set_full_screen(true),
                Some("minimized") => window.set_minimized(true),
                _ => return Err("mode is normal, maximized, full_screen or minimized".to_owned()),
            }
            ctx.tree.request_redraw();
            Ok(json!({ "ok": true }))
        })
}

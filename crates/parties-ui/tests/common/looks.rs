//! What every page and sheet of the phone is looked at for, in windows of
//! several sizes.

use lurq::{
    app::window::SafeAreaInsets,
    layout::quad::{Quad, QuadContent},
    node::color::Color,
    svg::SvgData,
};
use parties_ui::{components::icon::Icon, theme::Tokens};

use super::{
    audit,
    phone::{Phone, SAFE, SIZE},
};

/// The sizes a phone is looked at in, the last one turned sideways.
pub const SIZES: [(u32, u32); 4] = [(360, 640), SIZE, (430, 932), (844, 390)];

/// The least a finger needs, both ways.
const TARGET: f32 = 44.0;

/// The safe area of a window of `size`: turned sideways, the device covers
/// a side and not the top.
pub fn safe_area(size: (u32, u32)) -> SafeAreaInsets {
    if size.0 < size.1 {
        return SAFE;
    }
    SafeAreaInsets {
        top: 0.0,
        left: 47.0,
        right: 47.0,
        bottom: 21.0,
        keyboard: 0.0,
    }
}

/// Looks at the window as it is: everything that is pressed is large
/// enough, and nothing is cut or out of the window. `long` says that its
/// names are, and end in an ellipsis.
pub fn look(phone: &mut Phone, what: &str, long: bool) {
    let tree = &phone.window.tree;
    let nodes = audit::nodes(tree);
    let mut pressed = 0;
    for (index, node) in nodes.iter().enumerate() {
        let id = node.id.as_deref().unwrap_or_default();
        // A button with a tooltip has its id on the tooltip.
        let is_pressed = matches!(node.tag.as_str(), "Button" | "TextInput")
            || id.starts_with("phone-notice-") && !id.ends_with("-text");
        if !is_pressed || node.dropped {
            continue;
        }
        pressed += 1;
        assert!(
            node.width() >= TARGET && node.height() >= TARGET,
            "{what}: {} is {}x{}",
            audit::name(&nodes, index),
            node.width(),
            node.height()
        );
    }
    assert!(pressed > 0, "{what}: there is nothing to press");
    let findings = audit::audit(tree, long);
    assert!(findings.is_empty(), "{what}:\n{}", findings.join("\n"));
}

/// The texts that lost their end to an ellipsis.
pub fn cut(phone: &Phone) -> Vec<String> {
    let nodes = audit::nodes(&phone.window.tree);
    audit::cut_short(&phone.window.tree, &nodes)
        .into_iter()
        .filter_map(|index| nodes[index].text.clone())
        .collect()
}

/// All that is written in the element `id`, from the first line on.
pub fn texts(phone: &Phone, id: &str) -> Vec<String> {
    let nodes = audit::nodes(&phone.window.tree);
    (0..nodes.len())
        .filter(|index| nodes[*index].is_text() && audit::is_in(&nodes, *index, id))
        .filter_map(|index| nodes[index].text.clone())
        .collect()
}

/// The ids that begin with `start`, in the order they stand in.
pub fn ids(phone: &Phone, start: &str) -> Vec<String> {
    audit::nodes(&phone.window.tree)
        .into_iter()
        .filter_map(|node| node.id)
        .filter(|id| id.starts_with(start))
        .collect()
}

/// Whether `icon` is painted in the element `id`, on the accent or, if not
/// `lit`, quietly.
pub fn has_sign(phone: &mut Phone, id: &str, icon: Icon, lit: bool) -> bool {
    let tokens = Tokens::for_light(phone.window.model.light());
    let color = if lit {
        tokens.accent
    } else {
        tokens.text_muted
    };
    let sign = SvgData::from_str(icon.svg()).with_fill(color);
    painted_in(phone, id)
        .iter()
        .any(|quad| matches!(&quad.content, QuadContent::Svg { data } if data.id() == sign.id()))
}

/// What is painted from a point in the element `id` on.
pub fn painted_in(phone: &mut Phone, id: &str) -> Vec<Quad> {
    let (x, y, width, height) = phone.bounds(id);
    let mut quads = phone.window.tree.painted_quads();
    quads.retain(|quad| (x..x + width).contains(&quad.x) && (y..y + height).contains(&quad.y));
    quads
}

/// The colours of the areas of `size` painted in the element `id`, but for
/// those nobody sees.
pub fn fills(phone: &mut Phone, id: &str, size: (f32, f32)) -> Vec<Color> {
    painted_in(phone, id)
        .into_iter()
        .filter(|quad| (quad.width, quad.height) == size)
        .filter_map(|quad| match quad.content {
            QuadContent::Rect { color, .. } if color.a() > 0 => Some(color),
            _ => None,
        })
        .collect()
}

/// Whether `color` is painted over all of the element `id`.
pub fn is_filled(phone: &mut Phone, id: &str, color: Color) -> bool {
    let (_, _, width, height) = phone.bounds(id);
    fills(phone, id, (width, height)).contains(&color)
}

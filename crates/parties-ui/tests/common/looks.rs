//! What every page and sheet of the phone is looked at for, in windows of
//! several sizes.

use lurq::{
    app::window::SafeAreaInsets,
    layout::quad::{Quad, QuadContent},
    node::color::Color,
    svg::SvgData,
};
use parties_ui::{
    components::icon::Icon,
    theme::{Surface, Tokens},
};

use super::{
    audit,
    phone::{Phone, SAFE, SIZE},
};

/// The sizes a phone is looked at in, the last two turned sideways.
pub const SIZES: [(u32, u32); 5] = [(360, 640), SIZE, (430, 932), (844, 390), (640, 360)];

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
/// names are, and end in an ellipsis. Whether a text is whole is read off
/// what is painted. Of what the page has to be scrolled for the audit guesses
/// it from the number of letters.
pub fn look(phone: &mut Phone, what: &str, long: bool) {
    let tree = &phone.window.tree;
    let nodes = audit::nodes(tree);
    let mut pressed = 0;
    for (index, node) in nodes.iter().enumerate() {
        let id = node.id.as_deref().unwrap_or_default();
        // A button with a tooltip is what holds it, and nothing else here has
        // one.
        let is_pressed = matches!(node.tag.as_str(), "Button" | "TextInput" | "TooltipHost")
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
    let findings = audit::audit_unseen(tree, long);
    assert!(findings.is_empty(), "{what}:\n{}", findings.join("\n"));
    let cut = cut(phone);
    assert!(long || cut.is_empty(), "{what}: {cut:?} is cut");
}

/// The texts that lost their end to an ellipsis, but for the one of the voice
/// strip about the lost connection: the frame lets it end in one, and the
/// panel over the page says the same whole.
pub fn cut(phone: &Phone) -> Vec<String> {
    let nodes = audit::nodes(&phone.window.tree);
    audit::cut_short(&phone.window.tree, &nodes)
        .into_iter()
        .filter_map(|index| nodes[index].text.clone())
        .filter(|text| text != "Connection lost, trying again")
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
    has_icon(phone, id, icon, color)
}

/// Whether `icon` is painted in `color` in the element `id`.
pub fn has_icon(phone: &mut Phone, id: &str, icon: Icon, color: Color) -> bool {
    let sign = SvgData::from_str(icon.svg()).with_fill(color);
    painted_in(phone, id)
        .iter()
        .any(|quad| matches!(&quad.content, QuadContent::Svg { data } if data.id() == sign.id()))
}

/// Where the element `id` is painted and what is painted there or above. For
/// what is in a sheet that is not where it is laid out, and what the sheet
/// covers does not count.
fn seen(phone: &mut Phone, id: &str) -> ((f32, f32, f32, f32), Vec<Quad>) {
    let nodes = audit::nodes(&phone.window.tree);
    let index = nodes.iter().position(|node| node.id.as_deref() == Some(id));
    let mut quads = phone.window.tree.painted_quads();
    if !index.is_some_and(|index| audit::is_in(&nodes, index, "sheet")) {
        return (phone.bounds(id), quads);
    }
    let sheet = phone.in_sheet("sheet");
    let ground = quads
        .iter()
        .position(|quad| (quad.x, quad.y, quad.width, quad.height) == sheet);
    (
        phone.in_sheet(id),
        quads.split_off(ground.expect("a sheet")),
    )
}

/// What is painted from a point in the element `id` on.
pub fn painted_in(phone: &mut Phone, id: &str) -> Vec<Quad> {
    let ((x, y, width, height), mut quads) = seen(phone, id);
    quads.retain(|quad| (x..x + width).contains(&quad.x) && (y..y + height).contains(&quad.y));
    quads
}

/// The colours of what is written in the element `id`.
pub fn ink(phone: &mut Phone, id: &str) -> Vec<Color> {
    let written = |quad: Quad| match quad.content {
        QuadContent::Text { style, .. } => Some(style.color),
        _ => None,
    };
    painted_in(phone, id)
        .into_iter()
        .filter_map(written)
        .collect()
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

/// Whether the glass `id` has a border of `color` and corners of `radius`: the
/// kit paints a ring at its upper and one at its lower end.
pub fn has_glass_border(phone: &mut Phone, id: &str, color: Color, radius: f32) -> bool {
    let width = phone.bounds(id).2;
    let is_ring = |quad: &Quad| {
        let corner = quad.border_radius.map(|corner| corner.top_left);
        let line = quad.border.as_ref().and_then(|border| border.top.as_ref());
        (quad.width, quad.height) == (width, 2.0 * radius)
            && corner == Some(radius)
            && line.is_some_and(|line| line.color == color)
    };
    painted_in(phone, id).iter().any(is_ring)
}

/// Whether the element `id` is painted as `surface`, with corners of
/// `radius`: its fill, and over what is in it its border.
pub fn is_surface(phone: &mut Phone, id: &str, surface: Surface, radius: f32) -> bool {
    let (bounds, mut quads) = seen(phone, id);
    quads.retain(|quad| {
        (quad.x, quad.y, quad.width, quad.height) == bounds
            && quad
                .border_radius
                .is_some_and(|corner| corner.top_left == radius)
    });
    let is_filled = quads.iter().any(
        |quad| matches!(quad.content, QuadContent::Rect { color, .. } if color == surface.fill),
    );
    let border = |quad: &Quad| quad.border.as_ref()?.top.map(|line| line.color);
    is_filled
        && quads
            .iter()
            .any(|quad| border(quad) == Some(surface.border))
}

/// Whether `color` is painted over all of the element `id`.
pub fn is_filled(phone: &mut Phone, id: &str, color: Color) -> bool {
    let (_, _, width, height) = phone.bounds(id);
    fills(phone, id, (width, height)).contains(&color)
}

/// How many of twenty passes of a window nobody touches ask for another.
pub fn restless(phone: &mut Phone) -> usize {
    (0..20)
        .filter(|_| {
            phone.window.pass();
            phone.window.tree.needs_redraw()
        })
        .count()
}

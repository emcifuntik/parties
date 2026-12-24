//! Every text of every screen, in every light, stands out from what it
//! really stands on as WCAG 2.2 AA asks: 4.5 to 1, and 3 to 1 for large
//! letters and for icons. What it stands on is put together from what the
//! window draws under it, the light of the backdrop included. The solid
//! panels of "Reduce transparency" are darker than the glass, so the texts,
//! which are light, stand out more there.

mod common;

use std::{
    collections::BTreeMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use common::screens::{drawn, screens};
use lurq::{
    app::Tree,
    layout::{
        quad::{Quad, QuadContent},
        text_style::TextStyle,
    },
    node::color::Color,
};
use parties_ui::theme::{
    LightId, Tokens,
    metrics::{PANEL_GAP, TITLE_BAR_HEIGHT},
};

/// A colour with the light mixed as the renderer mixes it, in the values of
/// the screen and not of the light.
type Rgb = [f32; 3];

fn over(color: [f32; 4], under: Rgb) -> Rgb {
    std::array::from_fn(|at| color[at] * color[3] + under[at] * (1.0 - color[3]))
}

fn rgba(color: Color) -> [f32; 4] {
    [color.r(), color.g(), color.b(), color.a()].map(|value| f32::from(value) / 255.0)
}

fn luminance(color: Rgb) -> f32 {
    let [red, green, blue] = color.map(|value| {
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * red + 0.7152 * green + 0.0722 * blue
}

fn contrast(a: Rgb, b: Rgb) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn covers(quad: &Quad, (x, y): (f32, f32)) -> bool {
    x >= quad.x
        && x < quad.x + quad.width
        && y >= quad.y
        && y < quad.y + quad.height
        && quad.clip.contains(x, y)
}

/// What `quad` paints at `point`.
fn paint(quad: &Quad, point: (f32, f32)) -> Option<[f32; 4]> {
    if !covers(quad, point) {
        return None;
    }
    let mut color = match &quad.content {
        QuadContent::Rect {
            gradient: Some(gradient),
            ..
        } => {
            let at = [
                (point.0 - quad.x) / quad.width,
                (point.1 - quad.y) / quad.height,
            ];
            let position = if gradient.kind == 1 {
                // From the middle to the farthest corner.
                ((at[0] - 0.5).hypot(at[1] - 0.5) / 0.5f32.hypot(0.5)).min(1.0)
            } else {
                let [x, y] = gradient.dir;
                let reach = (x.abs() + y.abs()) / 2.0;
                ((at[0] - 0.5) * x + (at[1] - 0.5) * y + reach) / (2.0 * reach)
            };
            let screen = |stop: [f32; 4]| -> [f32; 4] {
                let encode = |value: f32| {
                    if value <= 0.003_130_8 {
                        value * 12.92
                    } else {
                        1.055 * value.powf(1.0 / 2.4) - 0.055
                    }
                };
                [encode(stop[0]), encode(stop[1]), encode(stop[2]), stop[3]]
            };
            let after = gradient
                .stops
                .iter()
                .position(|stop| stop.position >= position)
                .unwrap_or(gradient.stops.len() - 1);
            let (a, b) = (
                &gradient.stops[after.saturating_sub(1)],
                &gradient.stops[after],
            );
            let span = b.position - a.position;
            let part = if span > 0.0 {
                ((position - a.position) / span).clamp(0.0, 1.0)
            } else {
                1.0
            };
            let (a, b) = (screen(a.color), screen(b.color));
            std::array::from_fn(|at| a[at] + (b[at] - a[at]) * part)
        }
        QuadContent::Rect { color, .. } => rgba(*color),
        // A picture may be of any colour: white is the worst under a light
        // text.
        QuadContent::Image { .. } | QuadContent::Video { .. } => [1.0; 4],
        _ => return None,
    };
    color[3] *= quad.opacity;
    (color[3] > 0.0).then_some(color)
}

/// What stands on the quads before `index`, at `point`.
fn ground(quads: &[Quad], index: usize, point: (f32, f32)) -> Rgb {
    quads[..index]
        .iter()
        .filter_map(|quad| paint(quad, point))
        .fold([0.0; 3], |under, color| over(color, under))
}

/// Whether something that hides more than a third is drawn over `point`
/// after `index`: the scrim of a dialog, or the dialog.
fn hidden(quads: &[Quad], index: usize, point: (f32, f32)) -> bool {
    quads[index + 1..]
        .iter()
        .filter_map(|quad| paint(quad, point))
        .any(|color| color[3] > 0.33)
}

/// What is too faint: the ink, how much it needs and the screen, with the
/// worst of it.
#[derive(Default)]
struct Faint(Mutex<BTreeMap<String, (f32, String)>>);

impl Faint {
    /// Looks at the texts and icons among `quads`, or at those under the
    /// pointer where it is somewhere.
    fn look(&self, quads: &[Quad], name: &str, tokens: &Tokens, pointer: Option<(f32, f32)>) {
        for (index, quad) in quads.iter().enumerate() {
            let is_icon = matches!(quad.content, QuadContent::Svg { .. });
            let of_text = |text: &str, style: &TextStyle| {
                let large = style.font_size >= 24.0;
                (style.color, if large { 3.0 } else { 4.5 }, text.to_owned())
            };
            let inks = match &quad.content {
                QuadContent::Text { text, style, .. } => vec![of_text(text, style)],
                // The dimmest colour an icon that says something has, in
                // the title bar, which lies on the backdrop, and under it.
                QuadContent::Svg { .. } if quad.y < TITLE_BAR_HEIGHT => {
                    vec![(tokens.text_secondary, 3.0, "an icon".to_owned())]
                }
                QuadContent::Svg { .. } => {
                    vec![(tokens.text_muted, 3.0, "an icon".to_owned())]
                }
                content => content
                    .rich_spans()
                    .unwrap_or_default()
                    .iter()
                    .map(|span| of_text(&span.text, &span.style))
                    .collect(),
            };
            if quad.opacity == 0.0 || pointer.is_some_and(|at| !covers(quad, at)) {
                continue;
            }
            for (ink, needs, what) in inks {
                // A text that is not drawn: the field of the recovery words lays
                // it out clear under the words it draws one by one.
                if ink.a() == 0 || what.trim().is_empty() {
                    continue;
                }
                let middle = quad.y + quad.height / 2.0;
                for x in [1.0, quad.width / 2.0, quad.width - 1.0] {
                    let point = (quad.x + x, middle);
                    if !covers(quad, point) || hidden(quads, index, point) {
                        continue;
                    }
                    let under = ground(quads, index, point);
                    let on_fill = is_icon && luminance(under) > 0.3;
                    let ink = rgba(if on_fill { tokens.on_accent } else { ink });
                    let ratio = contrast(over(ink, under), under);
                    if ratio >= needs {
                        continue;
                    }
                    let bytes = |color: Rgb| color.map(|value| (value * 255.0).round() as u8);
                    let key = format!(
                        "{:02X?} {needs}{} {name}",
                        bytes([ink[0], ink[1], ink[2]]),
                        if pointer.is_some() { ", hovered," } else { "" },
                    );
                    let place = format!(
                        "{what:?} at {:.0},{middle:.0} on {:02X?} in {:?}",
                        point.0,
                        bytes(under),
                        tokens.light
                    );
                    let mut found = self.0.lock().unwrap();
                    let worst = found.entry(key).or_insert((f32::MAX, String::new()));
                    if ratio < worst.0 {
                        *worst = (ratio, place);
                    }
                }
            }
        }
    }
}

/// The backdrop of `tokens` at places all over the window under the title
/// bar, as the window draws it.
fn backdrops(tokens: &Tokens) -> Vec<Rgb> {
    let mut screen = screens().swap_remove(0);
    screen.state.light = tokens.light;
    let (_app, tree) = drawn(&screen, (1440, 900));
    let quads = tree.resolve_quads(tree.last_layout().expect("a layout"));
    // The first panel is the first thing that is not the backdrop.
    let panels = quads
        .iter()
        .position(|quad| (quad.x, quad.y) == (PANEL_GAP, TITLE_BAR_HEIGHT))
        .expect("a panel");
    let mut found = Vec::new();
    for y in (60..900).step_by(105) {
        for x in (20..1440).step_by(100) {
            found.push(ground(&quads, panels, (x as f32, y as f32)));
        }
    }
    found
}

/// What a state or a control is drawn with stands out from every surface it
/// is drawn on, whether a fixture shows the two together or not.
#[test]
fn the_tokens_of_states_and_controls_stand_out() {
    let mut wrong = BTreeMap::new();
    for light in LightId::ALL {
        let glass = Tokens::for_light(light);
        let under = backdrops(&glass);
        for tokens in [glass, glass.without_backdrop_blur()] {
            let panels = [tokens.panel, tokens.panel_reading]
                .into_iter()
                .flat_map(|panel| [panel.fill_top, panel.fill_bottom]);
            let menus = [tokens.menu.fill_top, tokens.menu.fill_bottom];
            let on = |fill: Color, under: &[Rgb]| -> Vec<Rgb> {
                under.iter().map(|under| over(rgba(fill), *under)).collect()
            };
            let on_panels: Vec<Rgb> = panels.flat_map(|panel| on(panel, &under)).collect();
            let on_menus: Vec<Rgb> = menus
                .into_iter()
                .flat_map(|menu| on(menu, &on_panels))
                .collect();
            let quiet = [
                Color::new(0, 0, 0, 0),
                tokens.block.fill,
                tokens.card.fill,
                tokens.field.fill,
                tokens.control.fill,
                tokens.control_lit.fill,
                tokens.row_selected.fill,
                tokens.row_hover.fill,
                tokens.menu_row_current.fill,
            ];
            let anywhere: Vec<Rgb> = [&on_panels, &on_menus]
                .into_iter()
                .flat_map(|ground| quiet.iter().flat_map(|fill| on(*fill, ground)))
                .collect();
            let danger: Vec<Rgb> = [&on_panels, &on_menus]
                .into_iter()
                .flat_map(|ground| on(tokens.control_danger.fill, ground))
                .collect();
            let track = on(tokens.switch_track, &anywhere);
            let opaque = |color: Color| vec![over(rgba(color), [0.0; 3])];
            for (name, ink, needs, grounds) in [
                (
                    "the ring of the keyboard",
                    tokens.focus_ring,
                    3.0,
                    &anywhere,
                ),
                ("the ring on danger", tokens.focus_ring, 3.0, &danger),
                (
                    "the ring on a filled button",
                    tokens.on_accent,
                    3.0,
                    &opaque(tokens.accent),
                ),
                (
                    "the label of a filled button",
                    tokens.on_accent,
                    4.5,
                    &opaque(tokens.accent),
                ),
                ("an icon in the accent", tokens.accent, 3.0, &anywhere),
                ("a text in the accent", tokens.accent_text, 4.5, &anywhere),
                ("a label of danger", tokens.danger_label, 4.5, &danger),
                ("an icon of danger", tokens.danger_icon, 3.0, &danger),
                ("a mark that is not set", tokens.text_muted, 3.0, &anywhere),
                ("the knob of a switch", tokens.switch_knob, 3.0, &track),
                ("the thumb of a slider", tokens.slider_thumb, 3.0, &track),
                (
                    "the dot of who is online",
                    tokens.online,
                    3.0,
                    &opaque(tokens.presence_ring),
                ),
                (
                    "the dot of who is idle",
                    tokens.idle,
                    3.0,
                    &opaque(tokens.presence_ring),
                ),
                (
                    "the dot of who is busy",
                    tokens.do_not_disturb,
                    3.0,
                    &opaque(tokens.presence_ring),
                ),
                (
                    "the dot of who is offline",
                    tokens.text_offline,
                    3.0,
                    &opaque(tokens.presence_ring),
                ),
            ] {
                let worst = grounds
                    .iter()
                    .map(|ground| contrast(over(rgba(ink), *ground), *ground))
                    .fold(f32::MAX, f32::min);
                if worst < needs {
                    wrong.insert(format!("{name} in {light:?}"), worst);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "too faint: {wrong:#?}");
}

/// The lights whose backdrop is the brightest: where a row under the pointer
/// is looked at as well.
const BRIGHTEST: [LightId; 2] = [LightId::Honey, LightId::Smoke];

#[test]
fn every_text_and_icon_stands_out() {
    let all = screens().len() * LightId::ALL.len();
    let next = AtomicUsize::new(0);
    let faint = Faint::default();
    let threads = std::thread::available_parallelism().map_or(4, |count| count.get().min(12));
    let look = || {
        let mut screens = screens();
        loop {
            let at = next.fetch_add(1, Ordering::Relaxed);
            if at >= all {
                return;
            }
            let light = LightId::ALL[at % LightId::ALL.len()];
            let screen = &mut screens[at / LightId::ALL.len()];
            screen.state.light = light;
            let tokens = Tokens::for_light(light);
            let (mut app, mut tree) = drawn(screen, (1440, 900));
            let quads = |tree: &Tree| tree.resolve_quads(tree.last_layout().expect("a layout"));
            let still = quads(&tree);
            faint.look(&still, &screen.name, &tokens, None);
            if !BRIGHTEST.contains(&light) {
                continue;
            }
            let mut clock = Instant::now();
            for quad in &still {
                let is_text = matches!(quad.content, QuadContent::Text { .. });
                if !is_text && quad.content.rich_spans().is_none() {
                    continue;
                }
                let at = (quad.x + quad.width / 2.0, quad.y + quad.height / 2.0);
                tree.mouse_move(at.0, at.1);
                // The first pass finds what the pointer is on; a second
                // later it is lit, and what the pointer left is not.
                tree.set_animation_clock(Some(clock));
                tree.pass_headless(&mut app);
                clock += Duration::from_secs(1);
                tree.set_animation_clock(Some(clock));
                tree.pass_headless(&mut app);
                faint.look(&quads(&tree), &screen.name, &tokens, Some(at));
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(look);
        }
    });
    let wrong: Vec<String> = faint
        .0
        .into_inner()
        .unwrap()
        .into_iter()
        .map(|(ink, (ratio, place))| format!("{ink}: {ratio:.2}, {place}"))
        .collect();
    assert!(wrong.is_empty(), "too faint:\n{}", wrong.join("\n"));
}

//! The audit every screen gets: its layout at each window size, and
//! every control of it pressed.
//!
//! A scenario names a screen ([`Screen`]) and says how to get there; the
//! rest is the same for all of them:
//!
//! - **Layout** ([`audit_layouts`]): at each size of [`SIZES`] the tree
//!   goes through [`crate::audit`], a screenshot is saved, and at the
//!   smallest size everything that holds more than it shows is scrolled.
//! - **Controls** ([`audit_controls`]): every element of the screen a
//!   press does something to, and every element drawn like one of those
//!   beside it, is pressed ([`crate::press`]). A press that changes
//!   nothing is a failure. What a press opens is looked at and closed
//!   again: a list is audited row by row and closed by a second press, by
//!   Escape and by a press elsewhere; a dialog or a menu is audited and
//!   closed with Escape; a switch is put back. What comes and goes is
//!   expected to be animated.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::audit::{self, Finding};
use crate::client::{Area, Client, Res, State};
use crate::known;
use crate::motion::{self, Look, Motion, Verdict};
use crate::press::{self, Pressed, truthy};
use crate::report::Outcome;
use crate::tree::{Layout, Node, Rect};
use crate::world::{HOME_SIZE, SIZES, Size, World};

/// A screen of the window and what of it is audited.
#[derive(Clone, Copy, Debug, Default)]
pub struct Screen<'a> {
    pub name: &'a str,
    /// The element whose controls are pressed; `None` presses nothing.
    pub root: Option<&'a str>,
    /// Ids that are not pressed here; a `*` at an end stands for any
    /// text. Another step of the scenario presses them, or they end what
    /// the scenario needs.
    pub skip: &'a [&'a str],
    /// Ids that are drawn like the buttons beside them and rightly do
    /// nothing on this screen (a control for a room nobody is in).
    pub inert: &'a [&'a str],
    /// Ids whose element the layout audit leaves alone.
    pub ignore_layout: &'a [&'a str],
}

/// How a scenario gets to its screen, also again after a press led away.
pub type Enter<'a> = &'a dyn Fn(&Client) -> Res<()>;

/// A finding, the sizes it was seen at, and a picture of it.
pub type Seen = (Finding, Vec<String>, Option<PathBuf>);

/// What no audit presses: it closes or hides the window, leaves the
/// screen for good, removes something a later scenario needs, or makes
/// a key (the key scenarios press those by name, with the authenticator
/// of the driven client scripted for each).
const NEVER: [&str; 16] = [
    "window-close",
    "window-minimise",
    "window-maximise",
    "switch-*",
    "keys-add-passkey",
    "keys-add-hardware-key",
    "keys-use-another-identity",
    "key-home-passkey",
    "key-home-hardware-key",
    "*-remove",
    "*-delete",
    "*-revoke",
    "*-unban",
    "*-leave",
    "party-menu-*",
    "stream-fullscreen",
];

/// The classes of a control that shows the present choice: the page
/// that is open, the channel that is read.
const CHOSEN: [&str; 3] = ["current", "selected-channel", "selected"];

/// The fields of the state that are a panel beside the screen rather
/// than a layer over it: a press beside one need not close it, a second
/// press on its control does.
const PANELS: [&str; 1] = ["chat.drawer"];

/// The most controls of one screen that are pressed.
const MAX_CONTROLS: usize = 70;

/// The fields of the state that say something lies over the screen.
const OVERLAYS: [&str; 19] = [
    "hotkeys.capturing",
    "join",
    "trust",
    "prompt",
    "key_dialog",
    "share",
    "music_menu",
    "camera_menu",
    "channel_menu",
    "home_menu",
    "open_menu",
    "party_menu_open",
    "profile_card",
    "crop",
    "open_list",
    "renaming",
    "chat.menu",
    "chat.drawer",
    "emoji_picker",
];

/// The fields of the state that say which screen is shown.
const VIEW: [&str; 5] = [
    "switcher.view",
    "settings_page",
    "center",
    "onboarding._type",
    "party_settings.page",
];

/// Whether `id` matches `pattern`, where a `*` at either end stands for
/// any text.
#[must_use]
pub fn matches(pattern: &str, id: &str) -> bool {
    if let Some(suffix) = pattern.strip_prefix('*') {
        id.ends_with(suffix)
    } else if let Some(prefix) = pattern.strip_suffix('*') {
        id.starts_with(prefix)
    } else {
        pattern == id
    }
}

fn any_matches(patterns: &[&str], id: &str) -> bool {
    patterns.iter().any(|pattern| matches(pattern, id))
}

/// The size in screenshot pixels a [`Size`] asks of a window with this
/// state.
fn pixels(size: Size, state: &State) -> Option<(u32, u32)> {
    let scale = state.window["scale_factor"].as_f64().unwrap_or(1.0);
    match size {
        Size::Minimum => Some((
            state.window["min_width"].as_f64()? as u32,
            state.window["min_height"].as_f64()? as u32,
        )),
        Size::Logical(width, height) => Some((
            (f64::from(width) * scale).round() as u32,
            (f64::from(height) * scale).round() as u32,
        )),
        Size::Maximised => None,
    }
}

/// Puts the window back to the size it has between audits, and to
/// where it was started.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn home_size(client: &Client) -> Res<()> {
    client.go_home()?;
    let state = client.state()?;
    if let Some((width, height)) = pixels(Size::Logical(HOME_SIZE.0, HOME_SIZE.1), &state) {
        client.resize(width, height)?;
    }
    Ok(())
}

/// How far the right side of the element `inner` is from the right side
/// of `outer`, and how wide `outer` is, in logical pixels.
fn right_gap(layout: &Layout, inner: &str, outer: &str) -> Option<(f32, f32)> {
    let (inner, outer) = (layout.by_id(inner)?, layout.by_id(outer)?);
    Some((
        (outer.rect.right() - inner.rect.right()) / layout.scale,
        outer.rect.w / layout.scale,
    ))
}

/// How far the gap at the right edge of a row may differ between two
/// sizes of the window, in logical pixels: rounding.
const RIGHT_EDGE_TOLERANCE: f32 = 1.0;

/// What stands at the right edge of a row stays there when the rest of
/// the row gives way: for each pair of an element and its row, the gap
/// between their right sides is the same in the smallest window as at
/// the size a run works at. `what` names the elements in the report.
/// The window is at the size of a run again afterwards.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn right_edge_holds(
    world: &World,
    client: &Client,
    what: &str,
    pairs: &[(&str, &str)],
) -> Res<()> {
    let step = format!("{what} stay at the right edge in the smallest window");
    home_size(client)?;
    client.settle();
    let designed = client.layout()?;
    let Some((width, height)) = pixels(Size::Minimum, &client.state()?) else {
        world
            .report
            .skip(&step, "the client does not say how small its window gets");
        return Ok(());
    };
    client.resize(width, height)?;
    client.settle();
    let small = client.layout()?;
    let shots = client.shot_or_none(&format!("right-edge-{}", pairs[0].1));
    home_size(client)?;
    let mut said = Vec::new();
    let mut holds = true;
    for (inner, outer) in pairs {
        match (
            right_gap(&designed, inner, outer),
            right_gap(&small, inner, outer),
        ) {
            (Some((wanted, wide)), Some((found, narrow))) => {
                holds &= (found - wanted).abs() <= RIGHT_EDGE_TOLERANCE;
                said.push(format!(
                    "#{inner} ends {found:.1} px before the end of #{outer} ({narrow:.0} px wide) in the \
                     smallest window, {wanted:.1} px at the size of a run ({wide:.0} px wide)"
                ));
            }
            (at_home, at_least) => {
                holds = false;
                said.push(format!(
                    "#{inner} in #{outer} is there at the size of a run: {}; in the smallest window: {}",
                    at_home.is_some(),
                    at_least.is_some()
                ));
            }
        }
    }
    world.report.add(
        &step,
        if holds { Outcome::Pass } else { Outcome::Fail },
        said.join("; "),
        None,
        &shots,
    );
    Ok(())
}

/// Maximises the window on the monitor beside the main one, when there
/// is one, and says whether it is maximised now. [`home_size`] brings it
/// back.
fn maximise(world: &mut World, client: &Client) -> Res<bool> {
    let Some((x, y)) = world.side_place(client) else {
        return Ok(false);
    };
    client.move_window(x, y)?;
    client.window_mode("maximized")?;
    std::thread::sleep(Duration::from_millis(400));
    if let Some(wrong) = client.strayed()? {
        client.go_home()?;
        return Err(format!("the maximised window was put back at once: {wrong}").into());
    }
    Ok(client.main_window()?["maximized"] == true)
}

/// Reports what the audit of a layout found, one step per rule.
pub fn report_findings(world: &World, step: &str, seen: &[Seen], shots: &[PathBuf]) {
    if seen.is_empty() {
        world.report.add(step, Outcome::Pass, "", None, shots);
        return;
    }
    let mut by_rule: BTreeMap<(&'static str, Option<&'static str>), Vec<&Seen>> = BTreeMap::new();
    for entry in seen {
        by_rule
            .entry((entry.0.rule.name(), known::layout(&entry.1)))
            .or_default()
            .push(entry);
    }
    for ((rule, known), entries) in by_rule {
        let mut lines: Vec<String> = entries
            .iter()
            .take(10)
            .map(|(finding, sizes, _)| {
                let at = if sizes.is_empty() {
                    String::new()
                } else {
                    format!(" [at {}]", sizes.join(", "))
                };
                format!("{}{at}", finding.line())
            })
            .collect();
        if entries.len() > 10 {
            lines.push(format!("and {} more", entries.len() - 10));
        }
        let files: Vec<PathBuf> = entries
            .iter()
            .filter_map(|entry| entry.2.clone())
            .take(3)
            .collect();
        world.report.add(
            &format!("{step}: {rule}"),
            Outcome::Fail,
            lines.join("; "),
            known,
            &files,
        );
    }
}

/// Audits the layout of the screen the window shows, at every size.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn audit_layouts(world: &mut World, client: &Client, screen: &Screen<'_>) -> Res<()> {
    let sizes: Vec<Size> = if world.quick {
        vec![Size::Minimum]
    } else {
        SIZES.to_vec()
    };
    layouts_at(world, client, screen, &sizes, false)
}

/// Audits the dialog, the menu or the card that lies over the screen,
/// at every size: only what is in that layer is judged, since the screen
/// below it has an audit of its own. The layer has to be open.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn audit_overlay(world: &mut World, client: &Client, name: &str) -> Res<()> {
    let sizes: Vec<Size> = if world.quick {
        vec![Size::Minimum]
    } else {
        SIZES.to_vec()
    };
    let screen = Screen {
        name,
        ..Screen::default()
    };
    layouts_at(world, client, &screen, &sizes, true)
}

/// The layout of what the window shows at `sizes`: of the whole window,
/// or of the layer over it alone.
fn layouts_at(
    world: &mut World,
    client: &Client,
    screen: &Screen<'_>,
    sizes: &[Size],
    overlay: bool,
) -> Res<()> {
    let options = audit::Options {
        ignore: screen.ignore_layout,
    };
    let mut seen: Vec<Seen> = Vec::new();
    let mut shots = Vec::new();
    for &size in sizes {
        let label = size.label();
        let state = client.state()?;
        match pixels(size, &state) {
            Some((width, height)) => {
                let got = client.resize(width, height)?;
                if got.0.abs_diff(width) > 3 || got.1.abs_diff(height) > 3 {
                    world.report.fail(
                        &format!("{} takes the size {label}", screen.name),
                        format!(
                            "asked for {width}x{height} pixels, the window is {}x{}",
                            got.0, got.1
                        ),
                    );
                }
            }
            None => match maximise(world, client) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(fault) => {
                    world
                        .report
                        .fail(&format!("{} maximised", screen.name), fault.to_string());
                    continue;
                }
            },
        }
        client.settle();
        let layout = client.layout()?;
        let shot = client.shot(&format!("layout-{}-{label}", screen.name)).ok();
        shots.extend(shot.clone());
        let findings = if overlay {
            if !has_layer(&layout) {
                world.report.fail(
                    &format!(
                        "{} stays open when the window takes the size {label}",
                        screen.name
                    ),
                    "no dialog, menu or card is over the screen any more",
                );
                break;
            }
            overlay_findings(&layout, screen)
        } else {
            audit::audit(&layout, &options)
        };
        for finding in findings {
            let again = seen.iter().position(|known| {
                known.0.rule == finding.rule
                    && known.0.element == finding.element
                    && known.0.owner == finding.owner
            });
            if let Some(again) = again {
                seen[again].1.push(label.clone());
                continue;
            }
            // A picture of the first findings of a kind; the rest are on
            // the picture of the whole window.
            let pictured = seen
                .iter()
                .filter(|known| known.0.rule == finding.rule)
                .count();
            let crop = if pictured < 2 {
                client
                    .shot_of(
                        &format!("finding-{}-{}-{label}", screen.name, finding.rule.name()),
                        finding.rect,
                        60.0,
                    )
                    .ok()
            } else {
                None
            };
            seen.push((finding, vec![label.clone()], crop.or_else(|| shot.clone())));
        }
        if size == Size::Minimum && !overlay {
            scroll_check(world, client, screen, &layout)?;
        }
    }
    home_size(client)?;
    report_findings(world, &format!("layout of {}", screen.name), &seen, &shots);
    Ok(())
}

/// Turns the wheel over everything that holds more than it shows and
/// checks that its content moved.
fn scroll_check(world: &World, client: &Client, screen: &Screen<'_>, layout: &Layout) -> Res<()> {
    for scroller in audit::scrollers(layout) {
        if scroller.hidden < 12.0 {
            continue;
        }
        let Some(content) = scroller.content else {
            continue;
        };
        let seen = scroller.rect.intersection(&layout.window());
        let (x, y) = seen.center();
        let before = layout.nodes[content].rect.y;
        let place = |client: &Client| -> Res<f32> {
            Ok(client
                .layout()?
                .nodes
                .get(content)
                .map_or(before, |node| node.rect.y))
        };
        client.wheel(x, y, -240.0)?;
        let mut after = place(client)?;
        if (after - before).abs() < 1.0 {
            // The other way round, for a wheel that counts the other way.
            client.wheel(x, y, 480.0)?;
            after = place(client)?;
        }
        world.report.check(
            &format!(
                "{}: {} scrolls at the smallest size",
                screen.name, scroller.label
            ),
            (after - before).abs() >= 1.0,
            format!(
                "{:.0} pixels of its content are out of view; the wheel moved it by {:.0}",
                scroller.hidden,
                after - before
            ),
        );
        // Back to the top, whichever way the wheel counts.
        client.wheel(x, y, 6000.0)?;
        if (place(client)? - before).abs() >= 1.0 {
            client.wheel(x, y, -12000.0)?;
        }
    }
    Ok(())
}

/// What kind of control an element is, as far as the tree says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Button,
    Switch,
    /// Drawn like the buttons beside it, with nothing behind a press.
    Lookalike,
}

/// The track of the switch `node` holds: a pill about twice as wide as
/// high with one square in it, the knob.
fn switch_track<'a>(layout: &'a Layout, node: &'a Node) -> Option<&'a Node> {
    let scale = layout.scale;
    layout.descendants(node).find(|track| {
        let (width, height) = (track.rect.w / scale, track.rect.h / scale);
        (14.0..=30.0).contains(&height) && (1.5..=2.3).contains(&(width / height)) && {
            let knobs: Vec<&Node> = layout.children(track).collect();
            knobs.len() == 1
                && knobs[0].tag == "Rect"
                && (knobs[0].rect.w - knobs[0].rect.h).abs() < 2.0
                && knobs[0].rect.h >= track.rect.h * 0.55
        }
    })
}

/// Whether `node` holds the track and the knob of a switch.
fn is_switch(layout: &Layout, node: &Node) -> bool {
    switch_track(layout, node).is_some()
}

/// What came over `rect` between two layouts: the first element with an
/// id that `before` did not have, that is no part of the element `own`
/// and that covers a third of `rect` or more. A switch under a bar that
/// its own press brought in is not seen moving, whatever it does.
fn came_over(before: &Layout, after: &Layout, rect: &Rect, own: &str) -> Option<String> {
    let own_node = after.by_id(own)?;
    let mine: Vec<usize> = std::iter::once(own_node)
        .chain(after.ancestors(own_node))
        .chain(after.descendants(own_node))
        .map(|node| node.index)
        .collect();
    after
        .nodes
        .iter()
        .filter(|node| !mine.contains(&node.index))
        .filter(|node| node.id.as_deref().is_some_and(|id| !before.has(id)))
        .find(|node| after.visible_part(node).intersection(rect).area() >= rect.area() / 3.0)
        .map(Node::label)
}

/// Whether `node` shows the present choice: a press on it rightly
/// changes nothing.
fn is_chosen(node: &Node) -> bool {
    CHOSEN.iter().any(|class| node.has_class(class))
}

/// Whether `node` holds other controls: a surface that takes presses so
/// that they do not fall through, not a control.
fn holds_controls(layout: &Layout, node: &Node, buttons: &[String]) -> bool {
    layout.descendants(node).any(|inner| {
        inner
            .id
            .as_ref()
            .is_some_and(|inner| buttons.contains(inner))
    })
}

/// Whether `node` is drawn like a button beside it: same parent, same
/// kind of element, about the same size, with an icon or a text in it.
fn looks_like_button(layout: &Layout, node: &Node, buttons: &[String]) -> bool {
    if node.has_class("inert") || node.has_class("disabled") {
        return false;
    }
    let has_face = layout.descendants(node).any(|inner| {
        inner.tag == "Svg" || inner.text.as_deref().is_some_and(|text| !text.is_empty())
    });
    if !has_face {
        return false;
    }
    let Some(parent) = layout.parent(node) else {
        return false;
    };
    layout.children(parent).any(|sibling| {
        sibling.index != node.index
            && sibling.tag == node.tag
            && sibling.id.as_ref().is_some_and(|id| buttons.contains(id))
            && (sibling.rect.h - node.rect.h).abs() <= node.rect.h * 0.25
            && (sibling.rect.w - node.rect.w).abs() <= node.rect.w.max(sibling.rect.w) * 0.6
    })
}

/// The overlays that are open in `state` and were not in `baseline`.
fn new_overlays(baseline: Option<&State>, state: &State) -> Vec<&'static str> {
    OVERLAYS
        .into_iter()
        .filter(|field| {
            truthy(state.at(field)) && !baseline.is_some_and(|baseline| truthy(baseline.at(field)))
        })
        .collect()
}

fn view_of(state: &State) -> Vec<String> {
    VIEW.iter()
        .map(|field| state.at(field).to_string())
        .collect()
}

/// A point of the window where no control is: inside its bottom left
/// corner. A press there is a press beside whatever lies over the
/// screen. Not the title bar and not an edge: a press there begins to
/// move or to resize the window, which the system does in a loop of its
/// own that ends with a real mouse button.
#[must_use]
pub fn beside(layout: &Layout) -> (f32, f32) {
    (
        (crate::client::EDGE + 4.0) * layout.scale,
        layout.height - (crate::client::EDGE + 4.0) * layout.scale,
    )
}

/// The buttons that close a dialog, for one that neither Escape nor a
/// press beside it closes.
const WAYS_OUT: [&str; 10] = [
    "prompt-cancel",
    "prompt-close",
    "join-cancel",
    "trust-cancel",
    "new-code-close",
    "key-dialog-cancel",
    "crop-cancel",
    "share-cancel",
    "music-cancel",
    "composer-mode-cancel",
];

/// Closes what lies over the screen since `baseline` (everything,
/// without one): with Escape, then with a press beside it, then with its
/// own button. Answers with what Escape left open.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn dismiss(client: &Client, baseline: Option<&State>) -> Res<Vec<&'static str>> {
    let mut open = new_overlays(baseline, &client.state()?);
    if open.is_empty() {
        return Ok(open);
    }
    // One Escape for each layer: a list in a dialog closes first.
    for _ in 0..open.len() {
        client.escape()?;
        std::thread::sleep(Duration::from_millis(60));
    }
    let stuck = new_overlays(baseline, &client.state()?);
    open.clone_from(&stuck);
    for _ in 0..3 {
        if open.is_empty() {
            break;
        }
        let layout = client.layout()?;
        let (x, y) = beside(&layout);
        client.click_at(x, y)?;
        client.settle();
        open = new_overlays(baseline, &client.state()?);
    }
    if !open.is_empty() {
        for id in WAYS_OUT {
            let _ = client.click_if_there(id);
        }
    }
    // A drawer of the chat closes by the button that opened it.
    let state = client.state()?;
    if new_overlays(baseline, &state).contains(&"chat.drawer") {
        let opener = if state.at("chat.drawer").to_string().contains("Search") {
            "chat-search"
        } else {
            "chat-pinned"
        };
        let _ = client.click_if_there(opener);
    }
    Ok(stuck)
}

/// Closes what a press opened and goes back to the screen when the press
/// led away.
fn restore(client: &Client, baseline: &State, enter: Enter<'_>) -> Res<()> {
    dismiss(client, Some(baseline))?;
    let state = client.state()?;
    if !new_overlays(Some(baseline), &state).is_empty() || view_of(&state) != view_of(baseline) {
        enter(client)?;
    }
    Ok(())
}

/// Reports whether a change was animated.
pub fn expect_animated(world: &World, step: &str, motion: &Motion) -> bool {
    let animated = motion.verdict() == Verdict::Animated;
    if !animated && let Some(unseen) = motion.unseen() {
        world.report.add(
            step,
            Outcome::Skip,
            unseen,
            None,
            std::slice::from_ref(&motion.sheet),
        );
        return false;
    }
    world.report.check_known(
        step,
        animated,
        if animated {
            motion.summary()
        } else {
            format!("not animated: {}", motion.summary())
        },
        known::motion(step),
        std::slice::from_ref(&motion.sheet),
    )
}

/// Looks at the window of `client` until the element `id` has come
/// (`comes`) or gone and the toolkit's animations are over, or `limit`
/// has passed: what [`motion::watched`] judges. For a window that shows
/// a live picture, of which a recording keeps no frames.
///
/// # Errors
///
/// When the client does not answer.
pub fn watch(client: &Client, id: &str, comes: bool, limit: Duration) -> Res<Vec<Look>> {
    let started = Instant::now();
    let mut looks = Vec::new();
    let mut changed: Option<Instant> = None;
    loop {
        let rest = client.rest()?;
        let there = client.layout()?.has(id);
        looks.push(Look {
            at_ms: started.elapsed().as_secs_f64() * 1000.0,
            animating: rest.animating,
            there,
        });
        if there == comes {
            let since = changed.get_or_insert_with(Instant::now).elapsed();
            if (!rest.animating && since >= Duration::from_millis(60))
                || since >= Duration::from_secs(1)
            {
                break;
            }
        }
        if started.elapsed() >= limit {
            break;
        }
    }
    Ok(looks)
}

/// Reports whether what [`watch`] looked at came or went animated.
pub fn expect_watched(world: &World, step: &str, looks: &[Look], comes: bool) -> bool {
    let (verdict, ran) = motion::watched(looks, comes);
    let said = match verdict {
        Verdict::Animated => format!(
            "an animation of the toolkit ran for {ran:.0} ms around the change; the element {} {:.0} ms after \
             the first look ({} looks)",
            if comes { "was there" } else { "was gone" },
            looks
                .iter()
                .find(|look| look.there == comes)
                .map_or(0.0, |look| look.at_ms),
            looks.len()
        ),
        Verdict::JumpCut => format!(
            "not animated: it {} with no animation of the toolkit around it (the longest ran {ran:.0} ms; {} \
             looks)",
            if comes { "was there" } else { "was gone" },
            looks.len()
        ),
        Verdict::Still => format!(
            "not animated: it never {} in {} looks",
            if comes { "came" } else { "went" },
            looks.len()
        ),
    };
    world.report.check_known(
        step,
        verdict == Verdict::Animated,
        said,
        known::motion(step),
        &[],
    )
}

/// Removes the contact sheet of a press nothing is said about.
pub fn discard(motion: &Motion) {
    let _ = std::fs::remove_file(&motion.sheet);
}

/// Presses every control of the screen.
///
/// # Errors
///
/// When the client cannot be driven.
pub fn audit_controls(
    world: &mut World,
    client: &Client,
    screen: &Screen<'_>,
    enter: Enter<'_>,
) -> Res<()> {
    let Some(root_id) = screen.root else {
        return Ok(());
    };
    client.settle();
    let layout = client.layout()?;
    let Some(root) = layout.by_id(root_id) else {
        world.report.fail(
            &format!("{} has #{root_id}", screen.name),
            "the element is not there",
        );
        return Ok(());
    };
    let buttons = client.buttons()?;
    let mut controls: Vec<(String, Kind)> = Vec::new();
    for node in std::iter::once(root).chain(layout.descendants(root)) {
        let Some(id) = node.id.as_deref() else {
            continue;
        };
        if any_matches(&NEVER, id)
            || any_matches(screen.skip, id)
            || node.rect.area() < 16.0
            || node.dropped
            // What is chosen already: a press on it rightly changes
            // nothing.
            || is_chosen(node)
        {
            continue;
        }
        if holds_controls(&layout, node, &buttons) {
            continue;
        }
        let kind = if buttons.iter().any(|button| button == id) {
            if is_switch(&layout, node) {
                Kind::Switch
            } else {
                Kind::Button
            }
        } else if !any_matches(screen.inert, id) && looks_like_button(&layout, node, &buttons) {
            Kind::Lookalike
        } else {
            continue;
        };
        controls.push((id.to_owned(), kind));
    }
    if controls.len() > MAX_CONTROLS {
        world.report.skip(
            &format!("{}: controls beyond the first {MAX_CONTROLS}", screen.name),
            format!(
                "{} controls, {} not pressed",
                controls.len(),
                controls.len() - MAX_CONTROLS
            ),
        );
        controls.truncate(MAX_CONTROLS);
    }
    world.report.pass(
        &format!("{} lists its controls", screen.name),
        format!("{} to press", controls.len()),
    );
    let baseline = client.state()?;
    let mut lists = Vec::new();
    for (id, kind) in controls {
        if !client.layout()?.has(&id) {
            enter(client)?;
            if !client.layout()?.has(&id) {
                // It was there for another control's sake: a row that a
                // press removed.
                continue;
            }
        }
        // What an earlier press of this audit made the present choice
        // (the row of a list that was moved to its top) is no control
        // to press any more.
        let now = client.layout()?;
        if now
            .by_id(&id)
            .is_some_and(|node| is_chosen(node) || holds_controls(&now, node, &buttons))
        {
            continue;
        }
        let step = format!("{}: #{id}", screen.name);
        let outcome = match kind {
            Kind::Switch => switch(world, client, &step, &id).map(|()| false),
            Kind::Button | Kind::Lookalike => {
                button(world, client, screen, &step, &id, kind, &baseline)
            }
        };
        match outcome {
            Ok(true) => lists.push(id.clone()),
            Ok(false) => {}
            Err(fault) => world.report.add(
                &step,
                Outcome::Fail,
                format!("could not be pressed: {fault}"),
                None,
                &client.shot_or_none(&format!("{}-{id}", screen.name)),
            ),
        }
        restore(client, &baseline, enter)?;
    }
    lists_at_smallest(world, client, screen, enter, &lists)
}

/// The lists of a screen once more at the smallest size the window
/// takes, where a control has the least room: the rows of each list are
/// whole, and so is what the closed control says.
fn lists_at_smallest(
    world: &World,
    client: &Client,
    screen: &Screen<'_>,
    enter: Enter<'_>,
    lists: &[String],
) -> Res<()> {
    if lists.is_empty() {
        return Ok(());
    }
    let Some((width, height)) = pixels(Size::Minimum, &client.state()?) else {
        return Ok(());
    };
    let looked = (|| -> Res<()> {
        for id in lists {
            // The way to a screen may put the window back to its usual
            // size: the size is asked for after it.
            enter(client)?;
            let got = client.resize(width, height)?;
            if !client.layout()?.has(id) {
                continue;
            }
            if got.0.abs_diff(width) > 3 || got.1.abs_diff(height) > 3 {
                world.report.fail(
                    &format!("{}: #{id}: the window takes its smallest size", screen.name),
                    format!(
                        "asked for {width}x{height} pixels, the window is {}x{}",
                        got.0, got.1
                    ),
                );
                continue;
            }
            let step = format!(
                "{}: #{id}: at the smallest size of the window its list shows its rows whole",
                screen.name
            );
            let opened = press::press(client, id, &format!("list-{id}-smallest"), &Area::Window)?;
            discard(&opened.motion);
            if !truthy(opened.after.at("open_list")) {
                world.report.fail(&step, "the list did not open");
                continue;
            }
            let shot = client.shot(&format!("list-{id}-open-smallest")).ok();
            let (labels, mut problems) = list_problems(&opened.layout);
            // What the control itself says, beside its open list.
            problems.extend(
                audit::audit(&opened.layout, &audit::Options::default())
                    .into_iter()
                    .filter(|finding| finding.owner.as_deref() == Some(id.as_str()))
                    .map(|finding| finding.line()),
            );
            world.report.check_known(
                &step,
                problems.is_empty(),
                if problems.is_empty() {
                    labels.join(" | ")
                } else {
                    problems.join("; ")
                },
                None,
                &shot.into_iter().collect::<Vec<_>>(),
            );
            client.escape()?;
            if truthy(client.state()?.at("open_list")) {
                dismiss(client, None)?;
            }
        }
        Ok(())
    })();
    home_size(client)?;
    looked
}

/// What the rows of the open list say, and what is wrong with them:
/// every row is in the window and in the list, and its text has room.
fn list_problems(layout: &Layout) -> (Vec<String>, Vec<String>) {
    let rows = list_rows(layout);
    let mut problems = Vec::new();
    if rows.is_empty() {
        problems.push("the list has no rows".to_owned());
    }
    let window = layout.window();
    for row in &rows {
        let out = row.rect.outside(&window);
        let in_scroll = layout.ancestors(row).any(Node::is_scroll);
        if !in_scroll && out.iter().any(|side| *side > audit::TOLERANCE) {
            problems.push(format!("{} reaches out of the window", row.label()));
        }
    }
    problems.extend(
        audit::audit(layout, &audit::Options::default())
            .into_iter()
            .filter(|finding| {
                finding
                    .owner
                    .as_deref()
                    .is_some_and(|owner| owner.starts_with("list-option") || owner == "list-popup")
            })
            .map(|finding| finding.line()),
    );
    let labels = rows.iter().map(|row| layout.text_of(row)).collect();
    (labels, problems)
}

/// A switch: it changes, it moves while it does, and a second press puts
/// it back.
///
/// What is recorded is the switch itself, its track and a little around
/// it, not the row it is in: a row also holds what a press changes at
/// once (a "Changed" mark, a line that says what the switch does now),
/// and a bar that the press brings in may come over it.
fn switch(world: &World, client: &Client, step: &str, id: &str) -> Res<()> {
    let name = format!("switch-{id}");
    client.reach(id)?;
    let before = client.layout()?;
    let (track, area) = switch_area(&before, id);
    let was_on = before.by_id(id).is_some_and(|node| node.has_class("on"));
    let first = press::press(client, id, &name, &area)?;
    let now_on = first
        .layout
        .by_id(id)
        .is_some_and(|node| node.has_class("on"));
    let toggled = now_on != was_on || !first.changed.is_empty();
    world.report.check_known(
        &format!("{step} toggles"),
        toggled && first.did_something(),
        first.effect(),
        known::dead_control(id),
        std::slice::from_ref(&first.motion.sheet),
    );
    if !first.did_something() {
        return Ok(());
    }
    // Something the press brought in lies over the switch: the way back
    // is judged instead, on which that something leaves.
    let covered = track.and_then(|seen| came_over(&before, &first.layout, &seen, id));
    if covered.is_none() {
        expect_animated(world, &format!("{step} moves when toggled"), &first.motion);
    }
    let second = press::press(client, id, &format!("{name}-back"), &area)?;
    let back_on = second
        .layout
        .by_id(id)
        .is_some_and(|node| node.has_class("on"));
    world.report.check(
        &format!("{step} toggles back"),
        back_on == was_on && second.did_something(),
        second.effect(),
    );
    discard(&second.motion);
    let (Some(over), Some(seen)) = (covered, track) else {
        return Ok(());
    };
    // The switch was under what its press brought in. Once more from
    // further up its list, where that may not reach.
    let (x, y) = seen.center();
    client.wheel(x, y, seen.h * 6.0)?;
    let moved = client.layout()?;
    let (track, area) = switch_area(&moved, id);
    let again = press::press(client, id, &format!("{name}-higher"), &area)?;
    match track.and_then(|seen| came_over(&moved, &again.layout, &seen, id)) {
        None if track.is_some_and(|now| (now.y - seen.y).abs() > 1.0) => {
            let _ = std::fs::remove_file(&first.motion.sheet);
            expect_animated(
                world,
                &format!("{step} moves when toggled"),
                &again.motion,
            );
        }
        _ => world.report.add(
            &format!("{step} moves when toggled"),
            Outcome::Skip,
            format!(
                "{over} comes over the switch when it is pressed, also with its list scrolled as far as it \
                 goes: the switch is not seen while it changes"
            ),
            None,
            &[first.motion.sheet.clone(), again.motion.sheet.clone()],
        ),
    }
    let back = press::press(client, id, &format!("{name}-higher-back"), &area)?;
    discard(&back.motion);
    Ok(())
}

/// The part of the window a switch is recorded in: its track with a
/// little around it, and the track itself as far as it is seen. A
/// control without a track is recorded whole.
fn switch_area(layout: &Layout, id: &str) -> (Option<Rect>, Area) {
    let track = layout
        .by_id(id)
        .and_then(|row| switch_track(layout, row))
        .map(|track| layout.visible_part(track))
        .filter(|seen| seen.area() > 0.0);
    let area = match track {
        Some(seen) => {
            let margin = 4.0 * layout.scale;
            Area::Rect(
                Rect::new(
                    seen.x - margin,
                    seen.y - margin,
                    seen.w + 2.0 * margin,
                    seen.h + 2.0 * margin,
                )
                .intersection(&layout.window()),
            )
        }
        None => Area::Element {
            id: id.to_owned(),
            margin: 6.0,
        },
    };
    (track, area)
}

/// A button: it does something, and what it opens is looked at. Says
/// whether what it opened is a list.
fn button(
    world: &World,
    client: &Client,
    screen: &Screen<'_>,
    step: &str,
    id: &str,
    kind: Kind,
    baseline: &State,
) -> Res<bool> {
    let name = format!("press-{id}");
    let pressed = press::press(client, id, &name, &Area::Window)?;
    if !pressed.did_something() {
        let what = if kind == Kind::Lookalike {
            "drawn like the buttons beside it, and nothing is behind a press"
        } else {
            "a press does nothing"
        };
        let mut files = vec![pressed.motion.sheet.clone()];
        if let Some(node) = pressed.layout.by_id(id) {
            files.extend(client.shot_of(&format!("dead-{id}"), node.rect, 90.0));
        }
        world.report.add(
            step,
            Outcome::Fail,
            format!("{what}: {}", pressed.effect()),
            known::dead_control(id),
            &files,
        );
        return Ok(false);
    }
    world.report.pass(step, pressed.effect());
    if pressed.opened("open_list") {
        list(world, client, step, id, &pressed)?;
        return Ok(true);
    }
    let opened = new_overlays(Some(baseline), &pressed.after);
    if let Some(field) = opened.first() {
        let shot = client
            .shot(&format!("{}-{id}-opens-{field}", screen.name))
            .ok();
        expect_animated(
            world,
            &format!("{step}: what it opens ({field}) comes in animated"),
            &pressed.motion,
        );
        let mut seen: Vec<Seen> = overlay_findings(&pressed.layout, screen)
            .into_iter()
            .map(|finding| (finding, Vec::new(), shot.clone()))
            .collect();
        let mut shots: Vec<PathBuf> = shot.into_iter().collect();
        // Once more at the smallest size of the window, where a dialog
        // has the least room.
        if let Some((width, height)) = pixels(Size::Minimum, &pressed.after) {
            client.resize(width, height)?;
            let small = client.layout()?;
            if has_layer(&small) {
                let shot = client
                    .shot(&format!("{}-{id}-opens-{field}-minimum", screen.name))
                    .ok();
                for finding in overlay_findings(&small, screen) {
                    let again = seen.iter().any(|known| {
                        known.0.rule == finding.rule
                            && known.0.element == finding.element
                            && known.0.owner == finding.owner
                    });
                    if !again {
                        seen.push((finding, vec!["minimum".to_owned()], shot.clone()));
                    }
                }
                shots.extend(shot);
            }
            home_size(client)?;
        }
        report_findings(
            world,
            &format!("{step}: layout of what it opens ({field})"),
            &seen,
            &shots,
        );
        closes(world, client, step, field, &name, id)?;
        return Ok(false);
    }
    if view_of(&pressed.before) != view_of(&pressed.after) {
        expect_animated(
            world,
            &format!("{step}: the change of view is animated"),
            &pressed.motion,
        );
        return Ok(false);
    }
    if pressed.changed.iter().any(|field| field == "toasts") {
        notice(world, client, step, id, &pressed)?;
        return Ok(false);
    }
    discard(&pressed.motion);
    Ok(false)
}

/// How long the notices get to leave once each was pressed: a notice
/// that takes no press goes by itself after six seconds.
const NOTICES_LEAVE: Duration = Duration::from_secs(8);

/// The panels of the notices that show: `toast-{number}`.
fn notice_panels(layout: &Layout) -> Vec<&Node> {
    layout
        .with_prefix("toast-")
        .into_iter()
        .filter(|node| {
            node.id
                .as_deref()
                .and_then(|id| id.strip_prefix("toast-"))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
                })
        })
        .collect()
}

/// Where the first notice of the column stands when the newest of
/// `layout` is the only one: at the top of the column, as large as the
/// newest.
fn notice_place(layout: &Layout) -> Option<Rect> {
    let panels = notice_panels(layout);
    let number = |node: &&Node| {
        node.id
            .as_deref()
            .and_then(|id| id.strip_prefix("toast-"))
            .and_then(|number| number.parse::<u64>().ok())
    };
    let newest = panels.iter().copied().max_by_key(|node| number(node))?;
    let top = panels
        .iter()
        .map(|node| node.rect.y)
        .fold(f32::INFINITY, f32::min);
    let margin = 8.0 * layout.scale;
    let place = Rect::new(
        newest.rect.x - margin,
        top - margin,
        newest.rect.w + 2.0 * margin,
        newest.rect.h + 2.0 * margin,
    )
    .intersection(&layout.window());
    (place.area() > 0.0).then_some(place)
}

/// Sends every notice away with a press on it, and waits until none is
/// left in the window. Says whether none is.
fn clear_notices(client: &Client) -> Res<bool> {
    for panel in notice_panels(&client.layout()?) {
        let (x, y) = panel.rect.center();
        client.click_at(x, y)?;
    }
    let gone = client
        .wait_layout("the notices to leave", NOTICES_LEAVE, |layout| {
            notice_panels(layout).is_empty()
        })
        .is_ok();
    client.settle();
    Ok(gone)
}

/// The notice a press brought comes in animated.
///
/// The recording of the press is of the whole window: what was pressed
/// changes at once in it beside the notice, and which of the two jumped
/// it does not tell. So the notice is recorded by itself: the notices
/// are sent away, and the control is pressed once more with nothing
/// recorded but the place the notice comes to.
fn notice(world: &World, client: &Client, step: &str, id: &str, pressed: &Pressed) -> Res<()> {
    let label = format!("{step}: its notice comes in animated");
    let place = notice_place(&pressed.layout);
    let cleared = clear_notices(client)?;
    let there = client.layout()?.has(id);
    let (Some(place), true, true) = (place, cleared, there) else {
        // Nothing to record by itself: the recording of the window says
        // what it can.
        if pressed.motion.mixed() {
            world.report.add(
                &label,
                Outcome::Skip,
                format!(
                    "the notice could not be recorded by itself (its place was found: {}; the notices before \
                     it left: {cleared}; #{id} is still there: {there}), and the recording of the whole \
                     window holds an animation and one frame that carries most of the change ({})",
                    place.is_some(),
                    pressed.motion.summary()
                ),
                None,
                std::slice::from_ref(&pressed.motion.sheet),
            );
        } else {
            expect_animated(world, &label, &pressed.motion);
        }
        return Ok(());
    };
    let again = press::press(client, id, &format!("notice-of-{id}"), &Area::Rect(place))?;
    if again.changed.iter().any(|field| field == "toasts") {
        discard(&pressed.motion);
        expect_animated(world, &label, &again.motion);
    } else {
        world.report.add(
            &label,
            Outcome::Skip,
            format!(
                "a second press, made to record the notice by itself, brought none ({}); the recording of \
                 the whole window at the first press: {}",
                again.effect(),
                pressed.motion.summary()
            ),
            None,
            &[pressed.motion.sheet.clone(), again.motion.sheet.clone()],
        );
    }
    Ok(())
}

/// What a press opened closes with Escape and with a press beside it,
/// and goes out animated.
fn closes(
    world: &World,
    client: &Client,
    step: &str,
    field: &'static str,
    name: &str,
    opener: &str,
) -> Res<()> {
    let (state, mut motion) = press::key_recorded(client, "Escape", &format!("{name}-escape"))?;
    let mut closed = !truthy(state.at(field));
    world.report.check_known(
        &format!("{step}: Escape closes what it opens ({field})"),
        closed,
        if closed {
            String::new()
        } else {
            format!("{field} is still open")
        },
        known::escape(field),
        &[],
    );
    if !closed && PANELS.contains(&field) {
        discard(&motion);
        let again = press::press(
            client,
            opener,
            &format!("{name}-second-press"),
            &Area::Window,
        )?;
        closed = !truthy(again.after.at(field));
        world.report.check(
            &format!("{step}: a second press closes what it opens ({field})"),
            closed,
            if closed {
                String::new()
            } else {
                format!("{field} is still open")
            },
        );
        motion = again.motion;
    } else if !closed {
        discard(&motion);
        let layout = client.layout()?;
        let beside = press::press_at(
            client,
            beside(&layout),
            &format!("{name}-press-beside"),
            &Area::Window,
        )?;
        closed = !truthy(beside.after.at(field));
        world.report.check(
            &format!("{step}: a press beside it closes what it opens ({field})"),
            closed,
            if closed {
                String::new()
            } else {
                format!("{field} is still open")
            },
        );
        motion = beside.motion;
    }
    if closed {
        expect_animated(
            world,
            &format!("{step}: what it opens ({field}) goes out animated"),
            &motion,
        );
    } else {
        discard(&motion);
    }
    Ok(())
}

/// Whether an id names a layer that lies over a screen. A card is not
/// one by its name: the pages are made of cards, and the card of a
/// member lies in a layer of its own.
fn is_layer(id: &str) -> bool {
    id.ends_with("-layer")
        || id.ends_with("-menu")
        || id.ends_with("-dialog")
        || id == "list-popup"
        || id == "emoji-picker"
}

/// Whether a layer lies over the screen.
fn has_layer(layout: &Layout) -> bool {
    layout
        .nodes
        .iter()
        .any(|node| node.id.as_deref().is_some_and(is_layer))
}

/// What the audit finds in the layers that lie over a screen: the screen
/// itself was audited at every size.
pub fn overlay_findings(layout: &Layout, screen: &Screen<'_>) -> Vec<Finding> {
    let layers: Vec<Rect> = layout
        .nodes
        .iter()
        .filter(|node| node.id.as_deref().is_some_and(is_layer))
        .map(|node| node.rect)
        .collect();
    audit::audit(
        layout,
        &audit::Options {
            ignore: screen.ignore_layout,
        },
    )
    .into_iter()
    .filter(|finding| {
        let (x, y) = finding.rect.center();
        layers.iter().any(|layer| layer.contains(x, y))
    })
    .filter(|finding| {
        finding.owner.as_deref().is_some_and(|owner| {
            layout.by_id(owner).is_some_and(|node| {
                std::iter::once(node)
                    .chain(layout.ancestors(node))
                    .any(|above| above.id.as_deref().is_some_and(is_layer))
            })
        })
    })
    .collect()
}

/// The rows of the open list.
fn list_rows(layout: &Layout) -> Vec<&Node> {
    layout
        .with_prefix("list-option-")
        .into_iter()
        .filter(|row| {
            row.id
                .as_deref()
                .and_then(|id| id.strip_prefix("list-option-"))
                .is_some_and(|rest| rest.chars().all(|character| character.is_ascii_digit()))
        })
        .collect()
}

fn open_or_closed(open: bool, closed: bool) -> String {
    if !open {
        "the list did not open again".to_owned()
    } else if closed {
        String::new()
    } else {
        "the list is still open".to_owned()
    }
}

/// A list that a press opened: its rows, and the three ways to close it.
fn list(world: &World, client: &Client, step: &str, id: &str, opened: &Pressed) -> Res<()> {
    let name = format!("list-{id}");
    expect_animated(
        world,
        &format!("{step}: its list opens animated"),
        &opened.motion,
    );
    let layout = &opened.layout;
    let rows = list_rows(layout);
    let shot = client.shot(&format!("{name}-open")).ok();
    let (labels, problems) = list_problems(layout);
    world.report.check_known(
        &format!("{step}: its list shows its {} rows whole", labels.len()),
        problems.is_empty(),
        if problems.is_empty() {
            labels.join(" | ")
        } else {
            problems.join("; ")
        },
        None,
        &shot.into_iter().collect::<Vec<_>>(),
    );

    // A second press on the control closes the list.
    let again = press::press(client, id, &format!("{name}-second-press"), &Area::Window)?;
    let closed = !truthy(again.after.at("open_list"));
    world.report.check_known(
        &format!("{step}: a second press closes its list"),
        closed,
        if closed {
            String::new()
        } else {
            "the list is still open".to_owned()
        },
        None,
        std::slice::from_ref(&again.motion.sheet),
    );
    if closed {
        expect_animated(
            world,
            &format!("{step}: its list closes animated"),
            &again.motion,
        );
        client.click(id)?;
    }
    // Escape closes it.
    let open = truthy(client.state()?.at("open_list"));
    client.escape()?;
    let closed = !truthy(client.state()?.at("open_list"));
    world.report.check(
        &format!("{step}: Escape closes its list"),
        open && closed,
        open_or_closed(open, closed),
    );
    // A press elsewhere closes it.
    if closed {
        client.click(id)?;
    }
    let open = truthy(client.state()?.at("open_list"));
    let (x, y) = beside(layout);
    client.click_at(x, y)?;
    client.settle();
    let closed = !truthy(client.state()?.at("open_list"));
    world.report.check(
        &format!("{step}: a press elsewhere closes its list"),
        open && closed,
        open_or_closed(open, closed),
    );
    if !closed {
        // Its own control is the way left.
        client.click(id)?;
    }
    // A row can be chosen, and the control then says so.
    if rows.len() >= 2 {
        choose_row(world, client, step, id)?;
    }
    Ok(())
}

/// Chooses another row of a list and puts the first one back.
fn choose_row(world: &World, client: &Client, step: &str, id: &str) -> Res<()> {
    let shown_before = client.layout()?.text_in(id);
    client.click(id)?;
    let layout = client.layout()?;
    // A row the control does not show already.
    let target = list_rows(&layout)
        .into_iter()
        .find(|row| {
            let label = layout.text_of(row);
            !label.trim().is_empty() && !shown_before.contains(label.trim())
        })
        .and_then(|row| row.id.clone());
    let Some(target) = target else {
        client.escape()?;
        return Ok(());
    };
    let label = layout.text_in(&target);
    client.click(&target)?;
    std::thread::sleep(Duration::from_millis(150));
    let state = client.state()?;
    let shown = client.layout()?.text_in(id);
    world.report.check_known(
        &format!("{step}: a chosen row closes its list and is what the control shows"),
        !truthy(state.at("open_list")) && shown.contains(label.trim()),
        format!(
            "chose \"{}\"; the control showed \"{}\" and now shows \"{}\"",
            label.trim(),
            shown_before.trim(),
            shown.trim()
        ),
        known::dead_control(id),
        &[],
    );
    if truthy(state.at("open_list")) {
        client.escape()?;
    }
    // Back to the row it had.
    if shown != shown_before {
        client.click(id)?;
        let layout = client.layout()?;
        let original = list_rows(&layout)
            .into_iter()
            .find(|row| {
                let label = layout.text_of(row);
                !label.trim().is_empty() && shown_before.contains(label.trim())
            })
            .and_then(|row| row.id.clone());
        match original {
            Some(original) => client.click(&original)?,
            None => client.escape()?,
        }
    }
    Ok(())
}

/// Audits a screen: goes there, audits its layout at every size, and
/// presses its controls.
///
/// # Errors
///
/// When the screen cannot be reached or the client cannot be driven.
pub fn audit(world: &mut World, client: &Client, screen: &Screen<'_>, enter: Enter<'_>) -> Res<()> {
    enter(client)?;
    audit_layouts(world, client, screen)?;
    enter(client)?;
    audit_controls(world, client, screen, enter)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_pattern_matches_by_its_ends() {
        assert!(matches("switch-*", "switch-home"));
        assert!(matches("*-remove", "key-3-remove"));
        assert!(matches("window-close", "window-close"));
        assert!(!matches("window-close", "window-closed"));
        assert!(!matches("*-remove", "remove-key"));
        assert!(any_matches(&NEVER, "keys-add-passkey"));
        assert!(!any_matches(&NEVER, "voice-test-microphone"));
    }

    fn state(window: serde_json::Value, state: serde_json::Value) -> State {
        State {
            hash: String::new(),
            state,
            system: json!({}),
            window,
        }
    }

    #[test]
    fn a_size_is_asked_in_pixels_of_the_screenshot() {
        let at = state(
            json!({"scale_factor": 1.5, "min_width": 1530.0, "min_height": 960.0}),
            json!({}),
        );
        assert_eq!(pixels(Size::Minimum, &at), Some((1530, 960)));
        assert_eq!(pixels(Size::Logical(1280, 720), &at), Some((1920, 1080)));
        assert_eq!(pixels(Size::Maximised, &at), None);
    }

    #[test]
    fn what_opened_since_the_baseline_is_an_overlay() {
        let baseline = state(
            json!({}),
            json!({"join": null, "party_menu_open": false, "chat": {"menu": null}, "open_list": "Language"}),
        );
        let now = state(
            json!({}),
            json!({"join": {"code": ""}, "party_menu_open": true, "chat": {"menu": 4}, "open_list": "Language"}),
        );
        assert_eq!(
            new_overlays(Some(&baseline), &now),
            ["join", "party_menu_open", "chat.menu"]
        );
        assert_eq!(new_overlays(Some(&baseline), &baseline), Vec::<&str>::new());
        assert_eq!(new_overlays(None, &baseline), ["open_list"]);
    }

    fn switch_tree(knob: [f32; 4]) -> Layout {
        Layout::from_json(&json!({
            "scale_factor": 1.5, "width": 2160.0, "height": 1350.0,
            "nodes": [
                {"i": 0, "p": null, "d": 0, "tag": "Row", "x": 1323, "y": 500, "w": 777, "h": 140},
                {"i": 1, "p": 0, "d": 1, "tag": "Row", "id": "voice-noise-suppression", "x": 1323, "y": 579, "w": 777, "h": 54},
                {"i": 2, "p": 1, "d": 2, "tag": "Text", "text": "Noise suppression", "x": 1323, "y": 579, "w": 159, "h": 25},
                {"i": 3, "p": 1, "d": 2, "tag": "Row", "x": 2046, "y": 591, "w": 54, "h": 30},
                {"i": 4, "p": 3, "d": 3, "tag": "Rect", "x": knob[0], "y": knob[1], "w": knob[2], "h": knob[3]},
                {"i": 5, "p": 0, "d": 1, "tag": "Row", "id": "voice-test", "x": 1323, "y": 500, "w": 700, "h": 54},
                {"i": 6, "p": 5, "d": 2, "tag": "Text", "text": "Test", "x": 1330, "y": 510, "w": 40, "h": 25}
            ]
        }))
    }

    #[test]
    fn a_pill_with_a_knob_is_a_switch() {
        let layout = switch_tree([2073.0, 594.0, 24.0, 24.0]);
        let row = layout.by_id("voice-noise-suppression").expect("the row");
        assert!(is_switch(&layout, row));
        assert!(!is_switch(
            &layout,
            layout.by_id("voice-test").expect("the row")
        ));
        // A wide rectangle in a pill is a bar, not a knob.
        let layout = switch_tree([2046.0, 594.0, 50.0, 24.0]);
        let row = layout.by_id("voice-noise-suppression").expect("the row");
        assert!(!is_switch(&layout, row));
    }

    #[test]
    fn an_element_like_the_button_beside_it_is_a_lookalike() {
        let layout = switch_tree([2073.0, 594.0, 24.0, 24.0]);
        let buttons = vec!["voice-noise-suppression".to_owned()];
        let test = layout.by_id("voice-test").expect("the row");
        assert!(looks_like_button(&layout, test, &buttons));
        // Not when nothing beside it is a button.
        assert!(!looks_like_button(&layout, test, &[]));
    }
}

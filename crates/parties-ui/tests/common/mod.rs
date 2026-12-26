//! The headless harness the test files share: the tree is built and laid
//! out without a window, and driven with the same pointer input a person
//! gives it.
//!
//! The window of [`Harness::with`] moves as little as a window can
//! (reduced motion): what a test finds after a pass is where it stays. A
//! test of the motion itself takes [`Harness::moving`], whose clock stands
//! still until the test moves it with [`Harness::advance`].

#![allow(dead_code, reason = "each test file uses its own part of the harness")]

pub mod at_rest;
pub mod audit;
pub mod chat;
pub mod entrance;
pub mod key;
pub mod links;
pub mod looks;
pub mod own;
pub mod people;
pub mod phone;
pub mod phone_chat;
pub mod room;
pub mod screens;
pub mod strip;
pub mod viewer;
pub mod voice;

use std::time::{Duration, Instant};

use lurq::{
    app::{App, Tree, events::MouseButton},
    layout::quad::Quad,
};
use parties_ui::{
    Shell, ShellModel,
    fixtures::{self, Pictures},
    model::{PartySettingsPage, SettingsPage, ShellState},
    theme,
};

pub const WIDTH: u32 = 1440;
pub const HEIGHT: u32 = 900;

pub struct Harness {
    pub app: App,
    pub tree: Tree,
    pub model: ShellModel,
    /// The time the animations of a moving window are drawn at; `None`
    /// for a still one, which goes by the wall clock.
    clock: Option<Instant>,
}

/// A tree for the views, as the window gives it to them: with the
/// keyframes of the interface's motion. `moving` says whether the window
/// moves as designed, or as little as it can.
pub fn tree_for(app: &App, moving: bool) -> Tree {
    app.theme().set_reduced_motion(Some(!moving));
    let mut tree = Tree::new();
    theme::motion::install(&mut tree);
    tree
}

impl Harness {
    /// The window on a party, as the chat frame of the design draws it.
    pub fn new() -> Self {
        Self::with(fixtures::glass_shell(&Pictures::none()))
    }

    /// The window on Home, as the Home frame of the design draws it.
    pub fn home() -> Self {
        Self::with(fixtures::glass_home(&Pictures::none()))
    }

    /// The window on the voice room, as the room frame of the design draws it.
    pub fn room() -> Self {
        Self::with(fixtures::glass_room(&Pictures::none()))
    }

    /// The window on a watched stream, as the stream frame of the design
    /// draws it.
    pub fn stream() -> Self {
        Self::with(fixtures::glass_stream(&Pictures::none()))
    }

    /// The window with the join dialog open, as its frame of the design
    /// draws it.
    pub fn join() -> Self {
        Self::with(fixtures::glass_join(&Pictures::none()))
    }

    /// The window on a page of Settings.
    pub fn settings(page: SettingsPage) -> Self {
        Self::with(fixtures::glass_settings(&Pictures::none(), page))
    }

    /// The window on a page of the settings of the party, as its frame of
    /// the design draws it.
    pub fn party_settings(page: PartySettingsPage) -> Self {
        Self::with(fixtures::glass_party_settings(&Pictures::none(), page))
    }

    pub fn with(state: ShellState) -> Self {
        Self::on_model(ShellModel::new(state), false)
    }

    /// The window with all of its motion, at a clock that only
    /// [`Self::advance`] moves.
    pub fn moving(state: ShellState) -> Self {
        Self::on_model(ShellModel::new(state), true)
    }

    /// The window on `model`, which a test made with a handler of its own.
    pub fn on_model(model: ShellModel, moving: bool) -> Self {
        let mut app = App::new();
        theme::install(&mut app);
        let mut tree = tree_for(&app, moving);
        let clock = moving.then(Instant::now);
        tree.set_animation_clock(clock);
        tree.resize(WIDTH, HEIGHT);
        tree.mount_root::<Shell>(&mut app, model.clone());
        let mut harness = Self {
            app,
            tree,
            model,
            clock,
        };
        harness.pass();
        if moving {
            // What comes in with the window has come in: a test begins
            // with a window at rest.
            harness.settle();
        }
        harness
    }

    pub fn pass(&mut self) {
        self.tree.pass_headless(&mut self.app);
    }

    /// Moves the clock of a moving window on by `millis` and draws.
    pub fn advance(&mut self, millis: u64) {
        let clock = self.clock.as_mut().expect("a moving window");
        *clock += Duration::from_millis(millis);
        self.tree.set_animation_clock(Some(*clock));
        self.pass();
    }

    /// Lets everything that moves come to rest: longer than the slowest
    /// step of the motion, and a pass more for what leaves to be dropped.
    pub fn settle(&mut self) {
        self.advance(1000);
        self.advance(1000);
    }

    /// Everything the window draws right now, in logical pixels.
    pub fn quads(&mut self) -> Vec<Quad> {
        let layout = self.tree.last_layout().expect("a pass was made");
        self.tree.resolve_quads(layout)
    }

    /// The bounds of the element with `id`: x, y, width, height.
    pub fn bounds(&mut self, id: &str) -> (f32, f32, f32, f32) {
        let bounds = self
            .tree
            .get_element_by_id_mut(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .bounds()
            .unwrap_or_else(|| panic!("element {id} is not laid out"));
        (bounds.x, bounds.y, bounds.width, bounds.height)
    }

    pub fn exists(&mut self, id: &str) -> bool {
        self.tree.get_element_by_id(id).is_some()
    }

    pub fn has_class(&mut self, id: &str, class: &str) -> bool {
        self.tree
            .get_element_by_id(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .has_class(class)
    }

    pub fn text(&mut self, id: &str) -> String {
        self.tree
            .get_element_by_id(id)
            .unwrap_or_else(|| panic!("no element with id {id}"))
            .text_content()
            .unwrap_or_default()
            .to_owned()
    }

    /// A press of `key`, by its name, and what the window makes of it.
    pub fn key(&mut self, key: &str) {
        self.keys(key, false);
    }

    /// The same with Shift held, where `shift` says so.
    pub fn keys(&mut self, key: &str, shift: bool) {
        let code = if key == " " { "Space" } else { key }.to_owned();
        self.tree
            .key_down(key.to_owned(), code.clone(), shift, false, false);
        self.tree.key_up(key.to_owned(), code, shift, false, false);
        self.pass();
    }

    /// The id of the element that has the keyboard, or of the nearest one
    /// around it that has an id.
    pub fn focused(&self) -> Option<String> {
        let focused = self.tree.focused_element()?.node_id();
        let nodes = audit::nodes(&self.tree);
        let index = nodes.iter().position(|node| node.node == focused)?;
        Some(audit::name(&nodes, index))
    }

    /// Whether the ring of the keyboard shows.
    pub fn ringed(&self) -> bool {
        self.tree.focus_visible()
    }

    /// A left click in the middle of the element, through hit testing.
    pub fn click(&mut self, id: &str) {
        self.press(id, 0.5, MouseButton::Left);
    }

    /// A left click on nothing: the gap between the left panel of a party
    /// and the middle one.
    pub fn click_between_panels(&mut self) {
        let (x, y, width, height) = self.bounds("left-panel");
        let (x, y) = (x + width + 2.0, y + height - 20.0);
        self.tree.mouse_move(x, y);
        self.tree.mouse_down(x, y, MouseButton::Left);
        self.tree.mouse_up(x, y, MouseButton::Left);
        self.pass();
    }

    /// The same with the right button.
    pub fn right_click(&mut self, id: &str) {
        self.press(id, 0.5, MouseButton::Right);
    }

    /// Presses `button` and lets it go, `along` the width of the element:
    /// 0 is its left edge and 1 its right one.
    pub fn press(&mut self, id: &str, along: f32, button: MouseButton) {
        let (x, y, width, height) = self.bounds(id);
        self.press_at((x + width * along, y + height / 2.0), button);
    }

    /// A left click at a point.
    pub fn click_at(&mut self, at: (f32, f32)) {
        self.press_at(at, MouseButton::Left);
    }

    /// The same with any button.
    pub fn press_at(&mut self, (x, y): (f32, f32), button: MouseButton) {
        self.tree.mouse_move(x, y);
        self.tree.mouse_down(x, y, button);
        self.tree.mouse_up(x, y, button);
        self.pass();
    }
}

/// The grid of the room divides its width by three, so its bounds are not
/// whole pixels: two lengths are the same when they are a hundredth apart.
pub fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

pub fn all_close(found: &[f32], expected: &[f32]) -> bool {
    found.len() == expected.len() && found.iter().zip(expected).all(|(a, b)| close(*a, *b))
}

//! The headless harness the test files share: the tree is built and laid
//! out without a window, and driven with the same pointer input a person
//! gives it.

#![allow(dead_code, reason = "each test file uses its own part of the harness")]

use lurq::app::{App, Tree, events::MouseButton};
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
        let mut app = App::new();
        theme::install(&mut app);
        let model = ShellModel::new(state);
        let mut tree = Tree::new();
        tree.resize(WIDTH, HEIGHT);
        tree.mount_root::<Shell>(&mut app, model.clone());
        let mut harness = Self { app, tree, model };
        harness.pass();
        harness
    }

    pub fn pass(&mut self) {
        self.tree.pass_headless(&mut self.app);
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

    /// A left click in the middle of the element, through hit testing.
    pub fn click(&mut self, id: &str) {
        let (x, y, width, height) = self.bounds(id);
        let (x, y) = (x + width / 2.0, y + height / 2.0);
        self.tree.mouse_move(x, y);
        self.tree.mouse_down(x, y, MouseButton::Left);
        self.tree.mouse_up(x, y, MouseButton::Left);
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

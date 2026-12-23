//! Every text role draws every script its family has in that family.
//!
//! The channel "шщ гщш" was drawn with a gap between its letters: the
//! roles of weight 500 took their Cyrillic and Greek from a face of
//! another family, where a letter of those scripts is a full cell wide.
//! A headless tree has the same text engine as the window, so the width a
//! line is laid out at says which face it was drawn in.
//!
//! Only Windows is checked: the other platforms keep the generic family,
//! and none of them was looked at.

#![cfg(windows)]

use lurq::{
    app::{App, Tree, component::Component, ctx::Ctx},
    components::Column,
    node::{Element, color::Color},
};
use parties_ui::theme::{self, TextRole, typography::text};

/// Twelve letters and spaces of each script, word for word as long.
const LATIN: &str = "ab cde fghij";
const SAMPLES: [(&str, &str); 4] = [
    ("latin", LATIN),
    ("cyrillic", "шщ гщш общий"),
    ("greek", "αβ γδε ζηθικ"),
    ("accented", "éà üñç øåîòš"),
];
/// Scripts the interface family does not have: the system's face for each
/// is used, at whatever width its letters have.
const FALLBACK: [(&str, &str); 2] = [("cjk", "日本語 中文 한국어"), ("emoji", "😀🎉👍")];

const CODE: [TextRole; 3] = [TextRole::Code, TextRole::CodeBody, TextRole::CodeLarge];

struct Lines;

impl Component for Lines {
    type Props = ();

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, _ctx: &mut Ctx) -> impl Into<Element> {
        let mut column = Column::new();
        for role in TextRole::ALL {
            for (name, sample) in SAMPLES.into_iter().chain(FALLBACK) {
                column = column.child(
                    text(role, Color::new(0, 0, 0, 255), sample)
                        .id(format!("{}-{name}", role.name())),
                );
            }
        }
        column
    }
}

struct Laid {
    app: App,
    tree: Tree,
}

impl Laid {
    fn out() -> Self {
        let mut app = App::new();
        theme::install(&mut app);
        let mut tree = Tree::new();
        tree.resize(1440, 9000);
        tree.mount_root::<Lines>(&mut app, ());
        tree.pass_headless(&mut app);
        Self { app, tree }
    }

    /// The width `sample` of `role` was laid out at, in ems a character.
    fn advance(&mut self, role: TextRole, name: &str, sample: &str) -> f32 {
        let _ = &self.app;
        let id = format!("{}-{name}", role.name());
        let bounds = self
            .tree
            .get_element_by_id_mut(&id)
            .and_then(|element| element.bounds())
            .unwrap_or_else(|| panic!("{id} is not laid out"));
        bounds.width / role.size() / sample.chars().count() as f32
    }
}

#[test]
fn every_role_draws_cyrillic_greek_and_accents_in_its_own_family() {
    let mut laid = Laid::out();
    // What a script's letters are wide next to Latin ones, in a role that
    // was never wrong: regular text.
    let reference: Vec<f32> = SAMPLES
        .iter()
        .map(|(name, sample)| {
            laid.advance(TextRole::Body, name, sample)
                / laid.advance(TextRole::Body, "latin", LATIN)
        })
        .collect();
    for role in TextRole::ALL {
        let latin = laid.advance(role, "latin", LATIN);
        for ((name, sample), reference) in SAMPLES.into_iter().zip(&reference) {
            let advance = laid.advance(role, name, sample);
            // A letter of the interface is about half an em wide; a full
            // cell is a whole one.
            assert!(
                (0.35..0.78).contains(&advance),
                "{} draws {name} {advance:.2} em a letter",
                role.name()
            );
            // In a face of one width every letter is as wide as another;
            // elsewhere a script keeps its proportion to Latin in every
            // weight, within what a bolder face changes.
            let ratio = advance / latin;
            let expected = if CODE.contains(&role) {
                1.0
            } else {
                *reference
            };
            assert!(
                (ratio / expected - 1.0).abs() < 0.12,
                "{} draws {name} {ratio:.2} times as wide as Latin, not {expected:.2}",
                role.name()
            );
        }
    }
}

#[test]
fn a_script_the_family_lacks_is_still_drawn() {
    let mut laid = Laid::out();
    for role in TextRole::ALL {
        for (name, sample) in FALLBACK {
            let advance = laid.advance(role, name, sample);
            // Something of a sane width: not nothing, and not letters
            // spread over the line.
            assert!(
                (0.5..1.6).contains(&advance),
                "{} draws {name} {advance:.2} em a character",
                role.name()
            );
        }
    }
}

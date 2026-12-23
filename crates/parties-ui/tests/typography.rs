//! Every text role is drawn in the fonts that are built into the client,
//! in every script they have, and in the system's font where they have
//! none.
//!
//! The channel "шщ гщш" was once drawn with a gap between its letters: the
//! roles of weight 500 took their Cyrillic and Greek from a face of
//! another family, where a letter of those scripts is a full cell wide.
//! A headless tree has the same text engine as the window, so the width a
//! line is laid out at says which face it was drawn in.

use lurq::{
    app::{App, Tree, component::Component, ctx::Ctx},
    components::Column,
    layout::text_style::{FontWeight, GenericFamily, TextStyle},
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
/// Scripts the built-in fonts do not have: the system's face for each is
/// used, at whatever width its letters have.
const FALLBACK: [(&str, &str); 2] = [("cjk", "日本語 中文 한국어"), ("emoji", "😀🎉👍")];

const CODE: [TextRole; 3] = [TextRole::Code, TextRole::CodeBody, TextRole::CodeLarge];

/// A word of Latin letters and one of Cyrillic ones, for [`letters`].
const WORDS: [&str; 2] = ["Handgloves", "Съешьщётку"];
/// The widths of [`WORDS`] in Inter at each weight, in units of the font:
/// the advances of their letters summed, as fontTools reads them from
/// `fonts/Inter.ttf`.
const INTER: [(u16, [f32; 2]); 4] = [
    (400, [11542.0, 12959.0]),
    (500, [11691.0, 13174.0]),
    (600, [11836.0, 13386.0]),
    (700, [11985.0, 13603.0]),
];
/// The units an em of Inter has.
const INTER_EM: f32 = 2048.0;
/// The same of Geist Mono, whose letters are all equally wide, at every
/// weight.
const GEIST_MONO_EM: f32 = 1000.0;
const GEIST_MONO_LETTER: f32 = 600.0;

/// An app as a window has it, with no tree.
fn app() -> App {
    let mut app = App::new();
    theme::install(&mut app);
    app
}

/// How wide the letters of `word` are in `style`, in units of a font that
/// has `em` of them: each letter by itself, so that no kerning counts.
fn letters(app: &App, style: &TextStyle, em: f32, word: &str) -> f32 {
    let style = TextStyle {
        font_size: em,
        letter_spacing: 0.0,
        ..style.clone()
    };
    word.chars()
        .map(|letter| app.measure_text(&letter.to_string(), &style).width)
        .sum()
}

fn weight_of(style: &TextStyle) -> u16 {
    match style.weight {
        FontWeight::Numeric(weight) => weight,
        ref other => panic!("a role has a weight in numbers, not {other:?}"),
    }
}

/// Asserts that `style` draws in the Inter that is built in, at `weight`.
fn assert_inter(app: &App, style: &TextStyle, weight: u16, what: &str) {
    let (_, expected) = INTER
        .into_iter()
        .find(|(known, _)| *known == weight)
        .unwrap_or_else(|| panic!("{what}: the widths at weight {weight} are not known"));
    for (word, expected) in WORDS.into_iter().zip(expected) {
        let width = letters(app, style, INTER_EM, word);
        // Two weights are 145 units apart and more.
        assert!(
            (width - expected).abs() < 5.0,
            "{what} draws {word} {width} units wide, and Inter {weight} is {expected}"
        );
    }
}

/// Signs Geist Mono has, as wide as its letters. A font of a system with
/// letters as wide (Courier New, Liberation Mono) lacks one or another, and
/// that one comes from a font where it is wider or narrower.
const GEIST_MONO_SIGNS: &str = "\u{2196}\u{21e5}\u{3003}";

/// Asserts that `style` draws in the Geist Mono that is built in.
fn assert_geist_mono(app: &App, style: &TextStyle, what: &str) {
    for word in WORDS.into_iter().chain([GEIST_MONO_SIGNS]) {
        let width = letters(app, style, GEIST_MONO_EM, word);
        let expected = word.chars().count() as f32 * GEIST_MONO_LETTER;
        assert!(
            (width - expected).abs() < 0.5,
            "{what} draws {word} {width} units wide, and Geist Mono is {expected}"
        );
    }
}

/// Asserts that every role draws in its built-in font at its own weight.
fn assert_roles(app: &App) {
    let mut weights = Vec::new();
    for role in TextRole::ALL {
        let style = role.style();
        if CODE.contains(&role) {
            assert_geist_mono(app, &style, role.name());
        } else {
            let weight = weight_of(&style);
            assert_inter(app, &style, weight, role.name());
            weights.push(weight);
        }
    }
    weights.sort_unstable();
    weights.dedup();
    assert_eq!(weights, INTER.map(|(weight, _)| weight));
}

#[test]
fn every_role_is_drawn_in_a_built_in_font_at_its_own_weight() {
    assert_roles(&app());
}

/// `font` under the name of another family, which may not be longer than
/// its own.
fn named(font: &[u8], family: &str) -> Vec<u8> {
    let short = |at: usize| usize::from(u16::from_be_bytes([font[at], font[at + 1]]));
    let long = |at: usize| short(at) << 16 | short(at + 2);
    let names = (0..short(4))
        .map(|table| 12 + 16 * table)
        .find(|record| &font[*record..record + 4] == b"name")
        .map(|record| long(record + 8))
        .expect("a font has names");
    let texts = names + short(names + 4);
    let family: Vec<u8> = family.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut made = font.to_vec();
    for record in (0..short(names + 2)).map(|name| names + 6 + 12 * name) {
        // The first name is the family.
        if short(record + 6) == 1 {
            assert!(family.len() <= short(record + 8));
            let text = texts + short(record + 10);
            made[text..text + family.len()].copy_from_slice(&family);
            made[record + 8..record + 10].copy_from_slice(&(family.len() as u16).to_be_bytes());
        }
    }
    made
}

#[test]
fn a_font_the_system_has_under_the_same_name_is_not_drawn_in() {
    // Each of the two under the name the other one has where it comes
    // from, and loaded first, as the fonts of the system are.
    let mut app = App::new();
    let (inter, geist_mono) = (
        include_bytes!("../fonts/Inter.ttf"),
        include_bytes!("../fonts/GeistMono.ttf"),
    );
    app.load_font(named(geist_mono, "Inter"));
    app.load_font(named(inter, "Geist Mono"));
    // A computer may have a real Inter, which then answers to that name. That
    // a font can be loaded under another name shows with names none has.
    app.load_font(named(geist_mono, "Nobod"));
    app.load_font(named(inter, "Nobody Has"));
    theme::install(&mut app);

    let of = |family: &str| TextStyle {
        font_family: family.into(),
        ..TextStyle::default()
    };
    assert_geist_mono(&app, &of("Nobod"), "a renamed Geist Mono");
    assert_inter(&app, &of("Nobody Has"), 400, "a renamed Inter");
    assert_roles(&app);
}

#[test]
fn a_text_without_a_role_is_drawn_in_the_built_in_fonts_too() {
    let app = app();
    let plain = TextStyle::default();
    assert_inter(&app, &plain, 400, "no family");
    let of = |family: GenericFamily| TextStyle {
        font_family: family.keyword().into(),
        ..TextStyle::default()
    };
    assert_inter(&app, &of(GenericFamily::SansSerif), 400, "sans-serif");
    assert_geist_mono(&app, &of(GenericFamily::Monospace), "monospace");
}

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
        let mut app = app();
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
            // Geist Mono has no Greek, and no code has any.
            if name == "greek" && CODE.contains(&role) {
                continue;
            }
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

/// Only Windows is asked: a system may have no font for these at all.
#[cfg(windows)]
#[test]
fn a_script_the_built_in_fonts_lack_comes_from_the_system() {
    let app = app();
    for role in TextRole::ALL {
        let style = role.style();
        // A character nobody has assigned, which no font has: the box that
        // stands for it.
        let missing = letters(&app, &style, INTER_EM, "\u{378}");
        for (name, sample) in FALLBACK {
            for letter in sample.chars().filter(|letter| *letter != ' ') {
                let width = letters(&app, &style, INTER_EM, &letter.to_string());
                assert!(
                    (width - missing).abs() > 1.0,
                    "{} has no font for {letter} ({name})",
                    role.name()
                );
            }
        }
    }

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

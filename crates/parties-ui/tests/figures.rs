//! Headless tests of the numbers that change where they stand: their
//! figures are all of one width, so nothing beside them moves.

mod common;

use common::{Harness, close};
use lurq::{
    app::{App, Tree, component::Component, ctx::Ctx},
    components::{Column, Text},
    node::{Element, color::Color},
};
use parties_ui::{
    fixtures::{self, Pictures},
    model::StreamView,
    theme::{
        self, TextRole,
        typography::{figures, text},
    },
};

/// Lines with the narrowest figure of the font and with a wide one.
const LINES: [&str; 2] = ["111 ms", "444 ms"];

struct Lines;

impl Component for Lines {
    type Props = ();

    fn create(_ctx: &mut Ctx) -> Self {
        Self
    }

    fn render(&self, _ctx: &mut Ctx) -> impl Into<Element> {
        let line = |role, line: &str| -> Text { text(role, Color::new(0, 0, 0, 255), line) };
        let mut column = Column::new();
        for role in [TextRole::Control, TextRole::Caption] {
            for (index, words) in LINES.into_iter().enumerate() {
                let name = role.name();
                column = column
                    .child(line(role, words).id(format!("{name}-{index}-as-is")))
                    .child(figures(line(role, words)).id(format!("{name}-{index}")));
            }
        }
        column
    }
}

/// The engine applies the feature of the font, and only where it is asked
/// for.
#[test]
fn figures_of_one_width_make_lines_of_one_width() {
    let mut app = App::new();
    theme::install(&mut app);
    let mut tree = Tree::new();
    tree.resize(1440, 900);
    tree.mount_root::<Lines>(&mut app, ());
    tree.pass_headless(&mut app);
    let mut width = |id: String| {
        let element = tree.get_element_by_id_mut(&id).expect("the line");
        element.bounds().expect("laid out").width
    };
    for role in [TextRole::Control, TextRole::Caption] {
        let name = role.name();
        let mut both = |suffix: &str| [0, 1].map(|index| width(format!("{name}-{index}{suffix}")));
        let [ones, fours] = both("");
        assert!(close(ones, fours), "{name}: {ones} and {fours}");
        let [ones, fours] = both("-as-is");
        assert!(ones < fours - 1.0, "{name} as it is: {ones} and {fours}");
    }
}

#[test]
fn the_mark_beside_the_latency_stands_still_whatever_the_latency_is() {
    let at = |latency: u32| {
        let mut state = fixtures::glass_shell(&Pictures::none());
        state.me.latency_ms = Some(latency);
        let mut shell = Harness::with(state);
        let words = shell.text("voice-latency");
        assert_eq!(words.trim_start(), format!("{latency} ms"));
        (
            shell.bounds("voice-latency-mark"),
            shell.bounds("voice-latency"),
        )
    };
    let (mark, words) = at(120);
    for latency in [1, 9, 11, 44, 111, 999] {
        let (other_mark, other_words) = at(latency);
        assert_eq!(other_mark, mark, "at {latency} ms");
        assert!(close(other_words.0, words.0), "at {latency} ms");
        assert!(close(other_words.2, words.2), "at {latency} ms");
    }
}

/// The percent behind the slider of a stream is a number, not a code: it
/// is in the font of the interface, with figures of one width.
#[test]
fn the_percent_of_a_watched_stream_has_figures_of_one_width() {
    let width = |volume: i32| {
        let mut state = fixtures::glass_stream(&Pictures::none());
        let view: &mut StreamView = state.stream_view.as_mut().expect("a stream is watched");
        view.volume = volume;
        let mut shell = Harness::with(state);
        assert_eq!(shell.text("stream-volume-value"), format!("{volume}%"));
        shell.bounds("stream-volume-value").2
    };
    assert!(close(width(111), width(144)));
}

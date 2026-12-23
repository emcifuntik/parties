//! A line the party wrote itself, in the chat of the desktop: its pieces are
//! drawn next to each other and carry the spaces between them.

mod common;

use common::{Harness, close};
use lurq::layout::quad::QuadContent;

#[test]
fn a_line_of_the_party_reads_as_one_sentence() {
    let mut shell = Harness::new();
    let written: Vec<(String, f32, f32)> = shell
        .quads()
        .into_iter()
        .filter_map(|quad| match quad.content {
            QuadContent::Text { text, .. } => Some((text.to_string(), quad.x, quad.width)),
            _ => None,
        })
        .collect();
    let at = written
        .iter()
        .position(|(text, ..)| text == " joined with a join code from ")
        .expect("somebody joined");
    let [(who, x, width), (_, words, wide), (from, end, _)] = &written[at - 1..=at + 1] else {
        unreachable!("three pieces were taken");
    };
    assert_eq!((who.as_str(), from.as_str()), ("Nadia", "Sara"));
    // Nothing is put between them besides the spaces they have.
    assert!(close(x + width, *words), "{x} + {width}, {words}");
    assert!(close(words + wide, *end), "{words} + {wide}, {end}");
}

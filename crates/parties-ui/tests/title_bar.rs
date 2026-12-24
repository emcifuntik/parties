//! Headless tests of what stays in place while something else of the window
//! changes: the title bar and what lies over the view are the same
//! elements before and after, so nothing in them comes in a second time.

mod common;

use common::Harness;
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::View,
};

/// The first moments of a motion, in milliseconds.
const STARTED: u64 = 30;

/// How opaque each text of the title bar that contains `needle` is drawn.
fn opacity_in_the_bar(shell: &mut Harness, needle: &str) -> Vec<f32> {
    let bar = shell.bounds("title-bar");
    shell
        .quads()
        .iter()
        .filter(|quad| quad.y < bar.1 + bar.3)
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } if text.contains(needle) => Some(quad.opacity),
            _ => None,
        })
        .collect()
}

#[test]
fn the_members_button_moves_nothing_in_the_title_bar() {
    let state = fixtures::glass_shell(&Pictures::none());
    let name = state.party.name.clone();
    let mut shell = Harness::moving(state);
    let switcher = shell.bounds("switcher");
    assert_eq!(opacity_in_the_bar(&mut shell, &name), [1.0]);

    // Both ways: the panel goes, and comes back.
    for _ in 0..2 {
        shell.click("chat-members");
        for _ in 0..4 {
            assert_eq!(opacity_in_the_bar(&mut shell, &name), [1.0]);
            assert_eq!(shell.bounds("switcher"), switcher);
            shell.advance(STARTED);
        }
        shell.settle();
    }
}

#[test]
fn a_view_that_comes_into_view_still_fades_its_name_in() {
    const SETTINGS: &str = "Settings";
    let mut shell = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    assert!(opacity_in_the_bar(&mut shell, SETTINGS).is_empty());
    shell.model.dispatch(Command::ShowView(View::Settings));
    shell.pass();
    shell.advance(STARTED);
    let fading = opacity_in_the_bar(&mut shell, SETTINGS);
    assert!(
        fading.len() == 1 && fading[0] < 1.0,
        "on its way in: {fading:?}"
    );
    shell.settle();
    assert_eq!(opacity_in_the_bar(&mut shell, SETTINGS), [1.0]);
}

/// What the window says lies over the view and is mounted after it: a
/// change of how much the view holds is nothing to it either.
#[test]
fn a_notice_on_show_does_not_come_in_again_with_the_members_panel() {
    const WORDS: &str = "Fingerprint copied";
    let mut shell = Harness::moving(fixtures::glass_shell(&Pictures::none()));
    shell.model.dispatch(Command::CopyFingerprint);
    shell.pass();
    shell.settle();
    let place = |shell: &mut Harness| -> Vec<(f32, f32)> {
        let quads = shell.quads();
        let words = quads.iter().filter(
            |quad| matches!(&quad.content, QuadContent::Text { text, .. } if text.contains(WORDS)),
        );
        words.map(|quad| (quad.y, quad.opacity)).collect()
    };
    let stands = place(&mut shell);
    assert_eq!(stands.len(), 1);
    shell.click("chat-members");
    for _ in 0..4 {
        assert_eq!(place(&mut shell), stands);
        shell.advance(STARTED);
    }
}

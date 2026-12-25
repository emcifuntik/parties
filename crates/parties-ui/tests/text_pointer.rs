//! Headless tests of the pointer over the text fields: it is the one of a
//! text wherever a press puts the caret in the field, and nowhere else.

mod common;

use common::Harness;
use lurq::{app::events::MouseButton, node::CursorIcon};
use parties_ui::model::{PartySettingsPage, SettingsPage};

/// The pointer `along` and `down` the element with `id`, from 0 to 1.
fn pointer_at(shell: &mut Harness, id: &str, (along, down): (f32, f32)) -> CursorIcon {
    let (x, y, width, height) = shell.bounds(id);
    shell.tree.mouse_move(x + width * along, y + height * down);
    shell.tree.cursor()
}

/// That the pointer is a text's over the whole field with `id`, whose
/// presses put the caret there.
fn is_a_text_field(shell: &mut Harness, id: &str) {
    for at in [(0.01, 0.1), (0.05, 0.5), (0.5, 0.5), (0.99, 0.9)] {
        assert_eq!(
            pointer_at(shell, id, at),
            CursorIcon::Text,
            "{id} at {at:?}"
        );
    }
    shell.press(id, 0.99, MouseButton::Left);
    assert_eq!(shell.focused().as_deref(), Some(id));
}

#[test]
fn the_field_of_the_chat_has_the_pointer_of_a_text_and_its_buttons_their_own() {
    let mut shell = Harness::new();
    // Over the placeholder and the empty rest of the line, then over text.
    is_a_text_field(&mut shell, "composer-input");
    shell.model.draft_signal().set("two\nlines".to_owned());
    shell.pass();
    is_a_text_field(&mut shell, "composer-input");
    for button in ["composer-attach", "composer-emoji", "composer-send"] {
        assert_eq!(
            pointer_at(&mut shell, button, (0.5, 0.5)),
            CursorIcon::Pointer,
            "{button}"
        );
    }
}

#[test]
fn every_other_text_field_has_it_too() {
    is_a_text_field(&mut Harness::new(), "member-search-input");
    is_a_text_field(
        &mut Harness::settings(SettingsPage::Profile),
        "profile-display-name-input",
    );
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    is_a_text_field(&mut shell, "party-name-input");
    is_a_text_field(&mut shell, "party-description-input");
}

//! A field is written in at the size its application was installed with: the
//! desktop's fields at the desktop's, the phone's at the phone's.

mod common;

use common::{
    Harness,
    looks::painted_in,
    phone_chat::{kinds, open},
};
use lurq::layout::{quad::QuadContent, text_style::TextStyle};
use parties_ui::{
    fixtures::{Pictures, glass_shell},
    model::MessageId,
    theme::{TextRole, TypeScale},
};

const WORDS: &str = "Half a thought";

/// The style of the text `words` among `quads`.
fn style_of<'a>(quads: impl IntoIterator<Item = &'a QuadContent>, words: &str) -> TextStyle {
    let mut found = quads.into_iter().filter_map(|content| match content {
        QuadContent::Text { text, style, .. } if text == words => Some(style.clone()),
        _ => None,
    });
    found
        .next()
        .unwrap_or_else(|| panic!("{words:?} is not painted"))
}

fn assert_size(found: &TextStyle, scale: TypeScale) {
    let expected = TextRole::Body.style_in(scale);
    assert_eq!(found.font_size, expected.font_size);
    assert_eq!(found.line_height, expected.line_height);
}

#[test]
fn the_two_scales_differ_in_what_is_checked_here() {
    let [desktop, phone] =
        [TypeScale::Desktop, TypeScale::Phone].map(|scale| TextRole::Body.style_in(scale));
    assert!(phone.font_size > desktop.font_size);
}

#[test]
fn the_fields_of_the_desktop_have_the_sizes_of_the_desktop() {
    let mut state = glass_shell(&Pictures::none());
    state.draft = WORDS.to_owned();
    let shell = Harness::with(state);
    let quads = shell.tree.painted_quads();
    let written = style_of(quads.iter().map(|quad| &quad.content), WORDS);
    assert_size(&written, TypeScale::Desktop);
}

#[test]
fn the_fields_of_the_phone_have_the_sizes_of_the_phone() {
    let mut phone = open(kinds());
    phone.window.model.draft_signal().set(WORDS.to_owned());
    phone.settle();
    let quads = painted_in(&mut phone, "phone-composer-input");
    let written = style_of(quads.iter().map(|quad| &quad.content), WORDS);
    assert_size(&written, TypeScale::Phone);
    // A field of one line, by its placeholder.
    phone.window.model.open_reaction_picker(MessageId(1));
    phone.settle();
    let quads = painted_in(&mut phone, "phone-emoji-search");
    let hint = quads.iter().find_map(|quad| match &quad.content {
        QuadContent::Text { style, .. } => Some(style.clone()),
        _ => None,
    });
    assert_size(&hint.expect("a placeholder"), TypeScale::Phone);
}

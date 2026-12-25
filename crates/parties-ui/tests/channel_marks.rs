//! The mark before the name of a channel: a text channel has the hash
//! wherever it is named, a voice room the speaker.

mod common;

use common::Harness;
use lurq::{layout::quad::QuadContent, svg::SvgData};
use parties_ui::{components::icon::Icon, model::PartySettingsPage};

#[test]
fn where_the_party_says_who_joined_is_a_text_channel() {
    let mut shell = Harness::party_settings(PartySettingsPage::Overview);
    let (x, y, width, height) = shell.bounds("party-default-channel");
    let first = shell
        .quads()
        .iter()
        .filter(|quad| (x..x + width).contains(&quad.x) && (y..y + height).contains(&quad.y))
        .find_map(|quad| match &quad.content {
            QuadContent::Svg { data } => Some((data.id(), data.fill_override())),
            _ => None,
        });
    let (mark, color) = first.expect("the field has a mark");
    let color = color.expect("a mark has a colour");
    // The id of a drawing is made of its source and its colour.
    let drawn = |icon: Icon| SvgData::from_str(icon.svg()).with_fill(color).id();
    assert_ne!(drawn(Icon::Hash), drawn(Icon::Speaker));
    assert_eq!(mark, drawn(Icon::Hash));
}

//! Headless tests of the rows of people whose second line may be empty:
//! without it the name stands level with the middle of the picture.

mod common;

use common::{Harness, audit, close};
use parties_ui::{
    fixtures::{self, Pictures},
    model::{PartySettingsPage, Presence},
    theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH},
};

/// Where the middle of each text of the element with `id` is, from its top:
/// the picture (its initials) comes first, then the name.
fn texts(shell: &mut Harness, id: &str) -> Vec<f32> {
    let row = shell.bounds(id);
    let nodes = audit::nodes(&shell.tree);
    (0..nodes.len())
        .filter(|&index| nodes[index].is_text() && audit::is_in(&nodes, index, id))
        .map(|index| nodes[index].middle().1 - row.1)
        .collect()
}

#[test]
fn a_member_with_nothing_to_say_has_the_name_level_with_the_picture() {
    let state = fixtures::glass_quiet_members(&Pictures::none());
    let mut shell = Harness::with(state.clone());
    let (mut quiet, mut told) = (Vec::new(), Vec::new());
    for member in state.members.groups.iter().flat_map(|group| &group.members) {
        let id = format!("member-{}", member.user.0);
        let height = shell.bounds(&id).3;
        assert!(close(height, 44.0), "{id} is {height} high");
        let texts = texts(&mut shell, &id);
        let middle = height / 2.0;
        assert!(close(texts[0], middle), "the picture of {id}: {texts:?}");
        if member.status.is_empty() {
            assert_eq!(texts.len(), 2, "{id} says nothing");
            assert!(close(texts[1], middle), "the name of {id}: {texts:?}");
            quiet.push(member.presence);
        } else {
            // The name over its line, the two of them around the middle.
            assert_eq!(texts.len(), 3, "{id} says something");
            assert!(texts[1] < middle && middle < texts[2], "{id}: {texts:?}");
            told.push(member.presence);
        }
    }
    for presence in [Presence::Online, Presence::Offline] {
        assert!(quiet.contains(&presence) && told.contains(&presence));
    }
}

/// On a narrow page of the settings the day a member joined stands under
/// their name, and a party may not know it.
#[test]
fn a_member_who_joined_nobody_knows_when_is_level_with_the_picture_too() {
    let mut state = fixtures::glass_party_settings(&Pictures::none(), PartySettingsPage::Members);
    let row = &mut state.party_admin.members.rows[1];
    row.joined.clear();
    let id = format!("member-row-{}", row.user.0);
    let mut shell = Harness::with(state);
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();
    let texts = texts(&mut shell, &id);
    assert!(close(texts[0], texts[1]), "{texts:?}");
}

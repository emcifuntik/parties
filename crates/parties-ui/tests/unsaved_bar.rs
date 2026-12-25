//! Headless tests of the bar under a page of the party settings while what
//! it holds is being saved.

mod common;

use common::Harness;
use parties_ui::model::{PartyAdmin, PartySettingsPage};

/// Puts something unsaved on a page, and a save under way or not.
type Set = fn(&mut PartyAdmin, bool);

/// The pages with a bar, and what their ids start with.
const PAGES: [(PartySettingsPage, &str, Set); 2] = [
    (
        PartySettingsPage::Overview,
        "party-profile",
        |admin, saving| {
            admin.name = "Day Shift".to_owned();
            admin.profile_saving = saving;
        },
    ),
    (PartySettingsPage::Roles, "roles", |admin, saving| {
        admin.role_saving = saving;
    }),
];

/// The button is drawn at rest and takes no press, as while the page has a
/// problem; the bar still says what is not saved.
#[test]
fn the_save_button_is_at_rest_while_a_save_is_under_way() {
    for (page, id, set) in PAGES {
        let mut shell = Harness::party_settings(page);
        let mut show = |saving: bool| {
            let mut state = shell.model.snapshot();
            set(&mut state.party_admin, saving);
            shell.model.apply(state);
            shell.pass();
            shell.pass();
            let summary = shell.text(&format!("{id}-unsaved-summary"));
            let bar = shell.bounds(&format!("{id}-bar"));
            let lit = shell.exists(&format!("{id}-save"));
            assert_eq!(shell.exists(&format!("{id}-save-idle")), !lit);
            assert!(shell.exists(&format!("{id}-reset")));
            (lit, summary, bar)
        };
        let (lit, summary, bar) = show(false);
        assert!(lit, "{id}");
        assert_eq!(show(true), (false, summary.clone(), bar), "{id}");
        assert_eq!(show(false), (true, summary, bar), "{id}");
    }
}

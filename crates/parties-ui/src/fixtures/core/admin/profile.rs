//! The profile of the party in the fixture core: every save succeeds, and
//! the new name is everywhere at once.

use crate::model::{PartyAdmin, ShellState};

pub(super) fn commit(state: &mut ShellState) {
    let admin = &mut state.party_admin;
    let change = match admin.profile_change() {
        Some(Err(_)) => return,
        Some(Ok(change)) => Some(change),
        None => None,
    };
    if let Some(change) = change {
        if let Some(text) = change.description {
            admin.saved_profile.description = text;
        }
        if let Some(name) = change.name {
            admin.saved_profile.name = name;
        }
    }
    reset(admin);
    let name = admin.saved_profile.name.clone();
    let connected = state.switcher.connected;
    for tab in &mut state.switcher.parties {
        if Some(tab.id) == connected {
            tab.name.clone_from(&name);
        }
    }
    for card in &mut state.home.parties {
        if Some(card.id) == connected {
            card.name.clone_from(&name);
        }
    }
    state.party.name = name;
}

pub(super) fn reset(admin: &mut PartyAdmin) {
    admin.name.clone_from(&admin.saved_profile.name);
    admin
        .description
        .clone_from(&admin.saved_profile.description);
}

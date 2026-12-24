//! The name and the description of a party: what is sent, what stays in
//! the fields, and what they show when somebody else changes the party.

use super::*;
use crate::model::PartyAdmin;

fn typed(view: &mut ViewState, name: &str, description: &str) {
    view.admin.profile.name = Some(name.to_owned());
    view.admin.profile.description = Some(description.to_owned());
}

fn shown(sources: &Sources, view: &ViewState) -> PartyAdmin {
    project(sources, view, NOW).party_admin
}

fn save(view: &mut ViewState, sources: &Sources) -> Vec<Effect> {
    admin(view, sources, AdminCommand::CommitPartyProfile)
}

/// The party, with the settings at revision 3.
fn night_shift() -> Sources {
    let mut sources = with_roles();
    Arc::make_mut(&mut data(&mut sources).settings).description = "Late hours".to_owned();
    sources
}

/// The party has another name and description from now on.
fn party_has(sources: &mut Sources, name: &str, description: &str) {
    let settings = Arc::make_mut(&mut data(sources).settings);
    settings.name = name.to_owned();
    settings.description = description.to_owned();
    settings.revision += 1;
}

#[test]
fn only_what_changed_is_sent_in_the_form_the_party_keeps() {
    let sources = night_shift();
    let mut view = on_party();
    assert!(save(&mut view, &sources).is_empty());

    typed(&mut view, "Night Shift", " Early hours ");
    let effects = save(&mut view, &sources);
    let ask = request(&effects);
    match &ask.request {
        PartyRequest::UpdateServerSettings(update) => {
            assert_eq!(update.base_revision, 3);
            assert_eq!(update.name, None);
            assert_eq!(update.description.as_deref(), Some("Early hours"));
        }
        other => panic!("an update of the settings was expected, not {other:?}"),
    }
    assert_eq!(shown(&sources, &view).description, "Early hours");
}

#[test]
fn what_the_party_would_refuse_is_not_sent_and_stays_as_typed() {
    let sources = night_shift();
    let mut view = on_party();
    let long = "x".repeat(PartyAdmin::DESCRIPTION_MAX + 60);
    let lines = vec!["x"; 33].join("\n");
    for (name, description) in [
        ("  ", "Late hours"),
        ("Night Shift", &long),
        ("Night Shift", &lines),
    ] {
        typed(&mut view, name, description);
        assert!(save(&mut view, &sources).is_empty());
        let admin = shown(&sources, &view);
        assert_eq!((&*admin.name, &*admin.description), (name, description));
        assert!(matches!(admin.profile_change(), Some(Err(_))));
    }
}

/// A party that is older than descriptions with several lines refuses one:
/// it is told, and what was typed is still there to be changed.
#[test]
fn lines_are_sent_and_stay_when_an_older_party_refuses_them() {
    let sources = night_shift();
    let mut view = on_party();
    typed(&mut view, "Night Shift", "Late hours\r\nBring tea\n");
    let effects = save(&mut view, &sources);
    match &request(&effects).request {
        PartyRequest::UpdateServerSettings(update) => {
            assert_eq!(update.description.as_deref(), Some("Late hours\nBring tea"));
        }
        other => panic!("an update of the settings was expected, not {other:?}"),
    }
    settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: msg::failed_save_party_profile().to_owned(),
            then: Then::Nothing,
            result: Err(RequestError::Invalid {
                message: "description: the character U+000A at position 10 is not allowed"
                    .to_owned(),
            }),
        },
        NOW,
    );
    pages_upkeep(&mut view, &sources);
    assert_eq!(view.toasts.len(), 1, "the refusal is told");
    let admin = shown(&sources, &view);
    assert_eq!(admin.description, "Late hours\nBring tea");
    assert!(matches!(admin.profile_change(), Some(Ok(_))));
}

#[test]
fn the_texts_stay_until_the_party_has_them() {
    let mut sources = night_shift();
    let mut view = on_party();
    typed(&mut view, "Day Shift", "Late hours");
    assert_eq!(save(&mut view, &sources).len(), 1);

    // Under way, and refused: what was typed stays, and is not saved.
    pages_upkeep(&mut view, &sources);
    assert!(shown(&sources, &view).profile_change().is_some());
    settle(
        &mut view,
        &sources,
        Outcome::Request {
            party: 1,
            failed: msg::failed_save_party_profile().to_owned(),
            then: Then::Nothing,
            result: Err(RequestError::TimedOut),
        },
        NOW,
    );
    pages_upkeep(&mut view, &sources);
    assert_eq!(view.toasts.len(), 1, "the failure is told");
    let admin = shown(&sources, &view);
    assert_eq!(admin.name, "Day Shift");
    assert!(admin.profile_change().is_some());

    // The party has it: the fields follow the party from here on.
    party_has(&mut sources, "Day Shift", "Late hours");
    pages_upkeep(&mut view, &sources);
    assert_eq!(shown(&sources, &view).profile_change(), None);
    party_has(&mut sources, "Twilight Shift", "Late hours");
    assert_eq!(shown(&sources, &view).name, "Twilight Shift");
}

#[test]
fn a_change_by_somebody_else_takes_nothing_that_was_typed() {
    let mut sources = night_shift();
    let mut view = on_party();
    view.admin.profile.description = Some("Early hours".to_owned());
    party_has(&mut sources, "Twilight Shift", "No agenda");
    pages_upkeep(&mut view, &sources);

    let admin = shown(&sources, &view);
    assert_eq!(admin.description, "Early hours");
    // The name was not touched: it follows, and saving does not undo it.
    assert_eq!(admin.name, "Twilight Shift");
    let effects = save(&mut view, &sources);
    match &request(&effects).request {
        PartyRequest::UpdateServerSettings(update) => {
            assert_eq!(update.name, None);
            assert_eq!(update.description.as_deref(), Some("Early hours"));
            assert_eq!(update.base_revision, 4);
        }
        other => panic!("an update of the settings was expected, not {other:?}"),
    }
}

#[test]
fn leaving_the_page_keeps_the_texts_and_reset_drops_them() {
    let sources = night_shift();
    let mut view = on_party();
    let overview = Command::ShowPartySettings(PartySettingsPage::Overview);
    go(&mut view, &sources, overview.clone());
    typed(&mut view, "Day Shift", "Early hours");

    let roles = Command::ShowPartySettings(PartySettingsPage::Roles);
    for away in [roles, Command::ClosePartySettings, Command::GoBack] {
        go(&mut view, &sources, away);
        go(&mut view, &sources, overview.clone());
        let admin = shown(&sources, &view);
        assert_eq!(
            (&*admin.name, &*admin.description),
            ("Day Shift", "Early hours")
        );
    }

    admin(&mut view, &sources, AdminCommand::ResetPartyProfile);
    let admin = shown(&sources, &view);
    assert_eq!(
        (&*admin.name, &*admin.description),
        ("Night Shift", "Late hours")
    );
    assert_eq!(admin.profile_change(), None);
}

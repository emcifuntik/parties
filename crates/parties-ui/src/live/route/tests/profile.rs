//! What the settings of a party save with a button. The name and the
//! description of the party: what is sent, what stays in the fields, and
//! what they show when somebody else changes the party. A role: that one
//! save of it is under way at a time.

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

/// The one request among `effects` ends with `result`.
fn ends(
    view: &mut ViewState,
    sources: &Sources,
    effects: &[Effect],
    result: Result<Answer, RequestError>,
) {
    let ask = request(effects);
    let outcome = Outcome::Request {
        party: ask.party,
        failed: ask.failed.clone(),
        then: ask.then.clone(),
        result,
    };
    settle(view, sources, outcome, NOW);
    pages_upkeep(view, sources);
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
    let refused = RequestError::Invalid {
        message: "description: the character U+000A is not allowed".to_owned(),
    };
    ends(&mut view, &sources, &effects, Err(refused));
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
    let effects = save(&mut view, &sources);

    // Under way, and refused: what was typed stays, and is not saved.
    pages_upkeep(&mut view, &sources);
    assert!(shown(&sources, &view).profile_change().is_some());
    ends(&mut view, &sources, &effects, Err(RequestError::TimedOut));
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

/// The answer of the party and what it changed come to the window apart, in
/// either order.
#[test]
fn what_is_typed_while_a_save_is_under_way_stays_whatever_it_is() {
    for answer_first in [true, false] {
        let mut sources = night_shift();
        let mut view = on_party();
        typed(&mut view, "Day Shift", "Early hours");
        let effects = save(&mut view, &sources);
        // Back to what the party still has.
        typed(&mut view, "Night Shift", "Late hours");
        pages_upkeep(&mut view, &sources);
        if answer_first {
            ends(&mut view, &sources, &effects, Ok(Answer::Done));
            party_has(&mut sources, "Day Shift", "Early hours");
            pages_upkeep(&mut view, &sources);
        } else {
            party_has(&mut sources, "Day Shift", "Early hours");
            pages_upkeep(&mut view, &sources);
            ends(&mut view, &sources, &effects, Ok(Answer::Done));
        }
        let admin = shown(&sources, &view);
        assert_eq!(
            (&*admin.name, &*admin.description),
            ("Night Shift", "Late hours")
        );
        assert!(admin.profile_change().is_some(), "it is not saved");
        // And it can be: of what the party has now.
        match &request(&save(&mut view, &sources)).request {
            PartyRequest::UpdateServerSettings(update) => {
                assert_eq!(update.base_revision, 4);
                assert_eq!(update.name.as_deref(), Some("Night Shift"));
            }
            other => panic!("an update of the settings was expected, not {other:?}"),
        }
    }
}

#[test]
fn a_profile_is_saved_once_at_a_time() {
    let mut sources = night_shift();
    let mut view = on_party();
    typed(&mut view, "Day Shift", "Late hours");
    let effects = save(&mut view, &sources);
    assert!(save(&mut view, &sources).is_empty(), "before the answer");
    ends(&mut view, &sources, &effects, Ok(Answer::Done));
    // It was taken, and the window has the settings from before.
    assert!(save(&mut view, &sources).is_empty(), "before the change");
    party_has(&mut sources, "Day Shift", "Late hours");
    pages_upkeep(&mut view, &sources);

    // A save that was not done can be tried again, however it ended.
    for error in [
        denied(),
        RequestError::TimedOut,
        RequestError::NoSuchSession,
    ] {
        typed(&mut view, "Twilight Shift", "Late hours");
        let effects = save(&mut view, &sources);
        ends(&mut view, &sources, &effects, Err(error));
        assert_eq!(shown(&sources, &view).name, "Twilight Shift");
    }
    assert_eq!(save(&mut view, &sources).len(), 1);
}

#[test]
fn a_role_is_saved_once_at_a_time() {
    let mut sources = with_roles();
    let mut view = on_party();
    let edit = |view: &mut ViewState, sources: &Sources, role: u64, hoisted: bool| {
        admin(view, sources, AdminCommand::SelectRole(RoleId(role)));
        admin(view, sources, AdminCommand::SetRoleHoisted(hoisted));
        admin(view, sources, AdminCommand::SaveRole)
    };
    let effects = edit(&mut view, &sources, 101, true);
    assert_eq!(effects.len(), 1);
    assert!(admin(&mut view, &sources, AdminCommand::SaveRole).is_empty());
    ends(&mut view, &sources, &effects, Ok(Answer::Done));
    assert!(admin(&mut view, &sources, AdminCommand::SaveRole).is_empty());

    // The party has it: the next change is of the new revision.
    let mut saved = role(101, "Moderator", 2, Permissions::KICK_MEMBERS);
    (saved.hoisted, saved.revision) = (true, 7);
    let regular = role(102, "Regular", 1, Permissions::EMPTY);
    data(&mut sources).roles = table(vec![saved, regular], |role| role.id);
    let effects = edit(&mut view, &sources, 101, false);
    match &request(&effects).request {
        PartyRequest::UpdateRole(update) => assert_eq!(update.base_revision, 7),
        other => panic!("an update of the role was expected, not {other:?}"),
    }
    // Refused, it can be saved again.
    ends(&mut view, &sources, &effects, Err(denied()));
    let again = admin(&mut view, &sources, AdminCommand::SaveRole);
    assert_eq!(again.len(), 1);
    // Another role does not wait for it.
    assert_eq!(edit(&mut view, &sources, 102, true).len(), 1);
}

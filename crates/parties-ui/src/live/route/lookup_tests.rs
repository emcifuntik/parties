//! Asking parties how they are, on sources made by hand: when the saved
//! parties are watched, what the join dialog asks about, what its line
//! says, and the code of a link in its boxes.

use core::time::Duration;

use parties_core::{ServerAnswer, ServerDetails};

use super::super::effect::{Connected, Looked, Lookup, Outcome};
use super::super::project::project;
use super::super::testing::{NOW, key, sources};
use super::super::view::JoinLine;
use super::*;
use crate::model::{JoinServer, Onboarding, SettingsPage};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// What the driver does after every input: the upkeep of the join dialog,
/// then the party it asks about.
fn turn(view: &mut ViewState) -> Option<Lookup> {
    join_upkeep(view);
    wanted_lookup(view)
}

/// The join dialog, open, with `address` in its field as the toolkit put
/// it there.
fn dialog_with(address: &str) -> (ViewState, Sources) {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::AddPartyByAddress);
    view.join.as_mut().expect("the dialog").address = address.to_owned();
    (view, sources)
}

fn server(view: &ViewState) -> &JoinServer {
    &view.join.as_ref().expect("the dialog").server
}

fn code(view: &ViewState) -> &str {
    &view.join.as_ref().expect("the dialog").code
}

/// What a party that shows everything answered.
fn answer(name: &str, users: u32, needs_code: bool, verified: bool) -> ServerAnswer {
    ServerAnswer {
        name: name.to_owned(),
        details: Some(ServerDetails {
            users,
            capacity: 32,
            needs_join_credential: needs_code,
        }),
        round_trip: Duration::from_millis(18),
        verified,
        compatible: true,
    }
}

fn looked(view: &mut ViewState, sources: &Sources, address: &str, found: Looked) {
    let effects = settle(
        view,
        sources,
        Outcome::Looked {
            address: address.to_owned(),
            found,
        },
        NOW,
    );
    assert!(effects.is_empty());
}

fn link(code: Option<&str>) -> String {
    let code = code.map_or_else(String::new, |code| format!("/j/{code}"));
    format!("parties://night.example.org:7801{code}#k={}", key(1))
}

#[test]
fn the_saved_parties_are_watched_while_home_is_on_show_in_a_window_on_the_screen() {
    let mut view = ViewState::new(true, "Mila");
    assert!(parties_watched(&view));
    assert_eq!(watch_effect(false, &view), Some(Effect::WatchParties(true)));
    assert_eq!(watch_effect(true, &view), None);

    // Another view: nobody looks at the parties.
    view.view = View::Settings;
    view.settings_page = SettingsPage::VoiceAndAudio;
    assert!(!parties_watched(&view));
    assert_eq!(watch_effect(true, &view), Some(Effect::WatchParties(false)));
    assert_eq!(watch_effect(false, &view), None);
    view.view = View::Party(PartyId(1));
    assert!(!parties_watched(&view));

    // Home in a window that is in the tray or minimised: nobody looks
    // either. Whether the window has the focus does not matter.
    view.view = View::Home;
    view.attended = false;
    assert!(parties_watched(&view));
    view.shown = false;
    assert!(!parties_watched(&view));
    view.shown = true;

    // The first run has no parties to show.
    view.onboarding = Some(first_step());
    assert!(matches!(view.onboarding, Some(Onboarding::Create(_))));
    assert!(!parties_watched(&view));

    // A dialog over Home does not hide it.
    let (dialog, _) = dialog_with("night.example.org");
    assert!(parties_watched(&dialog));
    // The effect runs in its turn: the last word is the engine's last.
    assert!(Effect::WatchParties(true).in_order());
}

#[test]
fn nothing_is_asked_about_half_an_address_or_while_no_dialog_is_open() {
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(turn(&mut view), None);

    for partial in [
        "",
        "  ",
        "night shift",
        "night.example.org:",
        "parties://night",
    ] {
        let (mut view, _) = dialog_with(partial);
        assert_eq!(turn(&mut view), None, "{partial:?}");
        assert_eq!(server(&view), &JoinServer::Unknown);
    }

    // A whole address names a party, and so does a whole link, which
    // brings the party's key.
    let (mut view, _) = dialog_with(" night.example.org:7801 ");
    let wish = turn(&mut view).expect("a party is named");
    assert_eq!(wish.text, "night.example.org:7801");
    assert_eq!(wish.address.to_string(), "night.example.org:7801");
    assert_eq!(wish.key, None);
    let (mut view, _) = dialog_with(&link(None));
    let wish = turn(&mut view).expect("a party is named");
    assert_eq!(wish.key, Some(key(1)));
    // The wish does not change while the text does not.
    assert_eq!(turn(&mut view), Some(wish));
}

#[test]
fn the_line_goes_from_looking_to_found_and_says_what_the_party_told() {
    let (mut view, sources) = dialog_with("night.example.org");
    let wish = turn(&mut view).expect("a party is named");

    looked(&mut view, &sources, &wish.text, Looked::Looking);
    assert_eq!(server(&view), &JoinServer::Looking);
    // The line is about this text: the upkeep leaves it, and the wish
    // stands while the engine is asked.
    assert_eq!(turn(&mut view), Some(wish.clone()));
    assert_eq!(server(&view), &JoinServer::Looking);

    looked(
        &mut view,
        &sources,
        &wish.text,
        Looked::Found(answer("Night Shift", 12, true, false)),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: Some(12),
            needs_code: true,
            // A typed address: no key to check the answer against.
            verified: false,
        }
    );
    assert_eq!(turn(&mut view), Some(wish));
    // The projection shows the line as the view state has it.
    let shown = project(&sources, &view, NOW);
    assert_eq!(
        shown.join.expect("the dialog").server,
        JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: Some(12),
            needs_code: true,
            verified: false,
        }
    );
}

#[test]
fn only_an_answer_that_was_checked_against_a_key_is_shown_as_verified() {
    // A typed address: the engine had no key for the answer, and the line
    // says that nobody vouches for it.
    let (mut view, sources) = dialog_with("night.example.org");
    let wish = turn(&mut view).expect("a party is named");
    assert_eq!(wish.key, None);
    looked(
        &mut view,
        &sources,
        &wish.text,
        Looked::Found(answer("Night Shift", 12, false, false)),
    );
    assert!(server(&view).is_unverified());
    assert!(
        project(&sources, &view, NOW)
            .join
            .expect("the dialog")
            .server
            .is_unverified()
    );

    // A join link brings the key: the engine counts only an answer that
    // key signed, and says so. No note.
    let text = link(None);
    let (mut view, sources) = dialog_with(&text);
    let wish = turn(&mut view).expect("the link names a party");
    assert_eq!(wish.key, Some(key(1)));
    looked(
        &mut view,
        &sources,
        &wish.text,
        Looked::Found(answer("Night Shift", 12, false, true)),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: Some(12),
            needs_code: false,
            verified: true,
        }
    );
    assert!(!server(&view).is_unverified());

    // The lines that found nothing have nothing to vouch for.
    for line in [
        JoinServer::Unknown,
        JoinServer::Looking,
        JoinServer::Unreachable,
    ] {
        assert!(!line.is_unverified(), "{line:?}");
    }
}

#[test]
fn a_party_that_keeps_its_numbers_or_has_no_name_to_show_is_still_found() {
    let (mut view, sources) = dialog_with("night.example.org");
    turn(&mut view);
    // The operator tells the name and no more.
    looked(
        &mut view,
        &sources,
        "night.example.org",
        Looked::Found(ServerAnswer {
            details: None,
            ..answer("Night Shift", 0, false, false)
        }),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: None,
            needs_code: false,
            verified: false,
        }
    );
    // The engine handed out no name: what the party sent was not one. The
    // line has the window's own word in its place.
    looked(
        &mut view,
        &sources,
        "night.example.org",
        Looked::Found(answer("", 3, false, false)),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "A party".to_owned(),
            online: Some(3),
            needs_code: false,
            verified: false,
        }
    );
}

#[test]
fn nobody_answering_is_a_line_and_nothing_else() {
    let (mut view, sources) = dialog_with("night.example.org");
    turn(&mut view);
    looked(&mut view, &sources, "night.example.org", Looked::Looking);
    looked(&mut view, &sources, "night.example.org", Looked::Nobody);
    assert_eq!(server(&view), &JoinServer::Unreachable);
    let dialog = view.join.as_ref().expect("the dialog stays");
    assert_eq!(dialog.error, None, "no error is shown for a query");
    assert!(view.toasts.is_empty(), "and no notice");
    assert_eq!(view.prompt, None);

    // The user may still connect: the line holds nobody up.
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert!(matches!(effects.as_slice(), [Effect::Join(_)]));
}

#[test]
fn an_answer_for_another_text_than_the_field_holds_is_not_shown() {
    let (mut view, sources) = dialog_with("night.example.org");
    turn(&mut view);
    looked(&mut view, &sources, "night.example.org", Looked::Looking);

    // The user types on: the line is about a text that is gone.
    view.join.as_mut().expect("the dialog").address = "night.example.org:78".to_owned();
    let wish = turn(&mut view).expect("another party is named");
    assert_eq!(wish.text, "night.example.org:78");
    assert_eq!(server(&view), &JoinServer::Unknown);

    // The answer for the old text arrives late: dropped.
    looked(
        &mut view,
        &sources,
        "night.example.org",
        Looked::Found(answer("Night Shift", 12, false, false)),
    );
    assert_eq!(server(&view), &JoinServer::Unknown);

    // And an answer for a dialog that was closed changes nothing.
    go(&mut view, &sources, Command::CancelJoin);
    looked(
        &mut view,
        &sources,
        "night.example.org:78",
        Looked::Found(answer("Night Shift", 12, false, false)),
    );
    assert_eq!(view.join, None);
    assert_eq!(turn(&mut view), None);
    assert_eq!(
        (view.join_line.clone(), view.join_link.clone()),
        (None, None)
    );
}

#[test]
fn the_same_address_is_asked_about_anew_after_its_line_was_taken_away() {
    let (mut view, sources) = dialog_with("night.example.org");
    let first = turn(&mut view).expect("a party is named");
    looked(
        &mut view,
        &sources,
        "night.example.org",
        Looked::Found(answer("Night Shift", 12, false, false)),
    );
    // As long as the line stands, the wish is the one that was asked: the
    // driver does not ask twice.
    assert_eq!(turn(&mut view), Some(first.clone()));

    // The user types a character and takes it back, and a turn sees the
    // field in between: the line is gone, and the address the field holds
    // again is a new thing to ask about.
    view.join.as_mut().expect("the dialog").address = "night.example.orgx".to_owned();
    let between = turn(&mut view).expect("a party is named");
    assert_ne!(between.serial, first.serial);
    assert_eq!(server(&view), &JoinServer::Unknown);
    view.join.as_mut().expect("the dialog").address = "night.example.org".to_owned();
    let again = turn(&mut view).expect("a party is named");
    assert_eq!(again.text, first.text);
    assert_ne!(
        again, first,
        "the line is gone: the address is asked about anew"
    );
    // Nothing was taken away the second time: the wish stands.
    assert_eq!(turn(&mut view), Some(again.clone()));

    // A connect that failed takes the line away as well, in one turn: the
    // wish before it and the wish after it differ, whether or not the
    // driver saw that nothing was wanted in between.
    looked(&mut view, &sources, "night.example.org", Looked::Nobody);
    go(&mut view, &sources, Command::ContinueJoin);
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::Failed("Nothing answers at that address.".to_owned()),
            accepted_key: None,
        },
        NOW,
    );
    let after = turn(&mut view).expect("a party is named");
    assert_eq!(after.text, again.text);
    assert_ne!(after, again);

    // And so does a dialog that is opened anew with the same address.
    go(&mut view, &sources, Command::CancelJoin);
    go(&mut view, &sources, Command::AddPartyByAddress);
    view.join.as_mut().expect("the dialog").address = "night.example.org".to_owned();
    let reopened = turn(&mut view).expect("a party is named");
    assert_ne!(reopened, after);
}

#[test]
fn a_lookup_does_not_hold_a_connect_up_and_a_connect_owns_the_line() {
    let (mut view, sources) = dialog_with("night.example.org");
    turn(&mut view);
    looked(&mut view, &sources, "night.example.org", Looked::Looking);
    // "Looking" is the line of a query here, not of a connect: Continue
    // connects.
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert!(matches!(effects.as_slice(), [Effect::Join(_)]));
    assert!(view.joining);
    assert_eq!(server(&view), &JoinServer::Looking);
    // One attempt at a time.
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());

    // While the connect is under way nothing is asked, and an answer of
    // the query that was under way does not write over the connect's line.
    assert_eq!(turn(&mut view), None);
    looked(&mut view, &sources, "night.example.org", Looked::Nobody);
    assert_eq!(server(&view), &JoinServer::Looking);

    // The party asks for a join code: it said so itself, and it is not
    // asked again while the address stays.
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::JoinRequired {
                server_key: key(1),
                name: "Night Shift".to_owned(),
            },
            accepted_key: None,
        },
        NOW,
    );
    let found = JoinServer::Found {
        name: "Night Shift".to_owned(),
        online: None,
        needs_code: true,
        // Said in a handshake with a party whose key was checked.
        verified: true,
    };
    assert_eq!(server(&view), &found);
    assert_eq!(
        view.join_line,
        Some(JoinLine {
            address: "night.example.org".to_owned(),
            from_connect: true,
        })
    );
    assert_eq!(turn(&mut view), None);
    assert_eq!(server(&view), &found);
    // A query that answers late does not take the party's word away.
    looked(
        &mut view,
        &sources,
        "night.example.org",
        Looked::Found(answer("Somebody Else", 1, false, false)),
    );
    assert_eq!(server(&view), &found);

    // Another address is asked about again.
    view.join.as_mut().expect("the dialog").address = "other.example.org".to_owned();
    assert_eq!(
        turn(&mut view).map(|wish| wish.text),
        Some("other.example.org".to_owned())
    );
    assert_eq!(server(&view), &JoinServer::Unknown);
}

#[test]
fn a_connect_that_failed_leaves_the_address_to_be_asked_about_again() {
    let (mut view, sources) = dialog_with("night.example.org");
    turn(&mut view);
    go(&mut view, &sources, Command::ContinueJoin);
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::Failed("Nothing answers at that address.".to_owned()),
            accepted_key: None,
        },
        NOW,
    );
    assert_eq!(server(&view), &JoinServer::Unknown);
    assert_eq!(view.join_line, None);
    assert_eq!(
        turn(&mut view).map(|wish| wish.text),
        Some("night.example.org".to_owned())
    );
    // The reason the connect failed stays where it is.
    assert_eq!(
        view.join
            .as_ref()
            .and_then(|dialog| dialog.error.as_deref()),
        Some("Nothing answers at that address.")
    );
}

#[test]
fn a_link_with_a_code_fills_the_boxes_once() {
    // As the shell does for a link from outside: the dialog, then the link
    // in its address field.
    let (mut view, _) = dialog_with(&link(Some("7KQ2M-9X01T")));
    assert_eq!(code(&view), "");
    let wish = turn(&mut view).expect("the link names a party");
    assert_eq!(code(&view), "7KQ2M9X01T");
    assert_eq!(wish.key, Some(key(1)));

    // What the user types into the boxes afterwards is theirs: the link
    // does not write over it with every turn.
    view.join.as_mut().expect("the dialog").code = "7KQ2M".to_owned();
    turn(&mut view);
    assert_eq!(code(&view), "7KQ2M");

    // Another link fills them again, and takes the refusal of the old
    // code with it.
    let dialog = view.join.as_mut().expect("the dialog");
    dialog.error = Some("This code was already used or has expired.".to_owned());
    dialog.address = link(Some("4XR2P-K7QMD"));
    turn(&mut view);
    let dialog = view.join.as_ref().expect("the dialog");
    assert_eq!(dialog.code, "4XR2PK7QMD");
    assert_eq!(dialog.error, None);

    // A link without a code, and an address, leave the boxes alone.
    view.join.as_mut().expect("the dialog").address = link(None);
    turn(&mut view);
    assert_eq!(code(&view), "4XR2PK7QMD");
    assert_eq!(view.join_link, None);
    view.join.as_mut().expect("the dialog").address = "night.example.org".to_owned();
    turn(&mut view);
    assert_eq!(code(&view), "4XR2PK7QMD");

    // The same link once more is a new link: it was gone in between.
    view.join.as_mut().expect("the dialog").address = link(Some("7KQ2M-9X01T"));
    turn(&mut view);
    assert_eq!(code(&view), "7KQ2M9X01T");
}

#[test]
fn a_link_fills_the_boxes_while_a_connect_is_under_way_too() {
    // The link arrives, and "Continue" is pressed in the same breath.
    let (mut view, sources) = dialog_with(&link(Some("7KQ2M-9X01T")));
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert!(matches!(effects.as_slice(), [Effect::Join(_)]));
    assert_eq!(turn(&mut view), None, "a connect is under way");
    assert_eq!(code(&view), "7KQ2M9X01T");
    assert_eq!(server(&view), &JoinServer::Looking);
}

#[test]
fn a_new_dialog_starts_without_a_line() {
    let (mut view, sources) = dialog_with("night.example.org");
    turn(&mut view);
    looked(
        &mut view,
        &sources,
        "night.example.org",
        Looked::Found(answer("Night Shift", 12, false, false)),
    );
    assert!(view.join_line.is_some());
    // The dialog is opened again, from Home's code field this time.
    view.home_join_code = "K7QMD4XR2P".to_owned();
    go(&mut view, &sources, Command::JoinWithCode);
    assert_eq!(view.join_line, None);
    assert_eq!(server(&view), &JoinServer::Unknown);
    assert_eq!(code(&view), "K7QMD4XR2P");
    assert_eq!(turn(&mut view), None, "the field is empty");
}

#[test]
fn a_link_from_outside_is_not_asked_about_until_the_field_changes() {
    let link = format!(
        "parties://voice.example.org:7800/j/7KQ2M-9X01T#k={}",
        key(3)
    );
    let (mut view, _) = dialog_with(&link);
    // Without the shell's word a link in the field is asked about.
    assert!(turn(&mut view).is_some());

    // The shell says where the text came from: nothing is asked, and the
    // code of the link is in the boxes all the same.
    view.join_unasked = Some(link.clone());
    assert_eq!(turn(&mut view), None);
    assert_eq!(turn(&mut view), None);
    // And the line says that nothing was sent, not "type an address".
    assert_eq!(server(&view), &JoinServer::NotAsked);
    let code: String =
        crate::model::JoinDialog::code_characters(&view.join.as_ref().expect("the dialog").code)
            .into_iter()
            .collect();
    assert_eq!(code, "7KQ2M9X01T");

    // What the user writes into the field is theirs to ask about, and so
    // is the same link when they put it back themselves.
    view.join.as_mut().expect("the dialog").address = "voice.example.org".to_owned();
    assert!(turn(&mut view).is_some());
    assert_eq!(view.join_unasked, None);
    assert_ne!(server(&view), &JoinServer::NotAsked);
    view.join.as_mut().expect("the dialog").address = link;
    assert!(turn(&mut view).is_some());

    // A dialog that closed takes the word with it.
    view.join_unasked = Some("x".to_owned());
    view.join = None;
    join_upkeep(&mut view);
    assert_eq!(view.join_unasked, None);
}

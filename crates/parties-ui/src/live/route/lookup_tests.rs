//! Asking parties how they are, on sources made by hand: when the saved
//! parties are watched, what the join dialog reads out of the code in its
//! field, what it asks about, and what its line says.

use core::time::Duration;

use parties_core::{ServerAnswer, ServerDetails};
use parties_identity::{Host, JoinLink};

use super::super::effect::{Connected, Looked, Lookup, Outcome};
use super::super::project::project;
use super::super::testing::{NOW, key, sources};
use super::super::view::JoinLine;
use super::*;
use crate::model::{JoinHolds, JoinServer, Onboarding, SettingsPage};

fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    route(view, sources, command, NOW)
}

/// What the driver does after every input: the upkeep of the join dialog,
/// then the party it asks about.
fn turn(view: &mut ViewState) -> Option<Lookup> {
    join_upkeep(view);
    wanted_lookup(view)
}

/// A join code of the party at `host`, with the key of seed 1; with a
/// secret unless `secret` is `None`.
fn join_code(host: &str, port: u16, secret: Option<&str>) -> JoinLink {
    JoinLink::new(
        Host::parse(host).expect("a host"),
        port,
        secret.map(|secret| secret.parse().expect("a secret")),
        key(1),
    )
    .expect("a code")
}

/// The join code of Night Shift, as a person is handed it.
fn night() -> String {
    join_code("night.example.org", 7801, Some("7KQ2M-9X01T"))
        .to_code()
        .as_str()
        .to_owned()
}

/// The join code of another party.
fn other() -> String {
    join_code("other.example.org", 7800, Some("4XR2P-K7QMD"))
        .to_code()
        .as_str()
        .to_owned()
}

/// The join dialog, open, with `text` in its field as the toolkit put it
/// there.
fn dialog_with(text: &str) -> (ViewState, Sources) {
    let sources = sources(vec![]);
    let mut view = ViewState::new(true, "Mila");
    go(&mut view, &sources, Command::JoinWithCode);
    view.join.as_mut().expect("the dialog").code = text.to_owned();
    (view, sources)
}

fn set(view: &mut ViewState, text: &str) {
    view.join.as_mut().expect("the dialog").code = text.to_owned();
}

fn server(view: &ViewState) -> &JoinServer {
    &view.join.as_ref().expect("the dialog").server
}

fn holds(view: &ViewState) -> &JoinHolds {
    &view.join.as_ref().expect("the dialog").holds
}

/// What a party that shows everything answered, signed by the key the
/// client has pinned for its address unless `verified` says otherwise.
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

fn looked(view: &mut ViewState, sources: &Sources, text: &str, found: Looked) {
    let effects = settle(
        view,
        sources,
        Outcome::Looked {
            address: text.to_owned(),
            found,
        },
        NOW,
    );
    assert!(effects.is_empty());
}

fn link(code: Option<&str>) -> String {
    let code = code.map_or_else(String::new, |code| format!("/j/{code}"));
    format!(
        "parties://night.example.org:7801{code}#h={}",
        parties_identity::KeyHash::of(&key(1))
    )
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
    let (dialog, _) = dialog_with(&night());
    assert!(parties_watched(&dialog));
    // The effect runs in its turn: the last word is the engine's last.
    assert!(Effect::WatchParties(true).in_order());
}

#[test]
fn what_a_code_holds_is_read_from_the_text_and_nothing_is_asked_about_less_than_a_code() {
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(turn(&mut view), None, "no dialog is open");

    // An empty field, half a code, an address, half a link: no party is
    // named, nobody is asked, and the dialog says which of these it is.
    let whole = night();
    let (mut view, _) = dialog_with("");
    assert_eq!(turn(&mut view), None);
    assert_eq!(holds(&view), &JoinHolds::Nothing);
    assert_eq!(server(&view), &JoinServer::Unknown);
    for part in [&whole[..30], "7KQ2M-9X01T"] {
        set(&mut view, part);
        assert_eq!(turn(&mut view), None);
        assert_eq!(holds(&view), &JoinHolds::Unfinished);
    }
    for no_code in ["night.example.org:7801", "parties://night"] {
        set(&mut view, no_code);
        assert_eq!(turn(&mut view), None, "{no_code:?}");
        assert!(
            matches!(holds(&view), JoinHolds::Invalid { .. }),
            "{no_code:?}: {:?}",
            holds(&view)
        );
        assert_eq!(server(&view), &JoinServer::Unknown);
    }

    // A whole code: where it leads and that it admits is on show from
    // this turn on, before anybody was asked anything; and the party it
    // names is the wish.
    set(&mut view, &format!(" {whole} "));
    let wish = turn(&mut view).expect("a party is named");
    assert_eq!(
        holds(&view),
        &JoinHolds::Party {
            address: "night.example.org:7801".to_owned(),
            admits: true,
        }
    );
    assert_eq!(server(&view), &JoinServer::Unknown, "nobody was asked yet");
    assert_eq!(wish.text, whole);
    assert_eq!(wish.address.to_string(), "night.example.org:7801");
    // The wish does not change while the text does not.
    assert_eq!(turn(&mut view), Some(wish.clone()));
    // The link of the code names the same party.
    set(&mut view, &link(Some("7KQ2M-9X01T")));
    let linked = turn(&mut view).expect("a party is named");
    assert_eq!(linked.address, wish.address);
    assert_eq!(
        holds(&view),
        &JoinHolds::Party {
            address: "night.example.org:7801".to_owned(),
            admits: true,
        }
    );
    // A code, or a link, without a secret says so.
    set(&mut view, &link(None));
    assert!(turn(&mut view).is_some());
    assert_eq!(
        holds(&view),
        &JoinHolds::Party {
            address: "night.example.org:7801".to_owned(),
            admits: false,
        }
    );
    // The projection shows what the view state has.
    let shown = project(&sources(vec![]), &view, NOW);
    assert_eq!(&shown.join.expect("the dialog").holds, holds(&view));
}

#[test]
fn a_typing_mistake_is_told_and_nobody_is_ever_asked_about_it() {
    let whole = night();
    let mut mistyped = whole.clone().into_bytes();
    mistyped[20] = if mistyped[20] == b'A' { b'B' } else { b'A' };
    let mistyped = String::from_utf8(mistyped).expect("ASCII");
    let (mut view, sources) = dialog_with(&mistyped);
    assert_eq!(
        turn(&mut view),
        None,
        "no party is named by a mistyped code"
    );
    assert_eq!(
        holds(&view),
        &JoinHolds::Invalid {
            reason: JoinHolds::TYPING_MISTAKE.to_owned(),
        }
    );
    // "Join" sends nothing either: the mistake stands under the field.
    assert!(go(&mut view, &sources, Command::ContinueJoin).is_empty());
    assert!(!view.joining);
    assert_eq!(server(&view), &JoinServer::Unknown);
    // Corrected, the code names its party.
    set(&mut view, &whole);
    assert!(turn(&mut view).is_some());
    assert!(holds(&view).is_party());
}

#[test]
fn the_line_goes_from_looking_to_found_and_says_what_the_party_told() {
    let (mut view, sources) = dialog_with(&night());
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
        Looked::Found(answer("Night Shift", 12, true, true)),
    );
    let found = JoinServer::Found {
        name: "Night Shift".to_owned(),
        online: Some(12),
        // The code admits: that the party asks new people for a join code
        // is no news to its bearer.
        needs_code: false,
    };
    assert_eq!(server(&view), &found);
    assert_eq!(turn(&mut view), Some(wish));
    // The projection shows the line as the view state has it.
    let shown = project(&sources, &view, NOW);
    assert_eq!(shown.join.expect("the dialog").server, found);
}

/// What somebody at the address of the code says when the key the code
/// names did not sign it (another key, or a signature that does not hold)
/// is nobody's word: the line says that a server answers, and shows
/// neither the name nor the count it was told.
#[test]
fn an_answer_nobody_vouches_for_says_that_somebody_is_there_and_no_more() {
    let (mut view, sources) = dialog_with(&night());
    let wish = turn(&mut view).expect("a party is named");
    // The wish carries the hash the code names the key by.
    let code = JoinLink::read(&night()).expect("a join code");
    assert_eq!(&wish.key_hash, code.key_hash());
    looked(&mut view, &sources, &wish.text, Looked::OtherKey);
    assert_eq!(server(&view), &JoinServer::Answers);
    looked(
        &mut view,
        &sources,
        &wish.text,
        Looked::Found(answer("Night Shift", 12, false, false)),
    );
    assert_eq!(server(&view), &JoinServer::Answers);
    let shown = project(&sources, &view, NOW);
    assert_eq!(shown.join.expect("the dialog").server, JoinServer::Answers);
    // The line holds nobody up, and the key is checked by "Join".
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert!(matches!(effects.as_slice(), [Effect::Join(_)]));

    // A code that only says where the party is: that new people need a
    // join code there is worth saying.
    let bare = join_code("night.example.org", 7801, None).to_code();
    let (mut view, sources) = dialog_with(&bare);
    let wish = turn(&mut view).expect("a party is named");
    looked(
        &mut view,
        &sources,
        &wish.text,
        Looked::Found(answer("Night Shift", 12, true, true)),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: Some(12),
            needs_code: true,
        }
    );
}

#[test]
fn a_party_that_keeps_its_numbers_or_has_no_name_to_show_is_still_found() {
    let text = night();
    let (mut view, sources) = dialog_with(&text);
    turn(&mut view);
    // The operator tells the name and no more.
    looked(
        &mut view,
        &sources,
        &text,
        Looked::Found(ServerAnswer {
            details: None,
            ..answer("Night Shift", 0, false, true)
        }),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "Night Shift".to_owned(),
            online: None,
            needs_code: false,
        }
    );
    // The engine handed out no name: what the party sent was not one. The
    // line has the window's own word in its place.
    looked(
        &mut view,
        &sources,
        &text,
        Looked::Found(answer("", 3, false, true)),
    );
    assert_eq!(
        server(&view),
        &JoinServer::Found {
            name: "A party".to_owned(),
            online: Some(3),
            needs_code: false,
        }
    );
}

#[test]
fn nobody_answering_is_a_line_and_nothing_else() {
    let text = night();
    let (mut view, sources) = dialog_with(&text);
    turn(&mut view);
    looked(&mut view, &sources, &text, Looked::Looking);
    looked(&mut view, &sources, &text, Looked::Nobody);
    assert_eq!(server(&view), &JoinServer::Unreachable);
    let dialog = view.join.as_ref().expect("the dialog stays");
    assert_eq!(dialog.error, None, "no error is shown for a query");
    assert!(view.toasts.is_empty(), "and no notice");
    assert_eq!(view.prompt, None);

    // The user may still join: the line holds nobody up.
    let effects = go(&mut view, &sources, Command::ContinueJoin);
    assert!(matches!(effects.as_slice(), [Effect::Join(_)]));
}

#[test]
fn an_answer_for_another_text_than_the_field_holds_is_not_shown() {
    let first = night();
    let (mut view, sources) = dialog_with(&first);
    turn(&mut view);
    looked(&mut view, &sources, &first, Looked::Looking);

    // Another code is pasted: the line is about a text that is gone.
    let second = other();
    set(&mut view, &second);
    let wish = turn(&mut view).expect("another party is named");
    assert_eq!(wish.text, second);
    assert_eq!(wish.address.to_string(), "other.example.org:7800");
    assert_eq!(server(&view), &JoinServer::Unknown);

    // The answer for the old text arrives late: dropped.
    looked(
        &mut view,
        &sources,
        &first,
        Looked::Found(answer("Night Shift", 12, false, true)),
    );
    assert_eq!(server(&view), &JoinServer::Unknown);

    // And an answer for a dialog that was closed changes nothing.
    go(&mut view, &sources, Command::CancelJoin);
    looked(
        &mut view,
        &sources,
        &second,
        Looked::Found(answer("Night Shift", 12, false, true)),
    );
    assert_eq!(view.join, None);
    assert_eq!(turn(&mut view), None);
    assert_eq!(view.join_line, None);
}

#[test]
fn the_same_code_is_asked_about_anew_after_its_line_was_taken_away() {
    let text = night();
    let (mut view, sources) = dialog_with(&text);
    let first = turn(&mut view).expect("a party is named");
    looked(
        &mut view,
        &sources,
        &text,
        Looked::Found(answer("Night Shift", 12, false, true)),
    );
    // As long as the line stands, the wish is the one that was asked: the
    // driver does not ask twice.
    assert_eq!(turn(&mut view), Some(first.clone()));

    // The user cuts the last character and puts it back, and a turn sees
    // the field in between: the line is gone, and the code the field
    // holds again is a new thing to ask about.
    set(&mut view, &text[..text.len() - 1]);
    assert_eq!(turn(&mut view), None, "less than a code names no party");
    assert_eq!(server(&view), &JoinServer::Unknown);
    set(&mut view, &text);
    let again = turn(&mut view).expect("a party is named");
    assert_eq!(again.text, first.text);
    assert_ne!(
        again, first,
        "the line is gone: the code is asked about anew"
    );
    // Nothing was taken away the second time: the wish stands.
    assert_eq!(turn(&mut view), Some(again.clone()));

    // A connect that failed takes the line away as well, in one turn: the
    // wish before it and the wish after it differ, whether or not the
    // driver saw that nothing was wanted in between.
    looked(&mut view, &sources, &text, Looked::Nobody);
    go(&mut view, &sources, Command::ContinueJoin);
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::Failed("Nothing answers at the address of this party.".to_owned()),
        },
        NOW,
    );
    let after = turn(&mut view).expect("a party is named");
    assert_eq!(after.text, again.text);
    assert_ne!(after, again);

    // And so does a dialog that is opened anew with the same code.
    go(&mut view, &sources, Command::CancelJoin);
    go(&mut view, &sources, Command::JoinWithCode);
    set(&mut view, &text);
    let reopened = turn(&mut view).expect("a party is named");
    assert_ne!(reopened, after);
}

#[test]
fn a_lookup_does_not_hold_a_connect_up_and_a_connect_owns_the_line() {
    let text = night();
    let (mut view, sources) = dialog_with(&text);
    turn(&mut view);
    looked(&mut view, &sources, &text, Looked::Looking);
    // "Looking" is the line of a query here, not of a connect: Join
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
    looked(&mut view, &sources, &text, Looked::Nobody);
    assert_eq!(server(&view), &JoinServer::Looking);

    // The party refuses the code: it said so itself, and it is not asked
    // again while the code stays.
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::JoinRequired {
                server_key: key(1),
                name: "Night Shift".to_owned(),
            },
        },
        NOW,
    );
    let found = JoinServer::Found {
        name: "Night Shift".to_owned(),
        online: None,
        needs_code: false,
    };
    assert_eq!(server(&view), &found);
    assert_eq!(
        view.join_line,
        Some(JoinLine {
            address: text.clone(),
            from_connect: true,
        })
    );
    assert_eq!(turn(&mut view), None);
    assert_eq!(server(&view), &found);
    // A query that answers late does not take the party's word away.
    looked(
        &mut view,
        &sources,
        &text,
        Looked::Found(answer("Somebody Else", 1, false, true)),
    );
    assert_eq!(server(&view), &found);

    // Another code is asked about again.
    let second = other();
    set(&mut view, &second);
    assert_eq!(turn(&mut view).map(|wish| wish.text), Some(second));
    assert_eq!(server(&view), &JoinServer::Unknown);
}

#[test]
fn a_connect_that_failed_leaves_the_party_to_be_asked_about_again() {
    let text = night();
    let (mut view, sources) = dialog_with(&text);
    turn(&mut view);
    go(&mut view, &sources, Command::ContinueJoin);
    settle(
        &mut view,
        &sources,
        Outcome::Join {
            result: Connected::Failed("Nothing answers at the address of this party.".to_owned()),
        },
        NOW,
    );
    assert_eq!(server(&view), &JoinServer::Unknown);
    assert_eq!(view.join_line, None);
    assert_eq!(turn(&mut view).map(|wish| wish.text), Some(text));
    // The reason the connect failed stays where it is.
    assert_eq!(
        view.join
            .as_ref()
            .and_then(|dialog| dialog.error.as_deref()),
        Some("Nothing answers at the address of this party.")
    );
}

#[test]
fn a_new_dialog_starts_without_a_line_and_with_the_code_of_home() {
    let text = night();
    let (mut view, sources) = dialog_with(&text);
    turn(&mut view);
    looked(
        &mut view,
        &sources,
        &text,
        Looked::Found(answer("Night Shift", 12, false, true)),
    );
    assert!(view.join_line.is_some());
    // The dialog is opened again, from Home's code field this time: what
    // the code holds is on show at once, before any turn asked anybody.
    let second = other();
    view.home_join_code.clone_from(&second);
    go(&mut view, &sources, Command::JoinWithCode);
    assert_eq!(view.join_line, None);
    assert_eq!(server(&view), &JoinServer::Unknown);
    assert_eq!(view.join.as_ref().expect("the dialog").code, second);
    assert_eq!(
        holds(&view),
        &JoinHolds::Party {
            address: "other.example.org:7800".to_owned(),
            admits: true,
        }
    );
    // An empty field of Home opens an empty dialog.
    view.home_join_code.clear();
    go(&mut view, &sources, Command::JoinWithCode);
    assert_eq!(holds(&view), &JoinHolds::Nothing);
    assert_eq!(turn(&mut view), None, "the field is empty");
}

#[test]
fn a_link_from_outside_is_not_asked_about_until_the_field_changes() {
    let link = format!(
        "parties://voice.example.org:7800/j/7KQ2M-9X01T#h={}",
        parties_identity::KeyHash::of(&key(3))
    );
    let (mut view, _) = dialog_with(&link);
    // Without the shell's word a link in the field is asked about.
    assert!(turn(&mut view).is_some());

    // The shell says where the text came from: nothing is asked. What the
    // link holds is read from it all the same, and shown.
    view.join_unasked = Some(link.clone());
    assert_eq!(turn(&mut view), None);
    assert_eq!(turn(&mut view), None);
    // And the line says that nothing was sent.
    assert_eq!(server(&view), &JoinServer::NotAsked);
    assert_eq!(
        holds(&view),
        &JoinHolds::Party {
            address: "voice.example.org:7800".to_owned(),
            admits: true,
        }
    );

    // What the user writes into the field is theirs to ask about, and so
    // is the same link when they put it back themselves.
    set(&mut view, &night());
    assert!(turn(&mut view).is_some());
    assert_eq!(view.join_unasked, None);
    assert_ne!(server(&view), &JoinServer::NotAsked);
    set(&mut view, &link);
    assert!(turn(&mut view).is_some());

    // A dialog that closed takes the word with it.
    view.join_unasked = Some("x".to_owned());
    view.join = None;
    join_upkeep(&mut view);
    assert_eq!(view.join_unasked, None);
}

//! "Join a party" on the phone: what it says about the code, and what Return
//! and "back" do. Where the user is after it is in `phone_joined.rs`.

mod common;

use common::{
    entrance::{self, HASH, found, join, join_whole, leads, new_key_in_code},
    looks::{has_icon, ink, texts},
    phone::{KEYBOARD, Phone},
};
use lurq::{
    components::{ContentKind, KeyboardKind, ReturnKey},
    layout::quad::QuadContent,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{CHANNEL_GENERAL, FIXTURE_JOIN_CODE, REFUSED_JOIN_CODE},
    model::{JoinHolds, JoinServer},
    theme::Tokens,
};

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// What is said about the code.
fn known(phone: &Phone) -> Vec<String> {
    texts(phone, "phone-join-known")
}

/// Whether "Join" can be pressed.
fn can_join(phone: &mut Phone) -> bool {
    !phone.window.has_class("phone-join-accept", "dim")
}

// --- Where it is ---

#[test]
fn it_lies_over_the_page_the_user_is_on_and_back_leaves_it() {
    let mut phone = Phone::new(entrance::on_party());
    phone.press("phone-tab-chat");
    phone.window.model.dispatch(Command::JoinWithCode);
    phone.settle();
    assert_eq!(phone.window.text("phone-whole-title"), "Join a party");
    assert!(!phone.exists("phone-tabs") && !phone.exists("phone-voice-strip"));

    phone.sent();
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelJoin]);
    assert!(!phone.exists("phone-join-page"));
    assert!(phone.exists("phone-channels"), "the page it lay over");

    // The button at the top does the same.
    phone.window.model.dispatch(Command::JoinWithCode);
    phone.settle();
    phone.sent();
    phone.press("phone-whole-back");
    assert_eq!(phone.sent(), [Command::CancelJoin]);
    assert!(phone.exists("phone-channels"));
}

#[test]
fn a_question_under_a_late_answer_is_not_left_by_the_same_press() {
    // The core did not answer the first press on "back" yet.
    let mut phone = Phone::new(join_whole(JoinServer::Answers));
    phone.change(|state| state.trust = Some(new_key_in_code()));
    phone.slow_core();
    phone.window.click("phone-whole-back");
    assert_eq!(phone.sent(), [Command::CancelTrust]);
    phone.answer();
    phone.settle();
    assert_eq!(phone.window.text("phone-whole-title"), "Join a party");
}

// --- What it says ---

#[test]
fn it_says_what_the_code_holds_and_what_its_party_answered() {
    let line = |holds: JoinHolds, server: JoinServer| {
        let phone = Phone::new(join(holds, server));
        known(&phone)
    };
    let wrong = JoinHolds::Invalid {
        reason: "This code has a typing mistake.".to_owned(),
    };
    assert_eq!(
        line(JoinHolds::Nothing, JoinServer::Unknown),
        Vec::<String>::new()
    );
    assert_eq!(
        line(JoinHolds::Unfinished, JoinServer::Unknown),
        ["This is not a whole join code yet."]
    );
    assert_eq!(
        line(wrong, JoinServer::Unknown),
        ["This code has a typing mistake."]
    );

    const LEADS: &str = "Leads to the party at night.example.org:7800";
    const KEY: &str = "The code names the party's key: a server with another key is refused.";
    assert_eq!(line(leads(true), JoinServer::Unknown), [LEADS, KEY]);
    let without_secret = line(leads(false), JoinServer::Unknown);
    assert!(without_secret[2].starts_with("This code only says where the party is."));

    let answers = [
        (JoinServer::NotAsked, "Nothing was sent to this party yet."),
        (JoinServer::Looking, "Looking for the party\u{2026}"),
        (
            JoinServer::Answers,
            "A server answers at this address. Its key is checked when you join.",
        ),
        (
            JoinServer::Unreachable,
            "No party with this key answers at this address. \
             Ask the person who invited you for a new one.",
        ),
    ];
    for (server, words) in answers {
        assert_eq!(line(leads(true), server), [LEADS, KEY, words]);
    }
    assert_eq!(
        line(leads(true), found()),
        [
            LEADS,
            KEY,
            "Night Shift",
            "12 online \u{b7} new people need a join code"
        ]
    );
}

#[test]
fn every_line_has_the_colour_of_what_it_says() {
    let mut phone = Phone::new(join(JoinHolds::Unfinished, JoinServer::Unknown));
    let look = tokens(&phone);
    assert_eq!(ink(&mut phone, "phone-join-unfinished"), [look.text_muted]);

    let reason = "This code has a typing mistake.".to_owned();
    let invalid = JoinHolds::Invalid { reason };
    let mut phone = Phone::new(join(invalid, JoinServer::Unknown));
    assert_eq!(ink(&mut phone, "phone-join-invalid"), [look.danger_label]);

    for (server, color) in [
        (JoinServer::Looking, look.idle),
        (JoinServer::Answers, look.idle),
        (JoinServer::Unreachable, look.do_not_disturb),
    ] {
        let mut phone = Phone::new(join_whole(server.clone()));
        let dots = common::looks::fills(&mut phone, "phone-join-known", (8.0, 8.0));
        assert_eq!(dots, [color], "{server:?}");
    }
    let mut phone = Phone::new(join_whole(found()));
    let (_, _, _, height) = phone.bounds("phone-join-found");
    assert!(height >= 48.0);
    assert!(common::looks::is_surface(
        &mut phone,
        "phone-join-found",
        look.card,
        12.0
    ));
}

#[test]
fn a_refusal_stands_in_place_of_all_the_rest_and_the_fields_keep_their_text() {
    let mut phone = Phone::new(entrance::home());
    phone.press("phone-join");
    let model = phone.window.model.clone();
    model
        .join_code_dialog_signal()
        .set(REFUSED_JOIN_CODE.to_owned());
    model.join_name_signal().set("Night Owl".to_owned());
    phone.change(|state| {
        let dialog = state.join.as_mut().expect("the page");
        (dialog.holds, dialog.server) = (leads(true), found());
    });
    phone.press("phone-join-accept");
    assert_eq!(
        known(&phone),
        ["This code was already used or has expired."]
    );
    let look = tokens(&phone);
    assert!(has_icon(
        &mut phone,
        "phone-join-known",
        Icon::Warning,
        look.danger_label
    ));
    let dialog = model.join_dialog().expect("the page stays");
    assert_eq!(
        (dialog.code.as_str(), dialog.name.as_str()),
        (REFUSED_JOIN_CODE, "Night Owl")
    );
    assert!(can_join(&mut phone), "it can be tried again");
}

// --- "Join" ---

#[test]
fn join_is_deaf_until_the_code_is_whole() {
    for holds in [
        JoinHolds::Nothing,
        JoinHolds::Unfinished,
        JoinHolds::Invalid {
            reason: "Wrong.".to_owned(),
        },
    ] {
        let mut phone = Phone::new(join(holds.clone(), JoinServer::Unknown));
        assert!(!can_join(&mut phone), "{holds:?}");
        phone.press("phone-join-accept");
        assert_eq!(phone.sent(), [], "{holds:?}");
        // Neither does Return on the name.
        phone.press("phone-join-name");
        phone.window.key("Enter");
        assert_eq!(phone.sent(), [], "{holds:?}");
    }
    let mut phone = Phone::new(join_whole(JoinServer::Answers));
    assert!(can_join(&mut phone));
    phone.press("phone-join-accept");
    assert_eq!(phone.sent()[0], Command::ContinueJoin);
}

#[test]
fn return_goes_on_to_the_name_and_from_there_joins() {
    let mut phone = Phone::new(join_whole(JoinServer::Answers));
    phone.press("phone-join-code");
    phone.window.key("Enter");
    phone.settle();
    assert_eq!(phone.window.focused().as_deref(), Some("phone-join-name"));
    assert_eq!(phone.sent(), [], "nothing is joined from the code");
    phone.window.key("Enter");
    assert_eq!(phone.sent()[0], Command::ContinueJoin);
}

#[test]
fn while_it_joins_the_fields_and_the_button_are_deaf_and_say_so() {
    let mut phone = Phone::new(join_whole(JoinServer::Answers));
    phone.slow_core();
    phone.window.click("phone-join-accept");
    phone.window.click("phone-join-accept");
    phone.begin(|state| state.join.as_mut().expect("the page").server = JoinServer::Joining);
    phone.settle();
    assert_eq!(
        texts(&phone, "phone-join-accept"),
        ["Looking for the party\u{2026}"]
    );
    assert!(!can_join(&mut phone));
    assert!(phone.window.has_class("phone-join-fields", "dim"));
    phone.sent();
    phone.press("phone-join-accept");
    phone.press("phone-join-name");
    assert_ne!(phone.window.focused().as_deref(), Some("phone-join-name"));
    assert_eq!(phone.sent(), []);

    // A look at the party alone holds nobody up.
    phone.change(|state| state.join.as_mut().expect("the page").server = JoinServer::Looking);
    assert!(can_join(&mut phone));
    assert!(!phone.window.has_class("phone-join-fields", "dim"));

    // And back gives it up.
    phone.change(|state| state.join.as_mut().expect("the page").server = JoinServer::Joining);
    phone.sent();
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelJoin]);
}

// --- The keyboard ---

#[test]
fn the_keyboard_comes_for_who_opened_it_and_not_for_a_link() {
    let mut phone = Phone::new(entrance::home());
    phone.press("phone-join");
    assert_eq!(phone.window.focused().as_deref(), Some("phone-join-code"));
    phone.back();

    // A link: the page opens by itself, first empty and then with the code.
    phone.window.model.dispatch(Command::JoinWithCode);
    phone.settle();
    assert_eq!(phone.window.focused(), None);
    phone.change(|state| {
        let dialog = state.join.as_mut().expect("the page");
        FIXTURE_JOIN_CODE.clone_into(&mut dialog.code);
        (dialog.holds, dialog.server) = (leads(true), JoinServer::NotAsked);
    });
    assert_eq!(phone.window.focused(), None);
    assert!(can_join(&mut phone));
}

#[test]
fn a_second_link_takes_the_place_of_the_first() {
    let mut phone = Phone::new(join_whole(JoinServer::Answers));
    let other = format!("{FIXTURE_JOIN_CODE}X");
    phone.change(|state| {
        let dialog = state.join.as_mut().expect("the page");
        dialog.code = other.clone().into();
        dialog.error = None;
        (dialog.holds, dialog.server) = (leads(true), JoinServer::NotAsked);
    });
    let shown = phone.window.model.join_dialog().expect("the page");
    assert_eq!(shown.code, other);
    assert_eq!(known(&phone)[2], "Nothing was sent to this party yet.");
    phone.back();
    assert!(
        !phone.exists("phone-join-page"),
        "there is one page to leave"
    );
}

#[test]
fn a_page_that_comes_over_a_field_sends_its_keyboard_away() {
    let mut phone = Phone::new(entrance::on_party());
    phone.press("phone-tab-chat");
    phone.press(&format!("phone-chat-{}", CHANNEL_GENERAL.0));
    phone.press("phone-composer-input");
    phone.safe_area(KEYBOARD);
    phone.change(|state| state.trust = Some(entrance::first_contact(false)));
    assert_eq!(phone.window.focused(), None);
}

#[test]
fn the_field_of_the_code_corrects_nothing_and_fills_nothing_in() {
    let mut phone = Phone::new(join_whole(JoinServer::Answers));
    assert_eq!(
        entrance::traits(&mut phone, "phone-join-code"),
        (KeyboardKind::Url, ContentKind::None, ReturnKey::Next)
    );
    let (letters, _, on) = entrance::traits(&mut phone, "phone-join-name");
    assert_eq!((letters, on), (KeyboardKind::Text, ReturnKey::Go));
}

/// The party is lost while a code is asked about: the page stays.
#[test]
fn a_lost_connection_leaves_the_page_as_it_is() {
    let mut phone = Phone::new(entrance::on_party());
    phone.window.model.dispatch(Command::JoinWithCode);
    phone.settle();
    common::room::lose(&mut phone);
    assert!(phone.exists("phone-join-page") && !phone.exists("phone-connection-lost"));
    phone.back();
    assert!(phone.exists("phone-connection-lost"));
}

#[test]
fn the_question_about_a_new_key_lies_over_the_code_it_is_about() {
    let mut state = join_whole(JoinServer::Unknown);
    state.trust = Some(new_key_in_code());
    let mut phone = Phone::new(state);
    assert_eq!(phone.window.text("phone-key-shown"), HASH);
    assert!(!phone.exists("phone-join-page"));
    phone.press("phone-stay-out");
    assert!(phone.exists("phone-join-page"), "with its code");
    assert_eq!(
        phone.window.model.join_dialog().expect("the page").code,
        FIXTURE_JOIN_CODE
    );
}

/// The dots are drawn beside the first line of what they belong to.
#[test]
fn a_long_answer_wraps_beside_its_dot() {
    let mut phone = Phone::sized(
        join_whole(JoinServer::Unreachable),
        (360, 640),
        common::looks::safe_area((360, 640)),
    );
    let (x, y, _, height) = phone.bounds("phone-join-server");
    assert!(height > 30.0, "it takes two lines");
    let dot = phone
        .window
        .tree
        .painted_quads()
        .into_iter()
        .find(|quad| {
            (quad.width, quad.height) == (8.0, 8.0)
                && matches!(quad.content, QuadContent::Rect { .. })
                && quad.x < x
        })
        .expect("a dot");
    assert!(dot.y > y && dot.y + 8.0 < y + height / 2.0);
}

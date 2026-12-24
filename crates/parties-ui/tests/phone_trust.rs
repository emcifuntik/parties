//! The key of a party on the phone: the one that is seen for the first time,
//! and the one that changed. A changed key is trusted in one case only, where
//! a join code names it.

mod common;

use common::{
    audit,
    entrance::{
        HASH, OTHER_WORDS, WORDS, asks, first_contact, join_whole, key_changed, new_key_in_code,
    },
    looks::{SIZES, cut, has_icon, ids, ink, is_surface, painted_in, safe_area, texts},
    phone::Phone,
};
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{JoinServer, TrustDialog, TrustKind},
    theme::Tokens,
};

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// Everything that can be pressed, by its name.
fn pressed(phone: &Phone) -> Vec<String> {
    let nodes = audit::nodes(&phone.window.tree);
    let mut found: Vec<String> = nodes
        .iter()
        .filter(|node| matches!(node.tag.as_str(), "Button" | "TooltipHost"))
        .filter_map(|node| node.id.clone())
        .collect();
    found.sort();
    found
}

/// Whether the button `id` is the one of the accent.
fn is_accent(phone: &mut Phone, id: &str) -> bool {
    let send = tokens(phone).send;
    is_surface(phone, id, send, 12.0)
}

// --- Check the key ---

#[test]
fn a_party_that_is_met_for_the_first_time_shows_its_key_whole() {
    let mut phone = Phone::new(asks(first_contact(true)));
    assert_eq!(
        phone.window.text("phone-whole-title"),
        "Check the key of Night Shift"
    );
    assert_eq!(phone.window.text("phone-party-key"), WORDS);
    assert!(phone.exists("phone-matches-link"));
    let online = tokens(&phone).online;
    assert!(has_icon(
        &mut phone,
        "phone-matches-link",
        Icon::CheckCircle,
        online
    ));
    assert!(is_accent(&mut phone, "phone-trust-join"));
    assert_eq!(
        pressed(&phone),
        ["phone-trust-cancel", "phone-trust-join", "phone-whole-back"]
    );

    // Where no link named it nothing says that it does.
    let mut phone = Phone::new(asks(first_contact(false)));
    assert!(!phone.exists("phone-matches-link"));
}

#[test]
fn no_key_is_ever_cut() {
    for size in SIZES {
        for (trust, keys) in [
            (first_contact(true), [("phone-party-key", WORDS)].as_slice()),
            (
                key_changed(),
                &[("phone-key-known", WORDS), ("phone-key-shown", OTHER_WORDS)],
            ),
            (
                new_key_in_code(),
                &[("phone-key-known", WORDS), ("phone-key-shown", HASH)],
            ),
        ] {
            let mut phone = Phone::sized(asks(trust), size, safe_area(size));
            phone.wider_texts();
            assert_eq!(cut(&phone), Vec::<String>::new(), "at {size:?}");
            for (id, key) in keys {
                assert_eq!(phone.window.text(id), *key);
                // Every line of it ends inside its box.
                let (x, _, width, _) = phone.bounds(id);
                for quad in painted_in(&mut phone, id) {
                    if matches!(quad.content, QuadContent::Text { .. }) {
                        assert!(
                            quad.x >= x - 0.5 && quad.x + quad.width <= x + width + 0.5,
                            "{key} at {size:?}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn return_answers_nothing_and_back_is_a_no() {
    let mut phone = Phone::new(asks(first_contact(false)));
    phone.window.key("Enter");
    phone.window.key(" ");
    phone.settle();
    assert_eq!(phone.sent(), []);
    assert_eq!(phone.window.focused(), None, "no button waits for it");

    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelTrust]);
    assert!(phone.exists("phone-parties"));

    let mut phone = Phone::new(asks(first_contact(false)));
    phone.press("phone-trust-cancel");
    assert_eq!(phone.sent(), [Command::CancelTrust]);
    let mut phone = Phone::new(asks(first_contact(false)));
    phone.press("phone-trust-join");
    assert_eq!(phone.sent()[0], Command::TrustParty(WORDS.to_owned()));
}

/// The page comes when an answer does: the second tap of two, meant for what
/// was there, trusts nobody.
#[test]
fn a_tap_that_was_already_on_its_way_trusts_no_key() {
    for (trust, button, key) in [
        (first_contact(false), "phone-trust-join", WORDS),
        (new_key_in_code(), "phone-trust-new-key", HASH),
    ] {
        let mut phone = Phone::new(join_whole(JoinServer::Answers));
        phone.begin(|state| state.trust = Some(trust));
        phone.window.click(button);
        // The page itself hears a finger by then, and its key has not been
        // there for the 600 ms.
        for later in [300, 200] {
            phone.advance(later);
            phone.window.click(button);
            assert_eq!(phone.sent(), [], "{button}");
        }
        phone.advance(150);
        phone.window.click(button);
        assert_eq!(
            phone.sent()[0],
            Command::TrustParty(key.to_owned()),
            "{button}"
        );
    }
}

/// The core has another question already, and the window has not drawn it: the
/// press names the key that was read, and the core trusts no other.
#[test]
fn a_press_on_a_page_that_is_out_of_date_trusts_nothing() {
    let mut phone = Phone::new(asks(first_contact(false)));
    phone.advance(700);
    phone.slow_core();
    phone.window.click("phone-trust-join");
    let mut next = first_contact(false);
    if let TrustKind::FirstContact { fingerprint, .. } = &mut next.kind {
        OTHER_WORDS.clone_into(fingerprint);
    }
    phone.begin(|state| state.trust = Some(next.clone()));
    phone.answer();
    assert_eq!(phone.window.model.snapshot().trust, Some(next));
}

/// And so it is for a key that takes the place of the one that was read.
#[test]
fn another_key_in_the_same_place_is_looked_at_anew() {
    let mut phone = Phone::new(asks(first_contact(false)));
    phone.begin(|state| {
        let Some(TrustDialog {
            kind: TrustKind::FirstContact { fingerprint, .. },
            ..
        }) = &mut state.trust
        else {
            panic!("the first contact");
        };
        *fingerprint = OTHER_WORDS.to_owned();
    });
    phone.window.click("phone-trust-join");
    assert_eq!(phone.sent(), []);
}

/// A keyboard has the button under it already, and no finger has to find it.
#[test]
fn a_keyboard_agrees_to_no_key_either_that_nobody_saw() {
    let mut other = first_contact(false);
    other.kind = TrustKind::FirstContact {
        fingerprint: OTHER_WORDS.to_owned(),
        matches_link: false,
        remember: true,
    };
    let mut phone = Phone::new(asks(first_contact(false)));
    phone.slow_core();
    for _ in 0..10 {
        if phone.window.focused().as_deref() == Some("phone-trust-join") {
            break;
        }
        phone.window.key("Tab");
    }
    assert_eq!(phone.window.focused().as_deref(), Some("phone-trust-join"));
    phone.begin(|state| state.trust = Some(other));
    assert_eq!(phone.window.focused().as_deref(), Some("phone-trust-join"));
    for later in [0, 500] {
        phone.advance(later);
        phone.window.key("Enter");
        assert_eq!(phone.sent(), [], "after {later} ms");
    }
    phone.advance(150);
    phone.window.key("Enter");
    assert_eq!(phone.sent(), [Command::TrustParty(OTHER_WORDS.to_owned())]);
}

// --- The key changed ---

#[test]
fn a_party_with_another_key_shows_both_and_can_only_be_left_alone() {
    let mut phone = Phone::new(asks(key_changed()));
    assert_eq!(
        phone.window.text("phone-whole-title"),
        "Night Shift has another key"
    );
    assert_eq!(
        texts(&phone, "phone-whole-panel"),
        [
            "The key you trusted",
            WORDS,
            "Trusted since 14 Mar 2026",
            "The key it shows now",
            OTHER_WORDS,
            "If the key is meant to be new, the owner can give you a new join code. \
             It brings you back.",
        ]
    );
    let look = tokens(&phone);
    assert_eq!(ink(&mut phone, "phone-key-known"), [look.text]);
    assert_eq!(ink(&mut phone, "phone-key-shown"), [look.danger_label]);
    assert!(is_accent(&mut phone, "phone-stay-out"));
    let border = look.control_danger.border;
    let is_warned = phone.window.tree.painted_quads().iter().any(|quad| {
        let line = quad.border.as_ref().and_then(|border| border.top.as_ref());
        line.is_some_and(|line| line.color == border)
    });
    assert!(is_warned, "the panel is in the border of danger");

    // A key kept since nobody knows when says nothing about it.
    let mut unknown = key_changed();
    let TrustKind::KeyChanged { trusted_since, .. } = &mut unknown.kind else {
        panic!("a changed key");
    };
    trusted_since.clear();
    let mut phone = Phone::new(asks(unknown));
    assert!(!phone.exists("phone-key-since"));
}

/// The one thing that must not happen here: whatever is pressed or typed on
/// this page, the key the server shows is not trusted.
#[test]
fn a_key_that_changed_can_by_no_way_be_trusted() {
    const KEYS: [&str; 6] = ["Enter", " ", "Tab", "ArrowDown", "y", "Escape"];
    for over_join in [false, true] {
        let state = || {
            let mut state = asks(key_changed());
            if over_join {
                state.join = join_whole(JoinServer::Answers).join;
            }
            state
        };
        let buttons = pressed(&Phone::new(state()));
        assert_eq!(buttons, ["phone-stay-out", "phone-whole-back"]);
        for size in SIZES {
            for button in &buttons {
                let mut phone = Phone::sized(state(), size, safe_area(size));
                phone.press(button);
                assert_eq!(phone.sent(), [Command::CancelTrust], "{button}");
            }
            // A finger anywhere, no further from the next than the smallest
            // button is wide, and one that rests.
            let mut phone = Phone::sized(state(), size, safe_area(size));
            phone.slow_core();
            for x in (4..size.0).step_by(40) {
                for y in (4..size.1).step_by(40) {
                    phone.touch((x as f32, y as f32));
                }
            }
            phone.long_press("phone-key-shown");
            assert!(
                phone
                    .sent()
                    .iter()
                    .all(|command| *command == Command::CancelTrust)
            );
        }
        // Every key, from every stop of Tab.
        for stops in 0..4 {
            for key in KEYS {
                let mut phone = Phone::new(state());
                for _ in 0..stops {
                    phone.window.key("Tab");
                }
                phone.window.key(key);
                phone.settle();
                let sent = phone.sent();
                assert!(
                    sent.iter().all(|command| *command == Command::CancelTrust),
                    "{key} after {stops}: {sent:?}"
                );
            }
        }
        let mut phone = Phone::new(state());
        assert!(phone.back());
        assert_eq!(phone.sent(), [Command::CancelTrust]);
    }
}

#[test]
fn a_new_key_from_a_join_code_is_trusted_by_its_own_button_alone() {
    let state = || {
        let mut state = asks(new_key_in_code());
        state.join = join_whole(JoinServer::Unknown).join;
        state
    };
    let mut phone = Phone::new(state());
    assert_eq!(
        phone.window.text("phone-whole-title"),
        "Trust a new key for Night Shift?"
    );
    assert_eq!(
        texts(&phone, "phone-whole-panel")[..4],
        ["Trusted key", WORDS, "In the join code", HASH]
    );
    assert_eq!(
        pressed(&phone),
        ["phone-stay-out", "phone-trust-new-key", "phone-whole-back"]
    );
    let danger = tokens(&phone).control_danger;
    assert!(is_accent(&mut phone, "phone-stay-out"), "the safe way");
    assert!(is_surface(&mut phone, "phone-trust-new-key", danger, 12.0));

    phone.window.key("Enter");
    assert_eq!(phone.sent(), [], "it is no default");
    phone.press("phone-trust-new-key");
    assert_eq!(phone.sent()[0], Command::TrustParty(HASH.to_owned()));
    for button in ["phone-stay-out", "phone-whole-back"] {
        let mut phone = Phone::new(state());
        phone.press(button);
        assert_eq!(phone.sent(), [Command::CancelTrust]);
        assert!(phone.exists("phone-join-page"));
    }
}

/// The page is one for both kinds. When one takes the place of the other the
/// button goes with its reason.
#[test]
fn the_button_that_trusts_goes_with_the_code_that_named_the_key() {
    let mut phone = Phone::new(asks(new_key_in_code()));
    assert!(phone.exists("phone-trust-new-key"));
    phone.begin(|state| state.trust = Some(key_changed()));
    assert!(!phone.exists("phone-trust-new-key"));
    assert_eq!(ids(&phone, "phone-trust"), Vec::<String>::new());
}

//! The tab "You" and what of its pages is no more than a few rows: who the
//! user is, whether they are there, and the way to the pages.

mod common;

use common::{
    looks::{SIZES, cut, fills, has_icon, ids, ink, is_surface, look, painted_in, restless, texts},
    own::{PAGES, go_to, me, other_keys, page, page_at, you, you_at},
    phone::{KEYBOARD, Phone},
};
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{self, Pictures},
    model::{AppSwitch, Picture, Presence, SettingsPage, ShellState, View},
    theme::{LightId, Tokens, tokens::RADIUS_CONTROL},
    view_model::Abilities,
};

const LONG: &str = "Donaudampfschifffahrtsgesellschaft der Kapit\u{e4}ne zur See e. V.";
const SEGMENTS: [&str; 3] = [
    "phone-presence-online",
    "phone-presence-idle",
    "phone-presence-do-not-disturb",
];

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// What the row of `page` says after its name.
fn value(phone: &mut Phone, page: &str) -> Option<String> {
    let id = format!("phone-you-{page}-value");
    phone.exists(&id).then(|| phone.window.text(&id))
}

/// The rows, from the top down.
fn rows(phone: &Phone) -> Vec<String> {
    let mut rows = ids(phone, "phone-you-");
    rows.retain(|id| PAGES.iter().any(|page| *id == format!("phone-you-{page}")));
    rows
}

// --- The tab ---

#[test]
fn the_head_is_the_way_to_the_name_and_shows_no_state_of_its_own() {
    let mut phone = you(me());
    assert_eq!(phone.title(), "You");
    assert_eq!(phone.window.text("phone-you-name-text"), "tuxick");
    let words = texts(&phone, "phone-you-name");
    assert!(words.contains(&"Name and picture".to_owned()), "{words:?}");
    // The whole of it is one target, also at its edge.
    let (x, y, _, height) = phone.bounds("phone-you-name");
    assert!(height >= 64.0);
    phone.tap((x + 4.0, y + height - 4.0));
    assert_eq!(phone.title(), "Name and picture");
    // The page of the settings is the one the tab is told as.
    assert_eq!(phone.sent(), []);
}

#[test]
fn one_of_three_segments_is_chosen_and_acts_at_once() {
    for size in SIZES {
        let mut phone = you_at(me(), size);
        let tokens = tokens(&phone);
        let places = SEGMENTS.map(|id| phone.bounds(id));
        let [first, ..] = places;
        for place in places {
            assert_eq!(place.1, first.1, "{size:?}");
            assert!((place.2 - first.2).abs() < 0.01, "{places:?} at {size:?}");
            assert_eq!(place.3, if size.0 == 360 { 52.0 } else { 44.0 }, "{size:?}");
        }
        for id in SEGMENTS {
            // Whole words: two lines and no ellipsis.
            let quads = painted_in(&mut phone, id).into_iter();
            let shown: Vec<String> = quads
                .filter_map(|quad| match quad.content {
                    QuadContent::Text { text, .. } => Some(text.to_string()),
                    _ => None,
                })
                .collect();
            assert!(
                !shown.iter().any(|text| text.contains('\u{2026}')),
                "{shown:?}"
            );
        }
        let looks = |phone: &mut Phone, chosen: &str| {
            for id in SEGMENTS {
                let surface = if id == chosen {
                    tokens.control_lit
                } else {
                    tokens.control
                };
                assert!(is_surface(phone, id, surface, RADIUS_CONTROL), "{id}");
                let color = if id == chosen {
                    tokens.text
                } else {
                    tokens.text_secondary
                };
                assert!(ink(phone, id).iter().all(|ink| *ink == color), "{id}");
            }
        };
        looks(&mut phone, SEGMENTS[0]);
        assert_eq!(fills(&mut phone, SEGMENTS[0], (8.0, 8.0)), [tokens.online]);
        assert_eq!(fills(&mut phone, SEGMENTS[1], (8.0, 8.0)), [tokens.idle]);
        let sign = Icon::DoNotDisturb;
        assert!(has_icon(
            &mut phone,
            SEGMENTS[2],
            sign,
            tokens.do_not_disturb
        ));
        for (id, presence) in [
            (SEGMENTS[2], Presence::DoNotDisturb),
            (SEGMENTS[1], Presence::Idle),
            (SEGMENTS[0], Presence::Online),
        ] {
            phone.press(id);
            assert_eq!(phone.sent(), [Command::SetPresence(presence)]);
            looks(&mut phone, id);
        }
    }
}

#[test]
fn the_rows_say_what_there_is_and_lead_there() {
    let mut state = me();
    "214 MB".clone_into(&mut state.storage.pictures_kept);
    state.storage.keeps_pictures = true;
    let mut phone = you(state);
    assert_eq!(rows(&phone), PAGES.map(|page| format!("phone-you-{page}")));
    assert_eq!(value(&mut phone, "voice"), None);
    assert_eq!(value(&mut phone, "keys").as_deref(), Some("1 key"));
    // A new client has the sounds of the desktop on, which a phone does not play.
    assert!(phone.window.model.app().is_on(AppSwitch::SoundMentions));
    assert_eq!(value(&mut phone, "notifications").as_deref(), Some("Off"));
    let light = phone.window.model.light().label();
    assert_eq!(value(&mut phone, "appearance").as_deref(), Some(light));
    assert_eq!(value(&mut phone, "storage").as_deref(), Some("214 MB"));
    assert_eq!(value(&mut phone, "about"), None);

    phone.change(|state| {
        state.keys.keys = other_keys();
        state.app.switches = vec![AppSwitch::NoticeStreams];
        state.storage.keeps_pictures = false;
    });
    assert_eq!(value(&mut phone, "keys").as_deref(), Some("3 keys"));
    assert_eq!(value(&mut phone, "notifications").as_deref(), Some("On"));
    assert_eq!(value(&mut phone, "storage"), None);
    for (switch, says) in [
        (AppSwitch::NoticeRoom, "On"),
        (AppSwitch::NoticeMentions, "Mentions"),
        // It is on no page of the phone.
        (AppSwitch::NoticeOwnStream, "Off"),
    ] {
        phone.change(|state| state.app.switches = vec![switch]);
        assert_eq!(value(&mut phone, "notifications").as_deref(), Some(says));
    }

    for (page, title, told) in [
        (
            "voice",
            "Voice and audio",
            Some(SettingsPage::VoiceAndAudio),
        ),
        ("keys", "Keys", Some(SettingsPage::Keys)),
        (
            "notifications",
            "Notifications",
            Some(SettingsPage::AppAndNotifications),
        ),
        ("appearance", "Appearance", Some(SettingsPage::Appearance)),
        ("storage", "Storage", Some(SettingsPage::Storage)),
        // What this page shows is the application's, and asks for nothing.
        ("about", "About", None),
    ] {
        phone.sent();
        // The whole row is the target: its end is.
        let (x, y, width, height) = phone.bounds(&format!("phone-you-{page}"));
        phone.tap((x + width - 4.0, y + height / 2.0));
        assert_eq!(phone.title(), title);
        let shows = told.map(Command::ShowSettingsPage);
        assert_eq!(phone.sent(), Vec::from_iter(shows));
        assert!(phone.back());
        assert_eq!(phone.title(), "You");
        let back = told.map(|_| Command::ShowSettingsPage(SettingsPage::Profile));
        assert_eq!(phone.sent(), Vec::from_iter(back));
    }
}

#[test]
fn a_value_gives_way_before_the_name_does() {
    let mut state = me();
    LONG.clone_into(&mut state.storage.pictures_kept);
    state.storage.keeps_pictures = true;
    let phone = you(state);
    assert_eq!(cut(&phone), [LONG]);
}

#[test]
fn where_nothing_can_notify_nothing_is_asked_of_it() {
    let mut phone = you(me());
    phone.window.model.set_abilities(Abilities {
        notifies: false,
        ..Abilities::ALL
    });
    phone.press("phone-tab-parties");
    phone.press("phone-tab-you");
    phone.settle();
    assert!(!phone.exists("phone-you-notifications"));
    assert_eq!(rows(&phone).len(), PAGES.len() - 1);
}

// --- Notifications ---

#[test]
fn each_switch_of_the_notices_is_its_whole_row() {
    let mut phone = page(me(), "notifications");
    let tokens = tokens(&phone);
    phone.sent();
    assert!(!phone.exists("phone-not-disturbed"));
    // None of a sound: a phone plays none of them. Nor of the own stream.
    let switches = [
        "phone-notice-mentions",
        "phone-notice-room",
        "phone-notice-streams",
    ];
    assert_eq!(ids(&phone, "phone-notice-"), switches);
    assert_eq!(ids(&phone, "phone-sound"), [] as [String; 0]);
    assert_eq!(texts(&phone, "phone-notify-hint").len(), 1);
    for (which, name) in [
        (AppSwitch::NoticeMentions, "Mentions"),
        (AppSwitch::NoticeRoom, "Someone joins your room"),
        (AppSwitch::NoticeStreams, "A stream started"),
    ] {
        let id = format!("phone-{}", which.slug());
        assert_eq!(texts(&phone, &id), [name]);
        assert!(!phone.window.model.app().is_on(which), "{name} at first");
        for on in [true, false] {
            // Its name is pressed, and the switch is what shows it.
            let (x, y, _, height) = phone.bounds(&id);
            phone.tap((x + 20.0, y + height / 2.0));
            assert_eq!(phone.sent(), [Command::SetAppSwitch(which, on)]);
            let track = if on {
                tokens.accent
            } else {
                tokens.switch_track
            };
            assert_eq!(fills(&mut phone, &id, (52.0, 32.0)), [track], "{name}");
            assert_eq!(fills(&mut phone, &id, (24.0, 24.0)), [tokens.switch_knob]);
        }
    }

    phone.change(|state| state.app.do_not_disturb = true);
    let line = texts(&phone, "phone-not-disturbed");
    assert_eq!(line, ["Do not disturb is on: no notifications are shown."]);
    let over = phone.bounds("phone-not-disturbed").1;
    assert!(over < phone.bounds("phone-notices-of").1);
}

/// What is said about a control only a build with the tools of the toolkit
/// can read.
#[cfg(feature = "mcp")]
#[test]
fn a_screen_reader_says_that_a_switch_is_about_a_notification() {
    let mut phone = page(me(), "notifications");
    let row = phone
        .window
        .tree
        .get_element_by_id_mut("phone-notice-mentions");
    let said = row.and_then(|row| row.description("a11y_name"));
    assert_eq!(said.as_deref(), Some("Mentions, notification"));
}

// --- Appearance ---

#[test]
fn the_eight_lights_stand_in_two_rows_and_the_chosen_one_is_ringed() {
    for size in SIZES {
        let mut phone = page_at(me(), "appearance", size);
        phone.sent();
        let id = |light: LightId| format!("phone-light-{}", light.name().to_ascii_lowercase());
        let places = LightId::ALL.map(|light| phone.bounds(&id(light)));
        for (index, place) in places.iter().enumerate() {
            assert_eq!(place.1, places[index / 4 * 4].1, "{size:?}");
            assert_eq!(place.0, places[index % 4].0, "{size:?}");
        }
        let ringed = |phone: &mut Phone| -> Vec<LightId> {
            let accent = tokens(phone).accent;
            let mut is_ringed = |light: LightId| {
                let quads = painted_in(phone, &id(light)).into_iter();
                quads
                    .filter(|quad| (quad.width, quad.height) == (52.0, 52.0))
                    .filter_map(|quad| quad.border?.top)
                    .any(|line| line.color == accent)
            };
            let lights = LightId::ALL.into_iter();
            lights.filter(|light| is_ringed(*light)).collect()
        };
        let now = phone.window.model.light();
        assert_eq!(ringed(&mut phone), [now]);
        let other = LightId::ALL
            .into_iter()
            .find(|light| *light != now)
            .unwrap();
        assert_eq!(texts(&phone, &id(other)), [other.label()]);
        phone.press(&id(other));
        assert_eq!(phone.sent(), [Command::SetLight(other)]);
        assert_eq!(ringed(&mut phone), [other]);
    }
}

#[test]
fn the_switches_of_the_look_say_what_they_do() {
    let mut phone = page(me(), "appearance");
    phone.sent();
    let has_glass = phone.window.model.backdrop_blur();
    assert!(has_glass);
    phone.press("phone-reduce-transparency");
    phone.press("phone-reduce-transparency");
    let is_still = phone.window.model.reduce_motion();
    phone.press("phone-reduce-motion");
    let shows = phone.window.model.show_chat_images();
    phone.press("phone-chat-images");
    let sent = phone.sent();
    assert_eq!(
        sent,
        [
            Command::SetBackdropBlur(false),
            Command::SetBackdropBlur(true),
            Command::SetReduceMotion(!is_still),
            Command::SetShowChatImages(!shows),
        ]
    );
}

// --- Storage and About ---

#[test]
fn kept_pictures_are_let_go_of_once_there_are_any() {
    let mut state = me();
    "214 MB".clone_into(&mut state.storage.pictures_kept);
    state.storage.keeps_pictures = true;
    state.storage.can_clear = true;
    let mut phone = page(state, "storage");
    phone.sent();
    assert_eq!(texts(&phone, "phone-storage-kept"), ["In use", "214 MB"]);
    phone.press("phone-storage-clear");
    assert_eq!(phone.sent(), [Command::ClearPictureCache]);
    assert!(phone.window.has_class("phone-storage-clear", "dim"));
    phone.press("phone-storage-clear");
    assert_eq!(phone.sent(), []);
    phone.change(|state| state.storage.keeps_pictures = false);
    let says = texts(&phone, "phone-storage-kept");
    assert_eq!(says, ["Pictures are not kept on this phone."]);
}

#[test]
fn about_says_which_application_this_is() {
    let mut state = me();
    state.app.language = None;
    let mut phone = page(state, "about");
    let app = phone.window.model.app();
    assert_eq!(phone.window.text("phone-version-value"), app.version);
    assert_eq!(phone.window.text("phone-build-value"), app.build);
    assert!(!phone.exists("phone-language"));
    phone.change(|state| state.app.language = Some("English".to_owned()));
    assert_eq!(phone.window.text("phone-language-value"), "English");
}

// --- Name and picture ---

#[test]
fn the_name_is_saved_by_return_and_by_leaving_its_field() {
    let mut phone = page(me(), "name");
    phone.press("phone-display-name");
    phone.safe_area(KEYBOARD);
    phone.window.key("s");
    phone.sent();
    phone.window.key("Enter");
    phone.settle();
    assert_eq!(phone.sent(), [Command::CommitDisplayName]);
    assert_eq!(phone.window.focused(), None, "the keyboard goes");
    assert_eq!(phone.window.model.me().name, "tuxicks");
    phone.safe_area(common::phone::SAFE);

    phone.press("phone-display-name");
    phone.window.key("s");
    phone.press("phone-back");
    assert!(phone.sent().contains(&Command::CommitDisplayName));
    assert_eq!(phone.window.model.me().name, "tuxickss");
}

#[test]
fn a_picture_is_chosen_and_taken_away() {
    let state = || {
        let mut state = me();
        let picture = Picture::from_bytes(vec![1, 2, 3]);
        state.me.avatar.picture = Some(picture);
        state.profile.picture = Some("me.jpg, 412 KB".to_owned());
        state
    };
    let mut phone = page(state(), "name");
    phone.sent();
    phone.press("phone-change-picture");
    assert_eq!(phone.sent(), [Command::ChangePicture]);
    assert!(phone.exists("phone-picture"), "it is adjusted first");
    assert!(phone.exists("phone-picture-another"));
    assert!(phone.back());
    phone.sent();
    phone.press("phone-remove-picture");
    assert_eq!(phone.sent(), [Command::RemovePicture]);
    assert!(!phone.exists("phone-remove-picture"));

    // Where no file can be chosen, one can still be taken away.
    let mut phone = Phone::new(state());
    phone.window.model.set_abilities(Abilities {
        picks_files: false,
        ..Abilities::ALL
    });
    phone.press("phone-tab-you");
    go_to(&mut phone, "name");
    assert!(!phone.exists("phone-change-picture"));
    phone.press("phone-remove-picture");
    assert!(phone.sent().contains(&Command::RemovePicture));
}

// --- All of them ---

/// A state in which every page has all it can have.
fn full() -> ShellState {
    let mut state = me();
    state.keys.keys = other_keys();
    state.app.language = Some("English".to_owned());
    state.app.do_not_disturb = true;
    state.storage.keeps_pictures = true;
    state.storage.can_clear = true;
    state
}

fn long(state: &mut ShellState) {
    LONG.clone_into(&mut state.me.name);
    for key in &mut state.keys.keys {
        LONG.clone_into(&mut key.name);
        LONG.clone_into(&mut key.detail);
    }
    LONG.clone_into(&mut state.storage.pictures_kept);
    LONG.clone_into(&mut state.voice.input_device);
    state.voice.no_microphone = true;
}

#[test]
fn every_page_fits_every_window_and_rests() {
    for size in SIZES {
        let mut phone = you_at(full(), size);
        look(&mut phone, "you", false);
        for name in PAGES {
            go_to(&mut phone, name);
            look(&mut phone, name, false);
            assert_eq!(cut(&phone), [] as [String; 0], "{name} at {size:?}");
            assert_eq!(restless(&mut phone), 0, "{name}");
            phone.back();
        }
        phone.change(long);
        phone.wider_texts();
        look(&mut phone, "you with long names", true);
        for name in PAGES {
            go_to(&mut phone, name);
            look(&mut phone, &format!("{name} with long names"), true);
            phone.back();
        }
    }
}

#[test]
fn the_keyboard_reaches_everything() {
    let reached = |phone: &mut Phone| {
        let mut reached: Vec<String> = Vec::new();
        for arrow in ["ArrowRight", "ArrowDown"] {
            for key in ["Tab", arrow, arrow, arrow].into_iter().cycle().take(60) {
                phone.window.key(key);
                reached.extend(phone.window.focused());
            }
        }
        reached
    };
    let mut phone = you(full());
    let seen = reached(&mut phone);
    for id in rows(&phone).iter().map(String::as_str).chain(SEGMENTS) {
        assert!(seen.iter().any(|here| here == id), "{id} in {seen:?}");
    }
    for (name, targets) in [
        ("name", &["phone-change-picture", "phone-display-name"][..]),
        (
            "voice",
            &[
                "phone-sensitivity",
                "phone-output-volume",
                "phone-test-microphone",
            ],
        ),
        (
            "keys",
            &[
                "phone-key-3-remove",
                "phone-key-8-remove",
                "phone-show-phrase",
            ],
        ),
        (
            "notifications",
            &["phone-notice-mentions", "phone-notice-streams"],
        ),
        (
            "appearance",
            &[
                "phone-light-dusk",
                "phone-reduce-motion",
                "phone-chat-images",
            ],
        ),
        ("storage", &["phone-storage-clear"]),
    ] {
        let mut phone = page(full(), name);
        let seen = reached(&mut phone);
        for id in targets {
            assert!(seen.iter().any(|here| here == id), "{id} in {seen:?}");
        }
    }
}

#[test]
fn the_pages_are_there_without_a_party_and_while_one_is_lost() {
    let mut state = me();
    state.home.parties.clear();
    state.switcher.parties.clear();
    state.switcher.connected = None;
    let mut phone = you(state);
    for name in PAGES {
        go_to(&mut phone, name);
        phone.back();
        assert_eq!(phone.title(), "You");
    }
    let mut phone = Phone::new(fixtures::glass_shell(&Pictures::none()));
    phone.press("phone-tab-you");
    common::room::lose(&mut phone);
    for name in PAGES {
        go_to(&mut phone, name);
        assert!(!phone.window.has_class("phone-page", "dim"), "{name}");
        phone.back();
    }
    assert_eq!(phone.window.model.switcher().view, View::Settings);
}

/// "Voice and audio" stands where "Test microphone" does, or a switch where a
/// row was: the second tap of two starts and turns nothing.
#[test]
fn the_second_tap_on_a_row_does_nothing_on_the_page_it_led_to() {
    for moves in [false, true] {
        let mut phone = you(full());
        if moves {
            phone.with_motion();
        }
        for name in PAGES {
            let id = format!("phone-you-{name}");
            let (x, y, width, height) = phone.bounds(&id);
            for share in [0.1, 0.5, 0.95] {
                let at = (x + width * share, y + height / 2.0);
                phone.touch(at);
                phone.advance(200);
                phone.sent();
                phone.touch(at);
                phone.settle();
                assert_eq!(phone.sent(), [], "{name} at {share}");
                assert_ne!(phone.title(), "You");
                phone.back();
            }
        }
    }
}

//! The frame of the phone: where its parts stand in windows of several
//! sizes, the tabs with their pages, and the voice strip.

mod common;

use common::{
    all_close, audit, close,
    phone::{KEYBOARD, Phone, SAFE, SIZE},
};
use lurq::app::window::SafeAreaInsets;
use parties_ui::{
    Command,
    fixtures::{self, NIGHT_SHIFT, PARTY_OLD_GUILD, Pictures, ROOM_GENERAL},
    model::{CenterView, Confirm, Prompt, Reconnecting, RoomRef, ShellState, View},
};

/// The sizes a phone is looked at in, the last one turned sideways.
const SIZES: [(u32, u32); 4] = [(360, 640), SIZE, (430, 932), (844, 390)];

fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

fn no_room() -> ShellState {
    let mut state = party();
    state.me.room = None;
    state
}

fn no_safe_area() -> SafeAreaInsets {
    SafeAreaInsets::default()
}

/// The safe area of a window of `size`: turned sideways, the device covers
/// a side and not the top.
fn safe_area(size: (u32, u32)) -> SafeAreaInsets {
    if size.0 < size.1 {
        return SAFE;
    }
    SafeAreaInsets {
        top: 0.0,
        left: 47.0,
        right: 47.0,
        bottom: 21.0,
        keyboard: 0.0,
    }
}

// --- The frame ---

#[test]
fn the_window_has_the_parts_of_the_frame() {
    let mut phone = Phone::new(party());
    for id in [
        "phone-shell",
        "backdrop",
        "phone-pages",
        "phone-bottom",
        "phone-voice-strip",
        "phone-tabs",
        "phone-sheets",
        "phone-notices",
    ] {
        assert!(phone.exists(id), "{id} is not in the window");
    }
}

#[test]
fn the_first_run_takes_the_whole_window() {
    let mut phone = Phone::new(fixtures::glass_welcome(&Pictures::none()));
    assert!(all_close(
        &<[f32; 4]>::from(phone.bounds("phone-onboarding")),
        &[0.0, 0.0, 390.0, 844.0]
    ));
    assert!(!phone.exists("phone-tabs") && !phone.exists("phone-pages"));
}

#[test]
fn a_stream_on_the_whole_screen_takes_the_whole_window() {
    let mut phone = Phone::new(fixtures::glass_stream(&Pictures::none()));
    assert!(phone.exists("phone-tabs"), "it is watched on its page");
    phone
        .window
        .model
        .dispatch(Command::SetStreamFullscreen(true));
    phone.settle();
    assert!(all_close(
        &<[f32; 4]>::from(phone.bounds("phone-stream")),
        &[0.0, 0.0, 390.0, 844.0]
    ));
    assert!(!phone.exists("phone-tabs") && !phone.exists("phone-voice-strip"));
}

#[test]
fn the_bars_keep_clear_of_what_the_system_covers() {
    let mut phone = Phone::new(party());
    assert!(all_close(
        &<[f32; 4]>::from(phone.bounds("phone-tabs")),
        &[12.0, 844.0 - 30.0 - 60.0, 366.0, 60.0]
    ));
    assert!(all_close(
        &<[f32; 4]>::from(phone.bounds("phone-voice-strip")),
        &[12.0, 844.0 - 30.0 - 60.0 - 8.0 - 60.0, 366.0, 60.0]
    ));
    let (_, top, _, height) = phone.bounds("phone-head");
    assert!(close(top, 47.0) && close(height, 60.0));
    // The page ends where the bars begin.
    let (_, y, _, height) = phone.bounds("phone-content");
    assert!(close(y + height, phone.bounds("phone-bottom").1));

    phone.safe_area(no_safe_area());
    let (_, y, _, height) = phone.bounds("phone-tabs");
    assert!(close(844.0 - y - height, 12.0));
    assert!(close(phone.bounds("phone-head").1, 8.0));
}

#[test]
fn the_keyboard_takes_the_place_of_the_bars() {
    let mut phone = Phone::new(party());
    phone.safe_area(KEYBOARD);
    assert!(!phone.exists("phone-bottom") && !phone.exists("phone-tabs"));
    let (_, y, _, height) = phone.bounds("phone-content");
    assert!(close(y + height, 844.0 - 336.0 - 8.0));

    phone.safe_area(SAFE);
    assert!(phone.exists("phone-tabs"));
}

/// The parts a finger presses, besides the notices.
const TARGETS: [&str; 11] = [
    "phone-tab-parties",
    "phone-tab-room",
    "phone-tab-chat",
    "phone-tab-you",
    "phone-strip-room",
    "phone-strip-mic",
    "phone-strip-leave",
    "phone-back",
    "phone-open-members",
    "phone-question-accept",
    "phone-question-cancel",
];

/// Looks at the window as it is: every target is large enough, and nothing
/// is cut or out of the window. The targets that were there.
fn look(phone: &mut Phone, size: (u32, u32), what: &str) -> Vec<&'static str> {
    let window = &mut phone.window;
    let there: Vec<&str> = TARGETS.into_iter().filter(|id| window.exists(id)).collect();
    let nodes = audit::nodes(&window.tree);
    for node in &nodes {
        let Some(id) = node.id.as_deref() else {
            continue;
        };
        if TARGETS.contains(&id) || id.starts_with("phone-notice-") && !id.ends_with("-text") {
            assert!(
                node.width() >= 44.0 && node.height() >= 44.0,
                "{what} at {size:?}: {id} is {}x{}",
                node.width(),
                node.height()
            );
        }
    }
    let findings = audit::audit(&window.tree, false);
    assert!(
        findings.is_empty(),
        "{what} at {size:?}:\n{}",
        findings.join("\n")
    );
    there
}

#[test]
fn every_target_fits_a_finger_and_nothing_leaves_the_window() {
    for size in SIZES {
        let mut seen = Vec::new();
        let mut phone = Phone::sized(
            fixtures::glass_notices(&Pictures::none()),
            size,
            safe_area(size),
        );
        for tab in ["room", "parties", "chat", "you"] {
            phone.press(&format!("phone-tab-{tab}"));
            seen.extend(look(&mut phone, size, tab));
        }
        phone.change(|state| state.toasts.clear());
        phone
            .window
            .model
            .dispatch(Command::ShowView(View::Party(NIGHT_SHIFT)));
        phone.settle();
        seen.extend(look(&mut phone, size, "the party"));
        phone.press("phone-open-members");
        seen.extend(look(&mut phone, size, "the members"));
        phone.change(|state| state.prompt = Some(Prompt::Confirm(Confirm::leave("Night Shift"))));
        seen.extend(look(&mut phone, size, "a question"));
        let (_, title, ..) = phone.in_sheet("phone-question-title");
        let (_, cancel, _, height) = phone.in_sheet("phone-question-cancel");
        assert!(title > 0.0 && cancel + height < size.1 as f32, "{size:?}");
        for target in TARGETS {
            assert!(seen.contains(&target), "{target} was never looked at");
        }
    }
}

#[test]
fn a_low_window_has_the_strip_and_the_tabs_side_by_side() {
    let size = (844, 390);
    let mut phone = Phone::sized(party(), size, safe_area(size));
    let strip = phone.bounds("phone-voice-strip");
    let tabs = phone.bounds("phone-tabs");
    assert!(close(strip.1, tabs.1) && close(strip.3, 60.0) && close(tabs.3, 60.0));
    assert!(close(strip.0 + strip.2 + 8.0, tabs.0));
    assert!(close(strip.2, tabs.2));
    assert!(close(strip.0, 47.0 + 12.0));
    assert!(close(390.0 - tabs.1 - tabs.3, 17.0));
    assert!(close(phone.bounds("phone-head").3, 48.0));

    // Without a room the tabs have the row for themselves.
    let mut phone = Phone::sized(no_room(), size, safe_area(size));
    assert!(close(phone.bounds("phone-tabs").2, 844.0 - 2.0 * 59.0));
}

#[test]
fn a_wider_typeface_has_room() {
    // The narrowest window, with every text a tenth wider.
    let size = (360, 640);
    let mut phone = Phone::sized(party(), size, safe_area(size));
    phone.wider_texts();
    let whole = |phone: &mut Phone, what: &str| {
        look(phone, size, what);
        let nodes = audit::nodes(&phone.window.tree);
        let cut = audit::cut_short(&phone.window.tree, &nodes);
        let cut: Vec<_> = cut.iter().map(|index| &nodes[*index].text).collect();
        assert!(cut.is_empty(), "{what}: {cut:?} is cut");
    };
    for tab in ["parties", "room", "chat", "you"] {
        phone.press(&format!("phone-tab-{tab}"));
        whole(&mut phone, tab);
    }
    phone.change(|state| state.prompt = Some(Prompt::Confirm(Confirm::leave("Night Shift"))));
    whole(&mut phone, "a question");
}

// --- The voice strip ---

#[test]
fn the_strip_shows_while_the_user_is_in_a_room_and_not_in_the_room_itself() {
    let mut phone = Phone::new(no_room());
    assert!(!phone.exists("phone-voice-strip"));

    let mut phone = Phone::new(party());
    assert!(phone.exists("phone-voice-strip"));
    for tab in ["parties", "chat", "you"] {
        phone.press(&format!("phone-tab-{tab}"));
        assert!(phone.exists("phone-voice-strip"), "on the tab {tab}");
    }
    phone.press("phone-tab-room");
    assert!(!phone.exists("phone-voice-strip"));
    // The members are over the room, not in it.
    phone.press("phone-open-members");
    assert!(phone.exists("phone-voice-strip"));
}

#[test]
fn the_strip_stays_over_a_room_the_user_does_not_talk_in() {
    // The user talks in a room of another party than the one in front.
    let elsewhere = |state: &mut ShellState| {
        state.me.room = Some(RoomRef {
            party: Some("Old Guild".to_owned()),
            ..RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD)
        });
    };
    let mut phone = Phone::new(party());
    phone.change(elsewhere);
    phone.press("phone-tab-room");
    assert!(phone.exists("phone-room"));
    assert_eq!(phone.title(), "Room", "the page shows no room");
    phone.sent();
    phone.press("phone-strip-mic");
    phone.press("phone-strip-leave");
    assert_eq!(phone.sent(), [Command::ToggleMute, Command::LeaveRoom]);

    // Its words open the room itself, which has the controls.
    let mut phone = Phone::new(party());
    phone.change(elsewhere);
    phone.press("phone-tab-room");
    phone.press("phone-strip-room");
    phone.change(|state| {
        state.me.room = Some(RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD));
    });
    assert_eq!(phone.title(), "Lounge");
    assert!(!phone.exists("phone-voice-strip"));
}

#[test]
fn the_buttons_of_the_strip_mute_and_leave() {
    let mut phone = Phone::new(party());
    let muted = phone.window.model.me().muted;
    phone.press("phone-strip-mic");
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    assert_eq!(phone.window.model.me().muted, !muted);
    assert_eq!(phone.window.has_class("phone-strip-mic", "off"), !muted);

    phone.press("phone-strip-leave");
    assert_eq!(phone.sent(), [Command::LeaveRoom]);
    assert!(!phone.exists("phone-voice-strip"));
}

#[test]
fn a_moderator_holds_the_microphone_of_the_strip() {
    let mut phone = Phone::new(party());
    phone.change(|state| state.me.server_muted = true);
    phone.press("phone-strip-mic");
    assert_eq!(phone.sent(), []);
    assert!(phone.window.has_class("phone-strip-mic", "off"));
}

#[test]
fn the_strip_says_that_the_connection_is_lost_and_does_nothing_meanwhile() {
    let mut phone = Phone::new(party());
    assert_eq!(phone.window.text("phone-strip-name"), "tuxick");
    let place = phone.window.text("phone-strip-place");
    let lost = |party: &str| Reconnecting {
        party: party.to_owned(),
        attempt: 1,
        next_try: String::new(),
        rejoin: None,
    };
    phone.change(|state| state.reconnecting = Some(lost("Old Guild")));
    assert_eq!(phone.window.text("phone-strip-place"), place, "of another");

    phone.change(|state| state.reconnecting = Some(lost("Night Shift")));
    assert_eq!(
        phone.window.text("phone-strip-place"),
        "Connection lost, trying again"
    );
    phone.press("phone-strip-mic");
    phone.press("phone-strip-leave");
    assert_eq!(phone.sent(), []);

    // The words still open the room.
    phone.press("phone-strip-room");
    assert_eq!(phone.sent(), [Command::ShowRoom]);
}

#[test]
fn the_words_of_the_strip_open_the_room() {
    let mut phone = Phone::new(party());
    phone.press("phone-strip-room");
    assert_eq!(phone.sent(), [Command::ShowRoom]);
    assert!(phone.exists("phone-room") && phone.title() == "General");
    assert_eq!(phone.window.model.center(), CenterView::Room);
}

#[test]
fn the_words_of_the_strip_open_a_room_of_another_party() {
    let mut phone = Phone::new(party());
    phone.change(|state| {
        state.me.room = Some(RoomRef::here(ROOM_GENERAL, "Lounge", PARTY_OLD_GUILD));
    });
    phone.sent();
    phone.press("phone-strip-room");
    // The party comes to the front first: the room is one of its rooms.
    assert_eq!(
        phone.sent(),
        [
            Command::ShowView(View::Party(PARTY_OLD_GUILD)),
            Command::ShowRoom
        ]
    );
    assert!(phone.exists("phone-room"));
}

// --- The tabs ---

#[test]
fn a_tab_is_chosen_by_a_press() {
    let mut phone = Phone::new(party());
    for (tab, page, title) in [
        ("parties", "phone-parties", "Your parties"),
        ("room", "phone-room", "General"),
        ("chat", "phone-channels", "Chat"),
        ("you", "phone-you", "You"),
    ] {
        phone.press(&format!("phone-tab-{tab}"));
        if tab == "parties" && phone.exists("phone-party") {
            // The phone began on the page of the party.
            phone.press("phone-tab-parties");
        }
        assert!(phone.exists(page), "{page} is not in front");
        assert_eq!(phone.title(), title);
    }
}

#[test]
fn a_tab_keeps_its_pages_and_the_chosen_one_goes_to_its_root() {
    let mut phone = Phone::new(party());
    assert!(phone.exists("phone-party"));
    phone.press("phone-open-members");
    assert!(phone.exists("phone-members") && phone.title() == "Members");

    phone.press("phone-tab-you");
    assert!(phone.exists("phone-you") && !phone.exists("phone-members"));
    phone.press("phone-tab-parties");
    assert!(phone.exists("phone-members"), "the tab lost its pages");

    phone.press("phone-tab-parties");
    assert!(phone.exists("phone-parties") && !phone.exists("phone-members"));
}

#[test]
fn the_head_goes_back_to_the_page_under_it() {
    let mut phone = Phone::new(party());
    assert_eq!(phone.title(), "Night Shift");
    assert_eq!(phone.window.text("phone-line"), "12 of 64 online");
    phone.press("phone-open-members");
    phone.press("phone-back");
    assert!(phone.exists("phone-party") && !phone.exists("phone-members"));
    assert_eq!(phone.sent(), []);
    phone.press("phone-back");
    assert!(phone.exists("phone-parties") && !phone.exists("phone-back"));
    assert_eq!(phone.sent(), [Command::ShowView(View::Home)]);
}

#[test]
fn a_finger_from_the_edge_goes_back() {
    let mut phone = Phone::new(party());
    phone.press("phone-open-members");
    phone.swipe((2.0, 400.0), (320.0, 400.0));
    assert!(phone.exists("phone-party") && !phone.exists("phone-members"));
}

#[test]
fn the_chat_says_what_is_unread() {
    let mut phone = Phone::new(party());
    let mut count = |mentions: &[u32]| {
        let mentions = mentions.to_vec();
        phone.change(move |state| {
            for (index, channel) in state.text_channels.iter_mut().enumerate() {
                channel.unread = true;
                channel.mentions = mentions.get(index).copied().unwrap_or_default();
            }
        });
        let badge = phone.exists("phone-tab-chat-badge");
        assert_ne!(badge, phone.exists("phone-tab-chat-dot"));
        let mark = if badge { "badge" } else { "dot" };
        assert!(phone.is_whole(&format!("phone-tab-chat-{mark}")), "{mark}");
        let nodes = audit::nodes(&phone.window.tree);
        (0..nodes.len())
            .find(|index| {
                nodes[*index].text.is_some() && audit::is_in(&nodes, *index, "phone-tab-chat-badge")
            })
            .and_then(|index| nodes[index].text.clone())
    };
    assert_eq!(count(&[]), None);
    assert_eq!(count(&[2, 3]).as_deref(), Some("5"));
    assert_eq!(count(&[60, 39]).as_deref(), Some("99"));
    assert_eq!(count(&[60, 40]).as_deref(), Some("99+"));

    phone.change(|state| {
        for channel in &mut state.text_channels {
            (channel.unread, channel.mentions) = (false, 0);
        }
    });
    assert!(!phone.exists("phone-tab-chat-dot") && !phone.exists("phone-tab-chat-badge"));
}

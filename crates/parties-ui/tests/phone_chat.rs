//! The channels of the chat on the phone, the page of one, and what that
//! says where there is nothing to read or nobody may write.

mod common;

use common::{
    close,
    looks::{SIZES, has_icon, has_sign, ids, ink, is_surface, restless, safe_area, texts},
    phone::Phone,
    phone_chat::{enter, in_view, items, keyboard, kinds, message, messages, open, open_at},
    room::lose,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{
        self, CHANNEL_CLIPS, CHANNEL_GENERAL, CHANNEL_OFF_TOPIC, PARTY_OLD_GUILD, Pictures,
    },
    model::{ChannelId, MessageId, ShellState, TextChannel},
    theme::{Surface, Tokens, tokens::RADIUS_MENU},
};

fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

// --- The channels ---

#[test]
fn the_tab_begins_with_the_channels_of_the_party() {
    let mut phone = Phone::new(party());
    phone.press("phone-tab-chat");
    assert_eq!(texts(&phone, "phone-head"), ["Chat", "Night Shift"]);
    let channels = [CHANNEL_GENERAL, CHANNEL_OFF_TOPIC, CHANNEL_CLIPS];
    let rows = channels.map(|channel| format!("phone-chat-{}", channel.0));
    let mut found = ids(&phone, "phone-chat-");
    found.retain(|id| rows.contains(id));
    let listed = phone.window.model.text_channels();
    let expected: Vec<String> = listed
        .iter()
        .map(|channel| format!("phone-chat-{}", channel.id.0))
        .collect();
    assert_eq!(found, expected);
    assert_eq!(listed.len(), 3);
    for channel in &listed {
        let row = format!("phone-chat-{}", channel.id.0);
        assert_eq!(texts(&phone, &row)[0], channel.name);
        assert!(phone.bounds(&row).3 >= 44.0);
    }
    assert!(!phone.exists("phone-back"));
}

#[test]
fn a_channel_is_selected_and_its_page_opens_and_back_leads_to_the_list() {
    let mut phone = Phone::new(party());
    phone.press("phone-tab-chat");
    phone.sent();
    phone.press(&format!("phone-chat-{}", CHANNEL_GENERAL.0));
    assert_eq!(phone.sent(), [Command::SelectChannel(CHANNEL_GENERAL)]);
    assert_eq!(texts(&phone, "phone-head"), ["general", "Night Shift"]);
    assert_eq!(in_view(&mut phone), [100 + CHANNEL_GENERAL.0]);
    assert!(phone.back());
    assert_eq!(phone.title(), "Chat");

    // From the page of the party it is the same page of the same tab.
    phone.press("phone-tab-parties");
    phone.scroll((195.0, 400.0), 2000.0);
    phone.press(&format!("phone-channel-{}", CHANNEL_OFF_TOPIC.0));
    assert_eq!(phone.title(), "off-topic");
    phone.press("phone-back");
    assert_eq!(phone.title(), "Chat");
    phone.press("phone-tab-parties");
    assert_eq!(phone.title(), "Night Shift");
}

#[test]
fn five_hundred_channels_are_built_as_they_come_into_view() {
    let mut state = party();
    let first = state.text_channels[0].clone();
    state.text_channels = (1..=500)
        .map(|number| TextChannel {
            id: ChannelId(number),
            name: format!("channel-{number}"),
            ..first.clone()
        })
        .collect();
    let mut phone = Phone::new(state);
    phone.press("phone-tab-chat");
    let built = |phone: &Phone| {
        let mut rows = ids(phone, "phone-chat-");
        rows.retain(|id| id["phone-chat-".len()..].parse::<u64>().is_ok());
        rows
    };
    assert!(built(&phone).len() < 45, "{} rows", built(&phone).len());
    phone.scroll((195.0, 400.0), 50_000.0);
    let end = built(&phone);
    assert!(end.len() < 45 && end.contains(&"phone-chat-500".to_owned()));
    assert_eq!(restless(&mut phone), 0);
    phone.press("phone-chat-500");
    assert_eq!(phone.title(), "channel-500");
    // The list is where it was.
    phone.press("phone-back");
    assert!(phone.exists("phone-chat-500"));
}

#[test]
fn a_party_without_channels_says_so_and_no_party_too() {
    let mut phone = Phone::new(party());
    phone.press("phone-tab-chat");
    phone.change(|state| state.text_channels.clear());
    assert!(phone.exists("phone-no-channels"));
    assert!(!phone.exists("phone-channel-list"), "an empty panel");
    let muted = tokens(&phone).text_muted;
    assert_eq!(ink(&mut phone, "phone-no-channels"), [muted]);
    phone.change(|state| state.switcher.connected = None);
    phone.press("phone-tab-chat");
    assert!(phone.exists("phone-no-party"));
    assert!(!phone.exists("phone-no-channels"));
}

// --- The page of a channel ---

#[test]
fn the_members_are_a_page_over_the_channel() {
    let mut phone = open(kinds());
    phone.press("phone-open-members");
    assert_eq!(phone.title(), "Members");
    assert!(phone.back());
    assert_eq!(phone.title(), "clips-and-links");
}

#[test]
fn the_head_says_where_the_user_is_heard_while_they_write() {
    for size in SIZES {
        let mut phone = open_at(kinds(), size);
        let is_low = size.0 > size.1;
        assert_eq!(
            texts(&phone, "phone-head"),
            ["clips-and-links", "Night Shift"]
        );
        assert!(phone.exists("phone-bottom"));
        phone.safe_area(keyboard(size));
        assert!(!phone.exists("phone-bottom"), "the bars at {size:?}");
        assert!(!phone.exists("phone-tabs"));
        assert_eq!(phone.exists("phone-head"), !is_low, "{size:?}");
        if is_low {
            // The page begins where the head was.
            assert!(phone.bounds("phone-chat-panel").1 < 20.0);
        } else {
            assert_eq!(
                texts(&phone, "phone-head"),
                ["clips-and-links", "In voice: General"]
            );
            let accent = tokens(&phone).accent;
            assert_eq!(ink(&mut phone, "phone-line"), [accent]);
            assert!(!phone.exists("phone-open-members"));
            assert!(phone.exists("phone-head-mic"));
        }
        phone.safe_area(safe_area(size));
        assert!(phone.exists("phone-open-members") && phone.exists("phone-bottom"));
        assert!(!phone.exists("phone-head-mic"));
    }
    // Outside of a room nothing changes.
    let mut state = kinds();
    state.me.room = None;
    let mut phone = open(state);
    phone.safe_area(keyboard(SIZES[1]));
    assert_eq!(
        texts(&phone, "phone-head"),
        ["clips-and-links", "Night Shift"]
    );
    assert!(phone.exists("phone-open-members") && !phone.exists("phone-head-mic"));
}

#[test]
fn the_microphone_in_the_head_leaves_the_keyboard_up() {
    let mut phone = open(kinds());
    phone.press("phone-composer-input");
    phone.safe_area(keyboard(SIZES[1]));
    let tokens = tokens(&phone);
    let mic = "phone-head-mic";
    assert!(has_icon(&mut phone, mic, Icon::Mic, tokens.text));
    phone.sent();
    phone.press(mic);
    assert_eq!(phone.sent(), [Command::ToggleMute]);
    assert_eq!(
        phone.window.focused().as_deref(),
        Some("phone-composer-input")
    );
    assert!(has_icon(&mut phone, mic, Icon::MicOff, tokens.danger_icon));
    assert!(is_surface(&mut phone, mic, tokens.control_danger, 12.0));
    // One that a moderator holds is deaf.
    phone.change(|state| state.me.server_muted = true);
    phone.press(mic);
    assert_eq!(phone.sent(), []);
    assert!(phone.window.has_class(mic, "dim"));
}

#[test]
fn a_tap_and_a_scroll_of_the_messages_send_the_keyboard_away() {
    let mut phone = open(messages(1, 50));
    phone.press("phone-composer-input");
    phone.safe_area(keyboard(SIZES[1]));
    phone.press("message-50-text");
    assert_eq!(phone.window.focused(), None);
    assert_eq!(phone.sent(), []);

    phone.press("phone-composer-input");
    assert_eq!(
        phone.window.focused().as_deref(),
        Some("phone-composer-input")
    );
    phone.swipe((195.0, 200.0), (195.0, 340.0));
    assert_eq!(phone.window.focused(), None, "dragged");
    // Back does the same, and stays on the page.
    phone.press("phone-composer-input");
    assert!(phone.back());
    assert_eq!(phone.window.focused(), None);
    assert_eq!(phone.title(), "clips-and-links");
}

// --- What there is to read ---

#[test]
fn a_channel_nobody_wrote_in_says_so_over_the_composer() {
    let mut phone = open(messages(1, 0));
    assert_eq!(phone.window.text("phone-chat-empty"), "Nothing here yet");
    assert_eq!(
        phone.window.text("phone-chat-empty-hint"),
        "Write the first message."
    );
    let (_, y, _, height) = phone.bounds("phone-chat-empty-hint");
    let composer = phone.bounds("phone-composer").1;
    assert!(close(y + height, composer - 8.0 - 20.0));
    let tokens = tokens(&phone);
    assert_eq!(ink(&mut phone, "phone-chat-empty"), [tokens.text]);
    assert_eq!(
        ink(&mut phone, "phone-chat-empty-hint"),
        [tokens.text_muted]
    );
    phone.change(|state| state.chat.may_write = false);
    assert!(phone.exists("phone-chat-empty"));
    assert!(!phone.exists("phone-chat-empty-hint"), "nobody may do that");
    phone.change(|state| state.chat.items = items(1, 1));
    assert!(!phone.exists("phone-chat-empty"));
}

#[test]
fn messages_that_take_long_are_said_to_be_on_their_way() {
    let mut state = messages(1, 0);
    state.chat.loading = true;
    let mut phone = Phone::new(state);
    phone.press("phone-tab-chat");
    phone
        .window
        .click(&format!("phone-chat-{}", CHANNEL_CLIPS.0));
    phone.window.pass();
    assert!(phone.exists("phone-chat-panel"));
    phone.advance(500);
    assert!(!phone.exists("phone-chat-loading"), "too early");
    assert!(!phone.exists("phone-chat-empty"), "it could be untrue");
    phone.advance(150);
    phone.window.pass();
    assert_eq!(
        phone.window.text("phone-chat-loading"),
        "The messages are on their way."
    );
    let muted = tokens(&phone).text_muted;
    assert_eq!(ink(&mut phone, "phone-chat-loading"), [muted]);
    assert_eq!(restless(&mut phone), 0);
    phone.change(|state| (state.chat.items, state.chat.loading) = (items(1, 3), false));
    assert!(!phone.exists("phone-chat-loading"));
    assert_eq!(in_view(&mut phone), [1, 2, 3]);
    // The next time it waits as long again.
    phone.begin(|state| (state.chat.items, state.chat.loading) = (Vec::new(), true));
    assert!(!phone.exists("phone-chat-loading"));
    phone.settle();
    assert!(phone.exists("phone-chat-loading"));
}

#[test]
fn older_messages_that_did_not_come_leave_the_button() {
    let mut state = messages(1, 3);
    state.chat.has_older = true;
    let mut phone = open(state);
    phone.slow_core();
    phone.press("phone-load-older");
    assert_eq!(phone.sent(), [Command::LoadOlderMessages]);
    phone.window.pass();
    assert!(phone.exists("phone-load-older"));
    phone.press("phone-load-older");
    assert_eq!(phone.sent(), [Command::LoadOlderMessages], "once more");
}

#[test]
fn who_may_not_write_is_told_in_the_place_of_the_composer() {
    let mut state = kinds();
    state.draft = "Half a thought".to_owned();
    let mut phone = open(state);
    phone.change(|state| state.chat.may_write = false);
    assert!(!phone.exists("phone-composer"));
    assert_eq!(
        texts(&phone, "phone-may-not-write"),
        ["You may read this channel, but not write in it."]
    );
    let tokens = tokens(&phone);
    let place = Surface {
        radius: RADIUS_MENU,
        ..tokens.composer
    };
    assert!(is_surface(
        &mut phone,
        "phone-may-not-write",
        place,
        RADIUS_MENU
    ));
    assert!(has_sign(
        &mut phone,
        "phone-may-not-write",
        Icon::Lock,
        false
    ));
    assert_eq!(ink(&mut phone, "phone-may-not-write"), [tokens.text_muted]);
    // As high as the composer, or higher where the sentence needs two lines.
    assert!(phone.bounds("phone-may-not-write").3 >= 52.0);
    // What was begun is there again with the right.
    phone.change(|state| state.chat.may_write = true);
    let draft = phone.window.model.draft_signal().get_untracked();
    assert_eq!(draft, "Half a thought");
    assert!(phone.exists("phone-composer"));
}

#[test]
fn a_lost_party_is_said_over_messages_that_can_still_be_read() {
    let mut state = messages(1, 50);
    state.draft = "Half a thought".to_owned();
    let mut phone = open(state);
    lose(&mut phone);
    let (_, y, _, height) = phone.bounds("phone-connection-lost");
    assert!(y + height <= phone.bounds("phone-chat-panel").1);
    assert!(!phone.window.has_class("phone-page", "dim"));
    assert!(phone.window.has_class("phone-composer", "dim"));
    assert!(in_view(&mut phone).contains(&50));
    phone.sent();
    for id in ["phone-attach", "phone-send", "phone-composer-input"] {
        phone.press(id);
    }
    assert_eq!(phone.sent(), []);
    assert_eq!(phone.window.focused(), None);
    phone.change(|state| state.reconnecting = None);
    assert!(!phone.window.has_class("phone-composer", "dim"));
    let draft = phone.window.model.draft_signal().get_untracked();
    assert_eq!(draft, "Half a thought");
}

// --- What the page belongs to goes away ---

#[test]
fn the_page_of_a_deleted_channel_is_left_for_the_list() {
    let mut phone = open(kinds());
    phone.change(|state| {
        state
            .text_channels
            .retain(|channel| channel.id != CHANNEL_CLIPS);
        // The core goes on to another one.
        state.selected_channel = CHANNEL_GENERAL;
        state.chat = messages(1, 2).chat;
        state.chat.channel = CHANNEL_GENERAL;
        state.chat.name = "general".to_owned();
    });
    assert_eq!(phone.title(), "Chat");
    assert!(!phone.exists("phone-chat-panel"));
    // The next one opened is an ordinary page.
    phone.press(&format!("phone-chat-{}", CHANNEL_GENERAL.0));
    assert_eq!(phone.title(), "general");
    phone.change(|state| state.chat.items.push(message(3).into()));
    assert_eq!(phone.title(), "general");
}

#[test]
fn a_deleted_message_takes_its_sheet_along() {
    let delete = |phone: &mut Phone| {
        phone.change(|state| {
            state.chat.items.retain(
                |item| !matches!(item, parties_ui::model::ChatItem::Message(entry) if entry.id == MessageId(2)),
            );
        });
    };
    let mut phone = open(messages(1, 3));
    phone.long_press("message-2");
    assert!(phone.exists("phone-message-sheet"));
    delete(&mut phone);
    assert!(!phone.exists("phone-message-sheet"));
    assert_eq!(restless(&mut phone), 0);
    let mut phone = open(messages(1, 3));
    phone.window.model.open_reaction_picker(MessageId(2));
    phone.settle();
    delete(&mut phone);
    assert!(!phone.exists("phone-emoji-sheet"));
    assert!(phone.window.model.emoji().is_none());
}

#[test]
fn another_party_in_front_has_no_page_of_a_channel_open() {
    let mut phone = open(kinds());
    phone.change(|state| state.switcher.connected = Some(PARTY_OLD_GUILD));
    phone.press("phone-tab-chat");
    assert_eq!(phone.title(), "Chat");
    enter(&mut phone);
    phone.change(|state| state.switcher.connected = None);
    phone.press("phone-tab-chat");
    assert!(phone.exists("phone-no-party"));
    assert!(!phone.exists("phone-chat-panel"));
}

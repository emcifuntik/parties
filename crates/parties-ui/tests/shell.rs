//! Headless tests of the shell: the tree is built and laid out without a
//! window, and driven with the same pointer input a person gives it.

mod common;

use common::{Harness, all_close, close};
use lurq::app::events::MouseButton;
use lurq::images::StreamingImage;
use parties_ui::{
    Command,
    fixtures::{
        self, CHANNEL_CLIPS, CHANNEL_OFF_TOPIC, NIGHT_SHIFT, PARTY_OLD_GUILD, Pictures, USER_TUXICK,
    },
    model::{
        AppSwitch, CenterView, CodecChoice, Confirm, HotkeyAction, InputMode, JoinHolds,
        JoinServer, KeyChord, KeyName, ListField, PartyLink, Presence, Prompt, SettingsPage,
        ShellState, StreamSource, TrustDialog, TrustKind, UpdateChannel, UpdateState, View,
        VoiceBlockMenu, VoiceSettings,
    },
    theme::{LightId, Tokens},
};

#[test]
fn the_tree_builds_from_the_fixture_state() {
    let mut shell = Harness::new();

    // The three panels sit where the design puts them at 1440 x 900.
    assert_eq!(shell.bounds("left-panel"), (12.0, 52.0, 264.0, 836.0));
    assert_eq!(shell.bounds("chat-panel"), (288.0, 52.0, 864.0, 836.0));
    assert_eq!(shell.bounds("members-panel"), (1164.0, 52.0, 264.0, 836.0));

    // The voice block spans the left panel and ends 8 px above its edge.
    let (x, y, width, height) = shell.bounds("voice-block");
    assert_eq!((x, width), (20.0, 248.0));
    assert_eq!(y + height, 880.0);

    for id in [
        "title-bar",
        "switcher",
        "party-header",
        "room-1",
        "channel-2",
        "chat-header",
        "messages",
        "composer",
        "member-search",
        "member-1",
        "members-show-more",
    ] {
        assert!(shell.exists(id), "{id} is missing");
    }
    assert_eq!(shell.text("chat-title"), "clips-and-links");
    assert!(shell.has_class("channel-2", "selected-channel"));
}

#[test]
fn selecting_a_channel_changes_the_selected_row() {
    let mut shell = Harness::new();
    assert!(shell.has_class("channel-2", "selected-channel"));
    assert!(!shell.has_class("channel-3", "selected-channel"));

    shell.click("channel-3");

    assert_eq!(shell.model.snapshot().selected_channel, CHANNEL_OFF_TOPIC);
    assert!(shell.has_class("channel-3", "selected-channel"));
    assert!(!shell.has_class("channel-2", "selected-channel"));
    assert_eq!(shell.text("chat-title"), "off-topic");

    shell.click("channel-2");
    assert_eq!(shell.model.snapshot().selected_channel, CHANNEL_CLIPS);
    assert_eq!(shell.text("chat-title"), "clips-and-links");
}

#[test]
fn toggling_mute_changes_the_button_state() {
    let mut shell = Harness::new();
    assert!(!shell.has_class("mic-button", "off"));

    shell.click("mic-button");
    assert!(shell.model.snapshot().me.muted);
    assert!(shell.has_class("mic-button", "off"));
    assert!(!shell.has_class("sound-button", "off"));

    shell.click("sound-button");
    assert!(shell.model.snapshot().me.deafened);
    assert!(shell.has_class("sound-button", "off"));

    // Unmuting turns the sound back on too.
    shell.click("mic-button");
    assert!(!shell.has_class("mic-button", "off"));
    assert!(!shell.has_class("sound-button", "off"));
}

#[test]
fn the_voice_block_names_the_party_of_a_room_elsewhere_and_what_a_moderator_holds() {
    let mut state = fixtures::glass_shell(&Pictures::none());
    assert_eq!(state.me.place(), "In General");
    // The user's voice is in a room of another party than the one in
    // front.
    if let Some(room) = &mut state.me.room {
        room.party = Some("Old Guild".to_owned());
    }
    let mut shell = Harness::with(state.clone());
    assert_eq!(shell.text("voice-place"), "In General \u{b7} Old Guild");
    assert!(!shell.exists("held-by-moderator"));

    // A moderator muted the user: the button is off and does nothing, and
    // a line says why.
    state.me.server_muted = true;
    let mut shell = Harness::with(state.clone());
    assert!(shell.has_class("mic-button", "off"));
    assert!(shell.has_class("mic-button", "held"));
    shell.click("mic-button");
    assert!(!shell.model.snapshot().me.muted, "the click asked nothing");
    assert_eq!(shell.text("held-by-moderator"), "A moderator muted you.");
    assert!(!shell.has_class("sound-button", "held"));

    state.me.server_deafened = true;
    let mut shell = Harness::with(state);
    assert!(shell.has_class("sound-button", "off"));
    assert!(shell.has_class("sound-button", "held"));
    assert_eq!(
        shell.text("held-by-moderator"),
        "A moderator muted and deafened you."
    );
}

#[test]
fn choosing_idle_in_the_presence_menu_changes_the_presence() {
    let mut shell = Harness::new();
    assert!(!shell.exists("presence-menu"));

    shell.click("profile-line");
    assert_eq!(
        shell.model.snapshot().open_menu,
        Some(VoiceBlockMenu::Presence)
    );
    assert!(shell.has_class("presence-online", "current"));

    // The menu is as wide as the voice block and sits 6 px above it.
    let (block_x, block_y, block_width, _) = shell.bounds("voice-block");
    let (x, y, width, height) = shell.bounds("presence-menu");
    assert_eq!((x, width), (block_x, block_width));
    assert_eq!(y + height, block_y - 6.0);

    shell.click("presence-idle");

    let state = shell.model.snapshot();
    assert_eq!(state.me.presence, Presence::Idle);
    assert_eq!(state.open_menu, None);
    let own_row = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .find(|member| member.user == USER_TUXICK)
        .expect("the fixture lists the user among the members");
    assert_eq!(own_row.presence, Presence::Idle);
    assert!(!shell.exists("presence-menu"));

    // Opening it again shows the new presence as the current one.
    shell.click("profile-line");
    assert!(shell.has_class("presence-idle", "current"));
    assert!(!shell.has_class("presence-online", "current"));
}

#[test]
fn the_stream_menu_opens_upwards_and_marks_what_is_live() {
    let mut shell = Harness::new();
    assert!(!shell.exists("stream-menu"));

    shell.click("stream-button");
    assert_eq!(
        shell.model.snapshot().open_menu,
        Some(VoiceBlockMenu::Stream)
    );
    let (button_x, button_y, button_width, _) = shell.bounds("stream-button");
    let (x, y, width, height) = shell.bounds("stream-menu");
    assert_eq!((x, width), (button_x, button_width));
    assert_eq!(y + height, button_y - 6.0);

    // Every source asks first what to share (tests/share_picker.rs,
    // tests/camera_menu.rs, tests/music_menu.rs); what is live is marked,
    // and its row stops it without asking and leaves the menu open.
    shell
        .model
        .dispatch(Command::ChooseShare(StreamSource::Music));
    shell.model.dispatch(Command::StartMusic);
    shell.pass();
    shell.click("stream-button");
    let state = shell.model.snapshot();
    assert!(state.me.streams.is_live(StreamSource::Music));
    assert_eq!(state.open_menu, Some(VoiceBlockMenu::Stream));
    assert!(shell.has_class("stream-music", "live"));
    assert!(!shell.has_class("stream-camera", "live"));

    // The button closes it again.
    shell.click("stream-button");
    assert_eq!(shell.model.snapshot().open_menu, None);
    assert!(!shell.exists("stream-menu"));
}

#[test]
fn the_two_menus_are_never_open_together() {
    let mut shell = Harness::new();

    shell.click("profile-line");
    assert!(shell.exists("presence-menu"));

    // One press on the other trigger switches menus. (The other way round
    // cannot be clicked: the open Stream menu covers the profile line.)
    shell.click("stream-button");
    assert_eq!(
        shell.model.snapshot().open_menu,
        Some(VoiceBlockMenu::Stream)
    );
    assert!(shell.exists("stream-menu"));
    assert!(!shell.exists("presence-menu"));

    shell.model.dispatch(Command::TogglePresenceMenu);
    shell.pass();
    assert_eq!(
        shell.model.snapshot().open_menu,
        Some(VoiceBlockMenu::Presence)
    );
    assert!(shell.exists("presence-menu"));
    assert!(!shell.exists("stream-menu"));
}

#[test]
fn a_press_outside_closes_the_open_menu() {
    let mut shell = Harness::new();
    shell.click("profile-line");
    assert!(shell.exists("presence-menu"));

    shell.click("chat-header");
    assert_eq!(shell.model.snapshot().open_menu, None);
    assert!(!shell.exists("presence-menu"));
}

#[test]
fn leaving_the_room_updates_the_voice_block() {
    let mut shell = Harness::new();
    assert_eq!(shell.tree.get_elements_by_class_name("lit-room").len(), 1);

    shell.click("leave-button");
    assert_eq!(shell.model.snapshot().me.room, None);
    assert!(shell.tree.get_elements_by_class_name("lit-room").is_empty());

    // Outside a room the Stream button does nothing.
    shell.click("stream-button");
    assert_eq!(shell.model.snapshot().open_menu, None);

    // A click on a room joins it.
    shell.click("room-2");
    assert_eq!(
        shell.model.snapshot().me.room.map(|room| room.name),
        Some("Late night".to_owned())
    );
    assert_eq!(shell.tree.get_elements_by_class_name("lit-room").len(), 1);
}

#[test]
fn the_light_is_switched_by_one_command() {
    let mut shell = Harness::new();
    let accent = |shell: &mut Harness| {
        shell
            .tree
            .get_element_by_id("brand-mark")
            .expect("the title bar has the brand mark")
            .color()
    };
    assert_eq!(
        accent(&mut shell),
        Some(Tokens::for_light(LightId::Night).accent)
    );

    shell.model.dispatch(Command::SetLight(LightId::Ember));
    shell.pass();
    assert_eq!(
        accent(&mut shell),
        Some(Tokens::for_light(LightId::Ember).accent)
    );

    // The brand mark steps to the next light.
    shell.click("brand-mark");
    assert_eq!(shell.model.snapshot().light, LightId::Smoke);
    assert_eq!(
        accent(&mut shell),
        Some(Tokens::for_light(LightId::Smoke).accent)
    );
}

#[test]
fn hiding_the_members_panel_gives_its_width_to_the_chat() {
    let mut shell = Harness::new();
    assert!(shell.has_class("chat-members", "on"));

    shell.click("chat-members");
    assert!(!shell.exists("members-panel"));
    assert_eq!(shell.bounds("chat-panel"), (288.0, 52.0, 1140.0, 836.0));
    assert!(!shell.has_class("chat-members", "on"));
}

#[test]
fn a_reaction_toggles_on_click() {
    let mut shell = Harness::new();
    let mine = |shell: &mut Harness| shell.tree.get_elements_by_class_name("mine").len();
    assert_eq!(mine(&mut shell), 1);

    let (x, y) = {
        let reactions = shell.tree.get_elements_by_class_name("reaction");
        assert_eq!(reactions.len(), 2);
        // The second chip is the one the user has not reacted with.
        let id = reactions[1].node_id();
        drop(reactions);
        let found = shell
            .tree
            .find_element_mut(|element| element.node_id() == id)
            .expect("the reaction chip is in the tree");
        found.bounds().center()
    };
    shell.tree.mouse_down(x, y, MouseButton::Left);
    shell.tree.mouse_up(x, y, MouseButton::Left);
    shell.pass();

    assert_eq!(mine(&mut shell), 2);
}

#[test]
fn message_text_can_be_selected_with_the_pointer() {
    let mut shell = Harness::new();
    assert_eq!(shell.tree.selected_text(), None);

    // Drag across the first message, from its first letter to past its end.
    let (x, y, width, height) = shell.bounds("message-text-1");
    let middle = y + height / 2.0;
    shell.tree.mouse_move(x + 1.0, middle);
    shell.tree.mouse_down(x + 1.0, middle, MouseButton::Left);
    shell.tree.mouse_move(x + width - 1.0, middle);
    shell
        .tree
        .mouse_up(x + width - 1.0, middle, MouseButton::Left);
    shell.pass();

    assert_eq!(
        shell.tree.selected_text().as_deref(),
        Some("Final scoreboard from last night. The 1v3 at the end still makes no sense.")
    );
}

#[test]
fn the_layout_holds_at_the_smallest_supported_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

    let mut shell = Harness::new();
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();

    let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);
    // The side panels keep their width; the chat takes what is left.
    assert_eq!(
        shell.bounds("left-panel"),
        (12.0, 52.0, 264.0, height - 64.0)
    );
    assert_eq!(
        shell.bounds("chat-panel"),
        (288.0, 52.0, width - 576.0, height - 64.0)
    );
    assert_eq!(
        shell.bounds("members-panel"),
        (width - 276.0, 52.0, 264.0, height - 64.0)
    );
    // The composer stays inside the chat panel, 16 px above its bottom edge.
    let (_, y, _, composer_height) = shell.bounds("composer");
    assert_eq!(y + composer_height, height - 12.0 - 16.0);
    // The voice block still ends 8 px above the left panel's edge.
    let (_, y, _, block_height) = shell.bounds("voice-block");
    assert_eq!(y + block_height, height - 12.0 - 8.0);
}

// --- Home ---

#[test]
fn home_sits_where_the_design_draws_it() {
    let mut shell = Harness::home();

    // The page is 1136 px wide and centred; the cards start 170 px under the
    // title bar.
    // The two cards beside the list are as high as what they hold, and
    // together as high as the four rows of the list.
    assert_eq!(shell.bounds("home-parties"), (152.0, 222.0, 744.0, 380.0));
    assert_eq!(shell.bounds("home-identity"), (908.0, 222.0, 380.0, 206.0));
    assert_eq!(shell.bounds("home-add"), (908.0, 440.0, 380.0, 162.0));
    let (x, _, _, _) = shell.bounds("home-title");
    assert_eq!(x, 156.0);
    // "Add a party" has one way in and no field: its button opens the join
    // dialog, whose field is the only one a code is pasted into. A join
    // code holds the party's address, so there is no "Add by address"
    // beside it. The button spans the card inside its padding and ends at
    // it.
    assert!(shell.exists("home-join"));
    assert!(!shell.exists("home-join-code"));
    assert!(!shell.exists("home-add-by-address"));
    let (button_x, button_y, button_width, button_height) = shell.bounds("home-join");
    assert_eq!((button_x, button_width), (928.0, 340.0));
    assert_eq!(button_y + button_height, 440.0 + 162.0 - 20.0);

    assert_eq!(shell.text("home-online"), "2 of 4 online");
    assert_eq!(shell.text("home-fingerprint"), "5E:7A:91:C2:4D:3F:08:B1");
    assert_eq!(shell.text("home-key"), "Signed in with a hardware key");
    // The party the client is connected to is the lit row, with its button.
    assert!(shell.has_class("party-1", "connected"));
    assert!(shell.exists("party-open-1"));
    assert!(!shell.has_class("party-2", "connected"));
    // Only an offline party can be retried.
    assert!(shell.exists("party-retry-3"));
    assert!(!shell.exists("party-retry-4"));
    // The party's panels are not built while Home is in view.
    assert!(!shell.exists("left-panel"));
}

#[test]
fn the_switcher_and_the_open_button_move_between_home_and_a_party() {
    let mut shell = Harness::new();
    assert!(shell.exists("left-panel"));
    assert!(!shell.exists("home"));

    shell.click("switch-home");
    assert_eq!(shell.model.snapshot().switcher.view, View::Home);
    assert!(shell.exists("home"));
    assert!(!shell.exists("left-panel"));

    shell.click("party-open-1");
    assert_eq!(
        shell.model.snapshot().switcher.view,
        View::Party(NIGHT_SHIFT)
    );
    assert!(shell.exists("left-panel"));
    assert!(!shell.exists("home"));
}

#[test]
fn a_party_that_answers_opens_from_its_row() {
    let mut shell = Harness::home();
    shell.click("party-2");
    assert!(matches!(
        shell.model.snapshot().switcher.view,
        View::Party(party) if party != NIGHT_SHIFT
    ));
}

#[test]
fn retrying_an_offline_party_shows_it_reconnecting() {
    let mut shell = Harness::home();

    shell.click("party-retry-3");

    let state = shell.model.snapshot();
    let card = state
        .home
        .parties
        .iter()
        .find(|card| card.id == PARTY_OLD_GUILD)
        .expect("the fixture has the offline party");
    assert_eq!(card.link, PartyLink::Reconnecting { attempt: 1 });
    assert!(!shell.exists("party-retry-3"));
    // Still not online: the count under the title does not move.
    assert_eq!(shell.text("home-online"), "2 of 4 online");
}

#[test]
fn a_party_at_whose_address_another_server_answers_has_its_own_row() {
    // "Cinema Sunday" answered a moment ago; now somebody answers at its
    // address with another key than the pinned one.
    let mut state = fixtures::glass_home(&Pictures::none());
    state.home.parties[1].link = PartyLink::OtherServer;
    let before = Harness::home().bounds("party-2");
    let mut shell = Harness::with(state);

    // Its own state, in two short lines, and no member count.
    assert_eq!(shell.text("party-state-2"), "Different server");
    assert_eq!(shell.text("party-detail-2"), "Answers with another key");
    // It is not online: the count under the title has one less.
    assert_eq!(shell.text("home-online"), "1 of 4 online");
    // The row is as large as any other, and both lines fit the state
    // column, which ends 12 px before the button.
    assert_eq!(shell.bounds("party-2"), before);
    let (button_x, _, button_width, _) = shell.bounds("party-check-2");
    assert_eq!(button_width, 76.0);
    for line in ["party-state-2", "party-detail-2"] {
        let (x, _, width, _) = shell.bounds(line);
        assert!(
            x + width <= button_x - 12.0,
            "{line} ends at {}, the button starts at {button_x}",
            x + width
        );
    }
    // It cannot be retried like a party that is silent, and its row does
    // not open it like a party that answers.
    assert!(!shell.exists("party-retry-2"));
    shell.click("party-state-2");
    assert_eq!(shell.model.snapshot().switcher.view, View::Home);

    // "Check" connects: the connect is what shows the two keys. The
    // fixture has no key to show and only says that it tries.
    shell.click("party-check-2");
    let state = shell.model.snapshot();
    assert_eq!(
        state.home.parties[1].link,
        PartyLink::Reconnecting { attempt: 1 }
    );
    assert!(!shell.exists("party-check-2"));
}

/// A window whose client has an updater that did or found `state`.
fn updating(mut state: ShellState, update: UpdateState) -> Harness {
    state.app.updates = Some(fixtures::app::updates(update));
    Harness::with(state)
}

fn ready() -> UpdateState {
    UpdateState::Ready("0.8.1".to_owned())
}

/// Where the room of the title bar ends on the right: at the buttons of the
/// window, or at its edge where they are on the left.
fn right_end(shell: &mut Harness) -> f32 {
    if parties_ui::theme::metrics::WINDOW_BUTTONS_LEFT {
        let (x, _, width, _) = shell.bounds("title-bar");
        x + width
    } else {
        shell.bounds("window-minimise").0
    }
}

#[test]
fn the_buttons_of_the_window_are_where_the_system_has_them() {
    let mut shell = Harness::new();
    let mut from = |id: &str| shell.bounds(id).0;
    let (close, minimise, maximise) = (
        from("window-close"),
        from("window-minimise"),
        from("window-maximise"),
    );
    if parties_ui::theme::metrics::WINDOW_BUTTONS_LEFT {
        // As far apart as the lights of the system, before everything else.
        assert_eq!((minimise - close, maximise - minimise), (22.0, 22.0));
        assert!(maximise + 22.0 < from("brand-mark"));
    } else {
        assert!(from("switcher") < minimise);
        assert!(minimise < maximise && maximise < close);
    }
}

#[test]
fn the_title_bar_offers_an_update_that_is_ready_and_no_other() {
    // A client without an updater, and one whose updater has nothing that
    // a restart would install: nothing in the bar says so.
    let mut shells = vec![Harness::home(), Harness::new()];
    for state in [
        UpdateState::Checking,
        UpdateState::UpToDate,
        UpdateState::HeldBack("0.8.1".to_owned()),
        UpdateState::Downloading("0.8.1".to_owned()),
        UpdateState::DataTooNew("0.8.1".to_owned()),
        UpdateState::Failed,
    ] {
        shells.push(updating(fixtures::glass_home(&Pictures::none()), state));
    }
    for mut shell in shells {
        assert!(!shell.exists("update-chip"));
        let (x, _, width, _) = shell.bounds("switcher");
        let buttons_x = right_end(&mut shell);
        assert!(x + width < buttons_x);
    }
    // An update that is ready: between the switcher and the buttons.
    for state in [
        fixtures::glass_home(&Pictures::none()),
        fixtures::glass_shell(&Pictures::none()),
    ] {
        let mut shell = updating(state, ready());
        assert_eq!(shell.text("update-text"), "Update 0.8.1 is ready");
        let (x, _, width, height) = shell.bounds("update-chip");
        let (switcher_x, _, switcher_width, _) = shell.bounds("switcher");
        let buttons_x = right_end(&mut shell);
        assert_eq!(height, 36.0);
        assert!(switcher_x + switcher_width < x && x + width < buttons_x);
        // In the smallest window too.
        shell.tree.resize(
            parties_ui::theme::metrics::WINDOW_MIN_WIDTH,
            parties_ui::theme::metrics::WINDOW_MIN_HEIGHT,
        );
        shell.pass();
        let (x, _, width, _) = shell.bounds("update-chip");
        let (switcher_x, _, switcher_width, _) = shell.bounds("switcher");
        let buttons_x = right_end(&mut shell);
        assert!(
            switcher_x + switcher_width < x && x + width < buttons_x,
            "{} {x} {width} {buttons_x}",
            switcher_x + switcher_width
        );
    }
    // Nothing is restarted during the first run.
    let mut state = fixtures::glass_home(&Pictures::none());
    state.onboarding = fixtures::glass_welcome(&Pictures::none()).onboarding;
    assert!(!updating(state, ready()).exists("update-chip"));
}

#[test]
fn the_button_of_an_update_asks_before_it_ends_a_call() {
    // The fixture is in a voice room.
    let mut shell = updating(fixtures::glass_shell(&Pictures::none()), ready());
    shell.click("update-restart");
    assert_eq!(
        shell.model.snapshot().prompt,
        Some(Prompt::Confirm(Confirm::restart_in_a_call("0.8.1")))
    );
    shell.click("prompt-cancel");
    let state = shell.model.snapshot();
    assert_eq!(state.prompt, None);
    assert!(state.me.room.is_some(), "still in the call");
}

#[test]
fn the_updates_card_follows_the_updater() {
    let page = |update| {
        updating(
            fixtures::glass_settings(&Pictures::none(), SettingsPage::AppAndNotifications),
            update,
        )
    };
    let mut shell = page(UpdateState::UpToDate);
    let (x, y, width, _) = shell.bounds("settings-updates");
    assert_eq!((x, y, width), (288.0, 583.0, 564.0));
    assert!(shell.has_class("app-channel-stable", "current"));
    shell.click("app-channel-beta");
    assert_eq!(
        shell.model.app().updates.map(|updates| updates.channel),
        Some(UpdateChannel::Beta)
    );
    assert!(shell.has_class("app-channel-beta", "current"));
    shell.click("app-check-now");
    assert_eq!(
        shell.model.app().updates.map(|updates| updates.state),
        Some(UpdateState::Checking)
    );
    assert!(!shell.exists("app-restart-to-update"));
    // The button is the one that goes with what was found.
    let mut shell = page(ready());
    assert!(!shell.exists("app-check-now"));
    shell.click("app-restart-to-update");
    assert!(shell.model.snapshot().prompt.is_some(), "it is in a call");
}

/// A clipboard of the test's own: the OS clipboard is never read.
struct Clipboard(&'static str);

impl lurq::app::ClipboardReader for Clipboard {
    fn read_text(&self) -> Option<String> {
        Some(self.0.to_owned())
    }

    fn read(&self) -> Option<lurq::app::events::ClipboardContent> {
        self.read_text()
            .map(lurq::app::events::ClipboardContent::text)
    }
}

#[test]
fn a_join_code_is_pasted_into_the_dialog_that_home_opens() {
    // The paste a shortcut (Ctrl+V, Shift+Insert) makes, from the
    // clipboard the test installs.
    let mut shell = Harness::home();
    shell
        .tree
        .set_clipboard_reader(Some(std::sync::Arc::new(Clipboard(
            fixtures::FIXTURE_JOIN_CODE,
        ))));
    shell.click("home-join");
    assert!(shell.exists("join-dialog"));
    assert_eq!(shell.model.join_code_dialog_signal().get(), "");
    // The caret is in the dialog's field as it opens: the code is pasted
    // without a click into the field first.
    assert_eq!(focused(&shell).as_deref(), Some("join-code-input"));
    // And the caret is drawn there.
    assert!(caret_in(&mut shell, "join-code"), "no caret in the code");
    assert!(shell.tree.paste_from_os_clipboard(false));
    shell.pass();
    assert_eq!(
        shell.model.join_code_dialog_signal().get(),
        fixtures::FIXTURE_JOIN_CODE
    );

    // Typing in the field of the name keeps the caret there: the focus
    // is given as the dialog opens, not on every change.
    shell.click("join-name");
    shell.model.join_name_signal().set("Night Owl".to_owned());
    shell.pass();
    assert_eq!(focused(&shell).as_deref(), Some("join-name-input"));
    assert!(caret_in(&mut shell, "join-name"));
    assert!(!caret_in(&mut shell, "join-code"));
}

/// Whether a caret, a line as wide as the toolkit's theme draws it (1.5
/// pixels), is drawn inside the element with `id`.
fn caret_in(shell: &mut Harness, id: &str) -> bool {
    let (x, y, width, height) = shell.bounds(id);
    shell.tree.painted_quads().iter().any(|quad| {
        matches!(quad.content, lurq::layout::quad::QuadContent::Rect { .. })
            && quad.width == 1.5
            && quad.x > x
            && quad.x < x + width
            && quad.y > y
            && quad.y + quad.height < y + height
    })
}

/// The id of the element that has the keyboard focus.
fn focused(shell: &Harness) -> Option<String> {
    shell
        .tree
        .focused_element()
        .and_then(|element| element.id().map(str::to_owned))
}

#[test]
fn joining_with_a_code_goes_through_the_dialog_and_into_the_party() {
    let mut shell = Harness::home();
    assert!(!shell.exists("join-dialog"));
    shell.click("home-join");
    assert!(shell.exists("join-dialog"));
    // As a message wrapped it: white space is no part of a code.
    let (first, second) = fixtures::FIXTURE_JOIN_CODE.split_at(30);
    let typed = format!("{first}\n{second}");
    shell.model.join_code_dialog_signal().set(typed.clone());
    shell.pass();
    let dialog = shell.model.snapshot().join.expect("the dialog is open");
    assert_eq!(dialog.code, typed);

    // "Join" takes the code and enters the party. The code names the
    // party's key: no key is shown for the user to compare.
    shell.click("join-continue");
    assert!(!shell.exists("join-dialog"));
    assert!(!shell.exists("trust-dialog"));
    let state = shell.model.snapshot();
    assert_eq!(state.trust, None);
    assert_eq!(state.switcher.view, View::Party(NIGHT_SHIFT));
}

#[test]
fn home_gives_up_width_from_the_list_in_a_small_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

    let mut shell = Harness::home();
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();

    let width = WINDOW_MIN_WIDTH as f32;
    // 12 px from each window edge; the side column keeps its 380 px.
    let (x, _, list_width, _) = shell.bounds("home-parties");
    assert_eq!((x, list_width), (12.0, width - 24.0 - 380.0 - 12.0));
    let (x, _, side_width, _) = shell.bounds("home-identity");
    assert_eq!((x, side_width), (width - 12.0 - 380.0, 380.0));
}

// --- Settings ---

#[test]
fn settings_has_its_navigation_and_the_voice_block() {
    let mut shell = Harness::settings(SettingsPage::Appearance);

    // The navigation is the left panel of this view, voice block included.
    assert_eq!(shell.bounds("settings-nav"), (12.0, 52.0, 264.0, 836.0));
    let (x, y, width, height) = shell.bounds("voice-block");
    assert_eq!((x, width), (20.0, 248.0));
    assert_eq!(y + height, 880.0);
    assert!(!shell.exists("left-panel"));

    // Every page has a row; the one in view is marked.
    for page in SettingsPage::ALL {
        let id = format!("settings-{}", page.slug());
        assert!(shell.exists(&id), "{id} is missing");
        assert_eq!(
            shell.has_class(&id, "current"),
            page == SettingsPage::Appearance
        );
    }
    assert_eq!(shell.text("settings-title"), "Appearance");

    // The cards start under the page header and span to 12 px from the edge.
    assert_eq!(
        shell.bounds("settings-lights"),
        (288.0, 160.0, 1140.0, 432.0)
    );
    // Under the lights the three switches of the page stand side by
    // side: the glass first, the chat's last and at the same edge.
    let (x, y, _, _) = shell.bounds("settings-glass");
    assert_eq!((x, y), (288.0, 604.0));
    let (x, y, width, _) = shell.bounds("settings-chat");
    assert_eq!((x + width, y), (288.0 + 1140.0, 604.0));
}

#[test]
fn a_navigation_row_opens_its_page() {
    let mut shell = Harness::settings(SettingsPage::Appearance);
    assert!(shell.exists("settings-lights"));

    shell.click("settings-keys");
    assert_eq!(shell.model.snapshot().settings_page, SettingsPage::Keys);
    assert_eq!(shell.text("settings-title"), "Keys");
    assert!(shell.has_class("settings-keys", "current"));
    assert!(!shell.has_class("settings-appearance", "current"));
    // The cards are those of the page in view.
    assert!(!shell.exists("settings-lights"));
    assert!(shell.exists("settings-identity"));

    shell.click("settings-appearance");
    assert!(shell.exists("settings-lights"));
}

#[test]
fn the_switcher_opens_settings_on_the_page_it_was_left_on() {
    let mut shell = Harness::new();
    shell
        .model
        .dispatch(Command::ShowSettingsPage(SettingsPage::Appearance));

    shell.click("switch-settings");
    assert_eq!(shell.model.snapshot().switcher.view, View::Settings);
    assert_eq!(shell.text("settings-title"), "Appearance");

    // The party stays lit in the switcher and a click on it goes back.
    shell.click("switch-party-1");
    assert!(shell.exists("left-panel"));
    assert!(!shell.exists("settings-nav"));
}

#[test]
fn picking_a_light_on_the_appearance_page_changes_the_window() {
    let mut shell = Harness::settings(SettingsPage::Appearance);
    assert!(shell.has_class("light-night", "current"));

    shell.click("light-moss");

    assert_eq!(shell.model.snapshot().light, LightId::Moss);
    assert!(shell.has_class("light-moss", "current"));
    assert!(!shell.has_class("light-night", "current"));
    let accent = shell
        .tree
        .get_element_by_id("brand-mark")
        .expect("the title bar has the brand mark")
        .color();
    assert_eq!(accent, Some(Tokens::for_light(LightId::Moss).accent));
}

#[test]
fn reduce_transparency_turns_the_blur_off_and_on_again() {
    let mut shell = Harness::settings(SettingsPage::Appearance);
    assert!(shell.model.snapshot().backdrop_blur);
    assert!(!shell.has_class("settings-reduce-transparency", "on"));

    shell.click("settings-reduce-transparency");
    assert!(!shell.model.snapshot().backdrop_blur);
    assert!(shell.has_class("settings-reduce-transparency", "on"));

    shell.click("settings-reduce-transparency");
    assert!(shell.model.snapshot().backdrop_blur);
    assert!(!shell.has_class("settings-reduce-transparency", "on"));
}

#[test]
fn settings_keeps_its_navigation_in_a_small_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

    let mut shell = Harness::settings(SettingsPage::Appearance);
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();

    let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);
    assert_eq!(
        shell.bounds("settings-nav"),
        (12.0, 52.0, 264.0, height - 64.0)
    );
    // The page takes the rest of the width; it scrolls, so a card keeps its
    // height.
    assert_eq!(
        shell.bounds("settings-lights"),
        (288.0, 160.0, width - 300.0, 432.0)
    );
}

// --- Settings: Voice and audio ---

#[test]
fn a_running_microphone_test_says_to_use_headphones_and_moves_nothing() {
    let mut state = fixtures::glass_settings(&Pictures::none(), SettingsPage::VoiceAndAudio);
    let mut shell = Harness::with(state.clone());
    let card = shell.bounds("settings-input");
    assert!(!shell.exists("voice-test-hint"));

    // The test is not in the reference of echo cancellation, so over
    // loudspeakers the microphone hears it again: the page says so, beside
    // the button, and the card stays where it was.
    state.voice.microphone_test = true;
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("voice-test-hint"),
        "You hear your microphone. Use headphones."
    );
    assert_eq!(shell.bounds("settings-input"), card);
}

#[test]
fn the_voice_page_sits_where_the_design_draws_it() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert_eq!(shell.text("settings-title"), "Voice and audio");

    // "Input" is as tall as its content; "Output" follows 12 px under it.
    assert_eq!(
        shell.bounds("settings-input"),
        (288.0, 160.0, 1140.0, 442.0)
    );
    assert_eq!(
        shell.bounds("settings-output"),
        (288.0, 614.0, 1140.0, 190.0)
    );
    // Two columns of 518 px with 48 px between them.
    assert_eq!(
        shell.bounds("voice-input-device"),
        (316.0, 280.0, 518.0, 42.0)
    );
    assert_eq!(shell.bounds("voice-meter"), (316.0, 392.0, 518.0, 44.0));
    assert_eq!(
        shell.bounds("voice-sensitivity"),
        (316.0, 532.0, 518.0, 16.0)
    );
    let (x, y, _, height) = shell.bounds("voice-mode-activity");
    assert_eq!((x, y, height), (882.0, 280.0, 70.0));
    let (x, _, width, _) = shell.bounds("voice-mode-push-to-talk");
    assert_eq!(x + width, 1400.0);

    assert_eq!(shell.text("voice-sensitivity-value"), "-36 dB");
    assert_eq!(shell.text("voice-output-volume-value"), "80%");
    assert!(shell.exists("voice-detected"));
}

#[test]
fn the_input_mode_cards_choose_how_the_microphone_opens() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert!(shell.has_class("voice-mode-activity", "current"));

    shell.click("voice-mode-push-to-talk");

    assert_eq!(
        shell.model.snapshot().voice.input_mode,
        InputMode::PushToTalk
    );
    assert!(shell.has_class("voice-mode-push-to-talk", "current"));
    assert!(!shell.has_class("voice-mode-activity", "current"));
}

#[test]
fn a_switch_row_turns_its_setting_on_and_off() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert!(shell.has_class("voice-noise-suppression", "on"));
    assert!(!shell.has_class("voice-automatic-gain", "on"));

    shell.click("voice-automatic-gain");
    shell.click("voice-noise-suppression");

    let voice = shell.model.snapshot().voice;
    assert!(voice.automatic_gain);
    assert!(!voice.noise_suppression);
    assert!(voice.echo_cancellation, "the row between them is untouched");
    assert!(shell.has_class("voice-automatic-gain", "on"));
    assert!(!shell.has_class("voice-noise-suppression", "on"));
}

#[test]
fn the_sensitivity_gates_the_meter_and_the_voice_mark() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);

    // Above the level of the fixture's microphone (-24 dB): nothing is sent.
    shell.model.sensitivity_signal().set(-12);
    shell.pass();

    assert_eq!(shell.model.snapshot().voice.sensitivity_db, -12);
    assert_eq!(shell.text("voice-sensitivity-value"), "-12 dB");
    assert!(!shell.exists("voice-detected"));

    shell.model.sensitivity_signal().set(-48);
    shell.pass();
    assert!(shell.exists("voice-detected"));
}

#[test]
fn a_press_on_a_slider_moves_its_value() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);

    // The middle of the sensitivity slider is half way from -60 dB to 0.
    shell.click("voice-sensitivity");
    let sensitivity = shell.model.snapshot().voice.sensitivity_db;
    assert!(
        (-32..=-28).contains(&sensitivity),
        "a press in the middle gave {sensitivity} dB"
    );
    assert_eq!(
        shell.text("voice-sensitivity-value"),
        format!("{sensitivity} dB")
    );

    shell.click("voice-output-volume");
    let volume = shell.model.snapshot().voice.output_volume;
    assert!(
        (48..=52).contains(&volume),
        "a press in the middle gave {volume}%"
    );
    assert_eq!(
        shell.text("voice-output-volume-value"),
        format!("{volume}%")
    );
}

#[test]
fn without_a_microphone_the_voice_page_says_so_and_dims_what_needs_one() {
    // The page of the fixture, on a machine that has speakers and no
    // microphone. The level the fixture carries stays in the state, to
    // show that the page draws none of it.
    let mut state = fixtures::glass_settings(&Pictures::none(), SettingsPage::VoiceAndAudio);
    state.voice.no_microphone = true;
    state.voice.input_device = VoiceSettings::no_microphone().to_owned();
    assert!(state.voice.voice_detected());
    let mut shell = Harness::with(state);

    // The field stands where the field of a device stands, and says that
    // there is none: its sign, its words, and no caret behind them.
    assert_eq!(
        shell.bounds("voice-input-device"),
        (316.0, 280.0, 518.0, 42.0)
    );
    assert_eq!(shell.text("voice-input-device-value"), "No microphone");
    assert!(shell.has_class("voice-input-device", "no-device"));
    let parts = shell
        .tree
        .get_element_by_id("voice-input-device")
        .expect("the field")
        .children()
        .len();
    assert_eq!(parts, 2, "a sign and the words");
    // A press on it opens no list.
    shell.click("voice-input-device");
    assert_eq!(shell.model.snapshot().open_list, None);
    assert!(!shell.exists("list-popup"));

    // What only a microphone gives is dimmed and takes no press: its
    // test, its level, the sensitivity. Everything stands where it stood.
    for part in ["voice-test-microphone", "voice-level", "voice-gate"] {
        assert!(shell.has_class(part, "inert"), "{part}");
    }
    assert_eq!(shell.bounds("voice-meter"), (316.0, 392.0, 518.0, 44.0));
    assert_eq!(
        shell.bounds("voice-sensitivity"),
        (316.0, 532.0, 518.0, 16.0)
    );
    assert!(
        !shell.exists("voice-detected"),
        "no voice without a microphone"
    );
    shell.click("voice-sensitivity");
    assert_eq!(shell.model.snapshot().voice.sensitivity_db, -36);
    assert_eq!(shell.text("voice-sensitivity-value"), "-36 dB");

    // What is kept for the day a microphone is there works as ever.
    assert!(!shell.has_class("voice-mode-activity", "inert"));
    shell.click("voice-mode-push-to-talk");
    shell.click("voice-noise-suppression");
    let voice = shell.model.snapshot().voice;
    assert_eq!(voice.input_mode, InputMode::PushToTalk);
    assert!(!voice.noise_suppression);

    // The output is not touched: its test, its volume, and its list.
    assert!(!shell.has_class("voice-test-output", "inert"));
    assert!(!shell.has_class("voice-output-device", "no-device"));
    shell.click("voice-output-volume");
    let volume = shell.model.snapshot().voice.output_volume;
    assert!((48..=52).contains(&volume), "{volume}%");
    shell.click("voice-output-device");
    assert_eq!(
        shell.model.snapshot().open_list.map(|list| list.field),
        Some(ListField::OutputDevice)
    );

    // With a microphone the page of the fixture has none of this.
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert!(!shell.exists("voice-input-device-value"));
    assert!(!shell.has_class("voice-input-device", "no-device"));
    for part in ["voice-test-microphone", "voice-level", "voice-gate"] {
        assert!(!shell.has_class(part, "inert"), "{part}");
    }
    shell.click("voice-input-device");
    assert_eq!(
        shell.model.snapshot().open_list.map(|list| list.field),
        Some(ListField::InputDevice)
    );
}

// --- Settings: App and notifications ---

#[test]
fn the_app_page_stands_in_two_columns_of_cards() {
    let mut shell = Harness::settings(SettingsPage::AppAndNotifications);
    assert_eq!(shell.text("settings-title"), "App and notifications");

    // Two columns of 564 px with 12 px between them; a card is as tall as
    // its settings.
    assert_eq!(
        shell.bounds("settings-notifications"),
        (288.0, 160.0, 564.0, 411.0)
    );
    assert_eq!(
        shell.bounds("settings-start-up"),
        (864.0, 160.0, 564.0, 267.0)
    );
    let (x, y, _, _) = shell.bounds("settings-diagnostics");
    assert_eq!((x, y), (864.0, 439.0));
    // No language to choose: the interface has one.
    assert!(!shell.exists("settings-language"));

    // A list is 200 x 44 at the end of its setting.
    assert_eq!(shell.bounds("app-sound"), (624.0, 431.0, 200.0, 44.0));
    assert_eq!(shell.text("app-build"), "Parties 0.8.0 \u{b7} protocol 2.0");
    // A client without an updater says nothing about updates.
    for gone in ["settings-updates", "app-check-now", "app-channel-beta"] {
        assert!(!shell.exists(gone), "{gone}");
    }
}

#[test]
fn the_sounds_have_a_volume_and_do_not_disturb_is_said_on_the_page() {
    let mut shell = Harness::settings(SettingsPage::AppAndNotifications);
    // The volume of the sounds: a slider at the end of its setting, under
    // the list of sounds, with the value beside it.
    let (x, y, width, _) = shell.bounds("app-sound-volume-row");
    let (list_x, list_y, list_width, list_height) = shell.bounds("app-sound");
    assert_eq!((x, width), (316.0, 508.0));
    assert_eq!(y, list_y + list_height + 32.0);
    let (slider_x, _, slider_width, _) = shell.bounds("app-sound-volume");
    assert!(slider_x >= list_x && slider_x + slider_width <= list_x + list_width);
    assert_eq!(shell.text("app-sound-volume-value"), "100%");
    shell.model.sound_volume_signal().set(40);
    shell.pass();
    assert_eq!(shell.model.app().sound_volume, 40);
    // The list of sounds has "Off".
    shell.click("app-sound");
    shell.pass();
    assert_eq!(
        shell
            .model
            .snapshot()
            .open_list
            .map(|list| list.options.len()),
        Some(2)
    );
    assert!(
        shell
            .tree
            .get_element_by_id("settings-notifications-hint")
            .is_none()
    );

    // "Do not disturb", chosen in the presence menu, is said under the
    // title of the card.
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.settings_page = SettingsPage::AppAndNotifications;
    state.switcher.view = View::Settings;
    state.app.do_not_disturb = true;
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("settings-notifications-hint"),
        "Do not disturb is on: no sounds or notices of others."
    );
}

#[test]
fn every_app_switch_follows_a_click_on_its_row() {
    let mut shell = Harness::settings(SettingsPage::AppAndNotifications);
    for switch in [
        AppSwitch::NotifyMentions,
        AppSwitch::NotifyRoomJoins,
        AppSwitch::NotifyStreams,
        AppSwitch::StartWithSystem,
        AppSwitch::StartMinimised,
        AppSwitch::CloseToTray,
        AppSwitch::DiagnosticsOverlay,
    ] {
        let id = format!("app-{}", switch.slug());
        let was = shell.model.snapshot().app.is_on(switch);
        assert_eq!(shell.has_class(&id, "on"), was, "{id} before the click");

        shell.click(&id);

        assert_eq!(shell.model.snapshot().app.is_on(switch), !was, "{id}");
        assert_eq!(shell.has_class(&id, "on"), !was, "{id} after the click");
    }
}

// --- Settings: Video and sharing ---

#[test]
fn the_video_page_sits_where_the_design_draws_it() {
    let mut shell = Harness::settings(SettingsPage::VideoAndSharing);
    assert_eq!(shell.text("settings-title"), "Video and sharing");

    // The preview is as tall as the three lists and the line next to it.
    assert_eq!(
        shell.bounds("settings-camera"),
        (288.0, 160.0, 1140.0, 394.0)
    );
    assert_eq!(shell.bounds("video-preview"), (316.0, 227.0, 518.0, 299.0));
    assert_eq!(shell.bounds("video-camera"), (882.0, 252.0, 518.0, 44.0));
    let (x, y, width, _) = shell.bounds("settings-sharing");
    assert_eq!((x, y, width), (288.0, 566.0, 1140.0));
    // The four codecs share the left column; the frame rate list is 160 px.
    let (x, _, _, height) = shell.bounds("video-codec-automatic");
    assert_eq!((x, height), (316.0, 44.0));
    let (x, _, width, _) = shell.bounds("video-codec-h264");
    assert_eq!(x + width, 834.0);
    let (x, _, width, _) = shell.bounds("video-share-frame-rate");
    assert_eq!((x, width), (1240.0, 160.0));
    assert_eq!(shell.text("video-bitrate-value"), "8 Mbps");
}

/// A window with a camera preview is at rest between two pictures of the
/// camera: nothing of the window asks for frames at the rate of its
/// display. Each picture wakes the window by itself (it is the toolkit's
/// streaming picture), and no pass of the window's components runs for
/// it: a preview of 30 pictures a second once had a window of 144 Hz draw
/// 144 times a second.
#[test]
fn a_camera_preview_leaves_the_window_at_rest_between_its_pictures() {
    // The preview is on from the start: a press would leave the toolkit
    // waiting for a second one, which is a frame of its own.
    let mut state = fixtures::glass_settings(&Pictures::none(), SettingsPage::VideoAndSharing);
    state.video.camera_preview = true;
    let mut shell = Harness::moving(state);
    let (width, height) = (320_u32, 180_u32);
    let len = (width * height * 3 / 2) as usize;
    // The picture as the driver makes it (`live::video::Surface`).
    let picture = StreamingImage::new_nv12(vec![128; len], width, height);
    shell
        .model
        .set_camera_preview_surface(Some(picture.image_data()));
    shell.settle();
    assert!(shell.exists("video-preview-live"));
    let wants_a_pass =
        |shell: &Harness| shell.tree.needs_redraw() || shell.tree.has_active_timeline();
    assert!(!wants_a_pass(&shell));

    // One second on a display of 144 Hz, with a camera of 30 pictures a
    // second: the pictures change the picture on show and nothing else.
    let mut pictures = 0_u32;
    for refresh in 0..144_u32 {
        if refresh * 30 / 144 >= pictures {
            picture.set_nv12(vec![(pictures % 200) as u8; len]);
            pictures += 1;
        }
        assert!(!wants_a_pass(&shell), "no pass of the window for a picture");
    }
    assert_eq!(pictures, 30);
    assert_eq!(picture.version(), 30);
    assert!(
        picture.image_data().requires_continuous_redraw(),
        "the toolkit draws each new picture"
    );
}

#[test]
fn the_preview_button_starts_and_stops_the_camera_preview() {
    let mut shell = Harness::settings(SettingsPage::VideoAndSharing);
    assert_eq!(shell.text("video-preview-state"), "Preview is off");

    // On, and no picture yet: the box says that the camera is starting.
    shell.click("video-preview-toggle");
    assert!(shell.model.snapshot().video.camera_preview);
    assert_eq!(shell.text("video-preview-state"), "Starting the camera");
    assert!(shell.has_class("video-preview", "on"));
    assert!(!shell.exists("video-preview-live"));
    let place = shell.bounds("video-preview");

    // The camera delivers: its picture fills the box, which stays where
    // it was, and the button lies over the lower edge of the picture.
    let (width, height) = (320, 180);
    let luma = width * height;
    shell.model.set_camera_preview_surface(Some(
        StreamingImage::new_nv12(vec![128; luma + luma / 2], width as u32, height as u32)
            .image_data(),
    ));
    shell.pass();
    assert_eq!(shell.bounds("video-preview"), place);
    assert_eq!(shell.bounds("video-preview-live"), place);
    assert!(shell.has_class("video-preview", "on"));
    assert!(!shell.exists("video-preview-state"));
    let (_, y, _, button) = shell.bounds("video-preview-toggle");
    assert_eq!(y + button + 12.0, place.1 + place.3);

    // Off: the picture is not drawn any more, though the model still
    // holds it until its owner takes it away.
    shell.click("video-preview-toggle");
    assert!(!shell.model.snapshot().video.camera_preview);
    assert!(!shell.has_class("video-preview", "on"));
    assert!(!shell.exists("video-preview-live"));
    assert_eq!(shell.text("video-preview-state"), "Preview is off");
    assert_eq!(shell.bounds("video-preview"), place);
}

#[test]
fn the_test_of_the_microphone_shows_that_it_runs() {
    let mut shell = Harness::settings(SettingsPage::VoiceAndAudio);
    assert!(!shell.has_class("voice-test-microphone", "on"));
    let place = shell.bounds("voice-test-output");

    shell.click("voice-test-microphone");
    assert!(shell.model.snapshot().voice.microphone_test);
    assert!(shell.has_class("voice-test-microphone", "on"));

    shell.click("voice-test-microphone");
    assert!(!shell.model.snapshot().voice.microphone_test);
    assert!(!shell.has_class("voice-test-microphone", "on"));

    // The test sound: its button says so while the sound plays, and
    // stands where it stood.
    assert!(!shell.has_class("voice-test-output", "on"));
    let mut state = shell.model.snapshot();
    state.voice.output_test = true;
    shell.model.apply(state);
    shell.pass();
    assert!(shell.has_class("voice-test-output", "on"));
    let (x, y, width, height) = shell.bounds("voice-test-output");
    assert_eq!(
        (x + width, y, height),
        (place.0 + place.2, place.1, place.3)
    );
}

#[test]
fn the_sharing_defaults_follow_their_controls() {
    let mut shell = Harness::settings(SettingsPage::VideoAndSharing);
    assert!(shell.has_class("video-codec-automatic", "current"));
    assert!(shell.has_class("video-share-audio", "on"));

    shell.click("video-codec-av1");
    shell.click("video-share-audio");
    shell.model.share_bitrate_signal().set(14);
    shell.pass();

    let video = shell.model.snapshot().video;
    assert_eq!(video.codec, CodecChoice::Av1);
    assert!(!video.share_audio);
    assert_eq!(video.share_bitrate_mbps, 14);
    assert!(shell.has_class("video-codec-av1", "current"));
    assert!(!shell.has_class("video-codec-automatic", "current"));
    assert!(!shell.has_class("video-share-audio", "on"));
    assert_eq!(shell.text("video-bitrate-value"), "14 Mbps");
}

#[test]
fn the_bitrate_says_what_the_roles_allow_when_the_slider_reaches_above_it() {
    let mut shell = Harness::settings(SettingsPage::VideoAndSharing);
    assert_eq!(
        shell.text("video-bitrate-hint"),
        "Average. Lowered automatically on a weak connection."
    );

    let mut state = fixtures::glass_shell(&Pictures::none());
    state.settings_page = SettingsPage::VideoAndSharing;
    state.switcher.view = View::Settings;
    state.video.share_bitrate_limit_mbps = Some(8);
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("video-bitrate-hint"),
        "Average. Your roles allow up to 8 Mbps."
    );
    // The line stays inside its card.
    let (x, _, width, _) = shell.bounds("video-bitrate-hint");
    let (card_x, _, card_width, _) = shell.bounds("settings-sharing");
    assert!(x + width <= card_x + card_width - 28.0, "{x} {width}");
    // A bitrate the roles allow is the one that is sent.
    assert_eq!(shell.text("video-bitrate-value"), "8 Mbps");
    let (short_x, _, short_width, _) = shell.bounds("video-bitrate-value");

    // Set above what the roles allow, the value says what is sent of it.
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.settings_page = SettingsPage::VideoAndSharing;
    state.switcher.view = View::Settings;
    state.video.share_bitrate_mbps = 20;
    state.video.share_bitrate_limit_mbps = Some(8);
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("video-bitrate-value"),
        "20 Mbps set, 8 Mbps sent"
    );
    // And the line under it says the limit in words.
    assert_eq!(
        shell.text("video-bitrate-hint"),
        "Your roles allow 8 Mbps; you asked for 20 Mbps."
    );
    // With the height the roles allow, which nothing else on the page
    // says; without a limit of the height no number stands for it.
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.settings_page = SettingsPage::VideoAndSharing;
    state.switcher.view = View::Settings;
    state.video.share_bitrate_mbps = 20;
    state.video.share_bitrate_limit_mbps = Some(8);
    state.video.share_height_limit = Some(1080);
    let mut limited = Harness::with(state.clone());
    assert_eq!(
        limited.text("video-bitrate-hint"),
        "Your roles allow 8 Mbps and 1080p; you asked for 20 Mbps."
    );
    let (hint_x, _, hint_width, _) = limited.bounds("video-bitrate-hint");
    let (card_x, _, card_width, _) = limited.bounds("settings-sharing");
    assert!(
        hint_x + hint_width <= card_x + card_width - 28.0,
        "{hint_x} {hint_width}"
    );
    state.video.share_bitrate_mbps = 6;
    let mut limited = Harness::with(state.clone());
    assert_eq!(
        limited.text("video-bitrate-hint"),
        "Average. Your roles allow up to 8 Mbps and 1080p."
    );
    state.video.share_bitrate_limit_mbps = None;
    let mut limited = Harness::with(state);
    assert_eq!(
        limited.text("video-bitrate-hint"),
        "Average. Your roles allow pictures up to 1080p."
    );
    // The longer value ends where the short one does, at the end of its
    // row, and leaves the label of the row its room.
    let (x, _, width, _) = shell.bounds("video-bitrate-value");
    let (slider_x, _, slider_width, _) = shell.bounds("video-bitrate");
    assert!(
        (x + width - (short_x + short_width)).abs() < 0.5,
        "{x} {width}, the short one {short_x} {short_width}"
    );
    assert!(
        x >= slider_x + slider_width / 3.0 && x + width <= slider_x + slider_width + 0.5,
        "{x} {width} in a row of {slider_x} {slider_width}"
    );
}

// --- Settings: Hotkeys ---

#[test]
fn the_hotkeys_page_lists_every_action_with_its_state() {
    let mut shell = Harness::settings(SettingsPage::Hotkeys);
    assert_eq!(shell.text("settings-title"), "Hotkeys");

    // Eight shortcuts, 200 px fields at the right edge of the card.
    for action in HotkeyAction::ALL {
        let id = format!("hotkey-{}", action.slug());
        let (x, _, width, height) = shell.bounds(&id);
        assert_eq!((x, width, height), (1200.0, 200.0, 36.0), "{id}");
    }
    assert_eq!(shell.text("hotkey-push-to-talk-keys"), "Mouse 4");
    assert_eq!(
        shell.text("hotkey-share-active-window-keys"),
        "Ctrl + Shift + E"
    );
    assert_eq!(shell.text("hotkey-push-to-mute-keys"), "Add shortcut");
    // The camera shortcut is being captured, as the frame draws it.
    assert!(shell.has_class("hotkey-toggle-camera", "capturing"));
    assert_eq!(shell.text("hotkey-toggle-camera-keys"), "Press keys");
    // The mute shortcut is taken by another application: a notice under it.
    let (x, y, width, height) = shell.bounds("hotkey-toggle-mute-conflict");
    let (_, row_y, _, row_height) = shell.bounds("hotkey-toggle-mute");
    assert_eq!((x, width, height), (316.0, 1084.0, 38.0));
    assert_eq!(y, row_y + row_height + 9.0);
    assert!(!shell.exists("hotkey-toggle-deafen-conflict"));
}

#[test]
fn a_click_on_a_shortcut_captures_it_and_a_second_click_stops() {
    let mut shell = Harness::settings(SettingsPage::Hotkeys);

    // Capturing moves to the shortcut that was clicked: one at a time.
    shell.click("hotkey-toggle-deafen");
    assert_eq!(
        shell.model.snapshot().hotkeys.capturing,
        Some(HotkeyAction::ToggleDeafen)
    );
    assert!(shell.has_class("hotkey-toggle-deafen", "capturing"));
    assert!(!shell.has_class("hotkey-toggle-camera", "capturing"));

    shell.click("hotkey-toggle-deafen");
    assert_eq!(shell.model.snapshot().hotkeys.capturing, None);
    assert_eq!(shell.text("hotkey-toggle-deafen-keys"), "Ctrl + Shift + D");

    // "Change" in the notice starts a capture for its shortcut.
    shell.click("hotkey-toggle-mute-change");
    assert_eq!(
        shell.model.snapshot().hotkeys.capturing,
        Some(HotkeyAction::ToggleMute)
    );
}

#[test]
fn a_new_shortcut_and_a_reset_reach_the_page() {
    let mut shell = Harness::settings(SettingsPage::Hotkeys);

    // The core reports the keys the user pressed.
    shell.model.dispatch(Command::SetHotkey(
        HotkeyAction::ToggleCamera,
        Some(KeyChord::new([
            KeyName::Ctrl,
            KeyName::Shift,
            KeyName::Printed('C'),
        ])),
    ));
    shell.pass();
    assert_eq!(shell.text("hotkey-toggle-camera-keys"), "Ctrl + Shift + C");
    assert!(!shell.has_class("hotkey-toggle-camera", "capturing"));

    shell.click("hotkeys-reset");
    assert_eq!(shell.text("hotkey-toggle-camera-keys"), "Add shortcut");
    // The defaults know of no conflict: the notice is gone.
    assert!(!shell.exists("hotkey-toggle-mute-conflict"));
}

#[test]
fn shortcuts_the_system_holds_back_say_so_above_them() {
    let mut shell = Harness::settings(SettingsPage::Hotkeys);
    assert!(!shell.exists("hotkeys-held-back"));
    shell.model.dispatch(Command::SetHotkeysHeldBack(true));
    shell.pass();
    let (x, y, width, height) = shell.bounds("hotkeys-held-back");
    assert_eq!((x, width, height), (316.0, 1084.0, 38.0));
    let (_, first, ..) = shell.bounds("hotkey-push-to-talk");
    assert_eq!(first, y + height + 10.0);

    // The button asks the system; the note goes when the shell says so.
    shell.click("hotkeys-allow");
    assert!(!shell.exists("hotkeys-held-back"));
}

#[test]
fn a_shortcut_can_be_unset_and_a_clash_is_asked_on_the_page() {
    let mut shell = Harness::settings(SettingsPage::Hotkeys);
    // The cross stands before a field that has keys, and takes them away.
    let (x, _, width, _) = shell.bounds("hotkey-toggle-deafen-unset");
    assert!(x + width <= 1200.0, "before the field");
    assert!(
        !shell.exists("hotkey-push-to-mute-unset"),
        "nothing to take"
    );
    shell.click("hotkey-toggle-deafen-unset");
    assert_eq!(shell.text("hotkey-toggle-deafen-keys"), "Add shortcut");
    assert!(!shell.exists("hotkey-toggle-deafen-unset"));

    // Keys captured for the camera are the shortcut of mute: the page asks
    // which of the two keeps them.
    shell.model.dispatch(Command::HotkeyClash {
        action: HotkeyAction::ToggleCamera,
        holder: HotkeyAction::ToggleMute,
        keys: KeyChord::new([KeyName::Ctrl, KeyName::Shift, KeyName::Printed('M')]),
    });
    shell.pass();
    assert!(!shell.has_class("hotkey-toggle-camera", "capturing"));
    assert_eq!(
        shell.text("hotkey-clash-text"),
        "Ctrl + Shift + M is the shortcut of Toggle mute. Which keeps it?"
    );
    let (_, y, _, _) = shell.bounds("hotkey-toggle-camera-clash");
    let (_, row_y, _, row_height) = shell.bounds("hotkey-toggle-camera");
    assert_eq!(y, row_y + row_height + 9.0);
    assert!(shell.exists("hotkey-clash-old"));
    shell.click("hotkey-clash-new");
    assert!(!shell.exists("hotkey-toggle-camera-clash"));
    assert_eq!(
        shell.model.snapshot().hotkeys.clash,
        None,
        "the answer closes the question"
    );
    // The fixture keeps the keys as the shell does: moved, not shared.
    assert_eq!(shell.text("hotkey-toggle-camera-keys"), "Ctrl + Shift + M");
    assert_eq!(shell.text("hotkey-toggle-mute-keys"), "Add shortcut");
}

// --- Settings: Profile and Keys ---

#[test]
fn the_profile_page_shows_the_picture_and_the_names() {
    let mut shell = Harness::settings(SettingsPage::Profile);
    assert_eq!(shell.text("settings-title"), "Profile");

    assert_eq!(
        shell.bounds("settings-picture"),
        (288.0, 160.0, 1140.0, 128.0)
    );
    let (x, y, width, _) = shell.bounds("settings-name");
    assert_eq!((x, y, width), (288.0, 300.0, 1140.0));
    let (x, _, width, height) = shell.bounds("profile-display-name");
    assert_eq!((x, width, height), (316.0, 518.0, 44.0));
    let (x, _, width, height) = shell.bounds("profile-party-names");
    assert_eq!((x, width, height), (882.0, 518.0, 97.0));

    // A nickname is shown where a party has one, the display name elsewhere.
    assert_eq!(shell.text("profile-party-1-name"), "tuxick@night");
    assert_eq!(shell.text("profile-party-2-name"), "tuxick");
    // The fixture of the tests has no pictures: nothing to remove.
    assert!(shell.exists("profile-no-picture"));
    assert!(!shell.exists("profile-remove-picture"));
}

#[test]
fn committing_the_display_name_renames_the_user_everywhere() {
    let mut shell = Harness::settings(SettingsPage::Profile);

    shell.model.display_name_signal().set("  Tux ".to_owned());
    shell.model.dispatch(Command::CommitDisplayName);
    shell.pass();

    let state = shell.model.snapshot();
    assert_eq!(state.me.name, "Tux");
    assert_eq!(state.profile.display_name, "Tux");
    let listed = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .find(|member| member.user == USER_TUXICK)
        .expect("the fixture lists the user among the members");
    assert_eq!(listed.name, "Tux");
    // The party without a nickname follows; the nickname stays.
    assert_eq!(shell.text("profile-party-2-name"), "Tux");
    assert_eq!(shell.text("profile-party-1-name"), "tuxick@night");

    // An empty field is not a name.
    shell.model.display_name_signal().set("   ".to_owned());
    shell.model.dispatch(Command::CommitDisplayName);
    shell.pass();
    let state = shell.model.snapshot();
    assert_eq!(state.me.name, "Tux");
    assert_eq!(state.profile.display_name, "Tux");
}

#[test]
fn removing_the_picture_leaves_the_initials() {
    let mut state = fixtures::glass_settings(&Pictures::none(), SettingsPage::Profile);
    state.profile.picture = Some("256 \u{d7} 256, JPEG, 41 KB".to_owned());
    let mut shell = Harness::with(state);
    assert_eq!(
        shell.text("profile-picture-file"),
        "256 \u{d7} 256, JPEG, 41 KB"
    );

    shell.click("profile-remove-picture");

    assert_eq!(shell.model.snapshot().profile.picture, None);
    assert!(shell.exists("profile-no-picture"));
    assert!(!shell.exists("profile-remove-picture"));
}

#[test]
fn the_keys_page_lists_the_keys_and_keeps_the_last_one() {
    let mut shell = Harness::settings(SettingsPage::Keys);
    assert_eq!(shell.text("settings-title"), "Keys");
    assert_eq!(shell.text("keys-fingerprint"), "5E:7A:91:C2:4D:3F:08:B1");
    assert_eq!(shell.text("keys-storage"), "Signed in with a hardware key");

    let (x, y, width, _) = shell.bounds("settings-identity");
    assert_eq!((x, y, width), (288.0, 160.0, 1140.0));
    // Three keys of 60 px with a hairline between them.
    let (x, _, width, height) = shell.bounds("keys-list");
    assert_eq!((x, width, height), (316.0, 518.0, 182.0));

    shell.click("key-2-remove");
    assert!(!shell.exists("key-2"));
    shell.click("key-1-remove");
    assert!(!shell.exists("key-1"));
    // The only key left stays, however often its button is pressed.
    shell.click("key-3-remove");
    assert!(shell.exists("key-3"));
    assert_eq!(shell.model.snapshot().keys.keys.len(), 1);
}

#[test]
fn the_keys_page_draws_no_switch_that_does_nothing() {
    // "Always ask for a hardware key" could not mean what it said: an
    // identity on a hardware key asks for it whatever the switch says,
    // and no other identity has one to ask. It is gone, and what is
    // left of its column is the notice.
    let mut shell = Harness::settings(SettingsPage::Keys);
    assert!(shell.exists("settings-keys"));
    assert!(!shell.exists("keys-always-hardware-key"));
}

#[test]
fn every_settings_page_has_cards() {
    for page in SettingsPage::ALL {
        let mut shell = Harness::settings(page);
        let cards = shell
            .tree
            .get_element_by_id("settings-page")
            .expect("Settings has its page")
            .children()
            .len();
        assert!(cards >= 2, "{page:?} has a header and at least one card");
    }
}

// --- The voice room ---

#[test]
fn the_voice_room_fills_the_middle_panel_with_tiles() {
    let mut shell = Harness::room();

    // The room takes the place of the chat, between the same side panels.
    assert_eq!(shell.bounds("room-panel"), (288.0, 52.0, 864.0, 836.0));
    assert!(!shell.exists("chat-panel"));
    assert_eq!(shell.text("room-title"), "General");
    // No text channel is marked while the room is in view.
    assert!(!shell.has_class("channel-2", "selected-channel"));

    // Three columns, 12 px apart, 16 px inside the panel; two equal rows.
    let (speaker_x, speaker_y, column, row) = shell.bounds("stage-person-2");
    assert_eq!((speaker_x, speaker_y), (304.0, 120.0));
    assert!(close(column, (832.0 - 24.0) / 3.0), "column {column}");
    assert!(close(row, (836.0 - 52.0 - 32.0 - 12.0) / 2.0), "row {row}");
    assert!(shell.has_class("stage-person-2", "speaking"));
    // The stream takes two columns next to the speaker and stands in for
    // its owner, who has no tile.
    let (x, y, width, height) = shell.bounds("stage-stream-4");
    assert!(
        all_close(
            &[x, y, width, height],
            &[
                speaker_x + column + 12.0,
                speaker_y,
                2.0 * column + 12.0,
                row
            ]
        ),
        "the stream tile is at {x}, {y}, {width} x {height}"
    );
    assert!(!shell.exists("stage-person-4"));
    // The others stand under them, in the order of the room.
    let mut x = speaker_x;
    for user in [1, 3, 5] {
        let (tile_x, tile_y, tile_width, _) = shell.bounds(&format!("stage-person-{user}"));
        assert!(
            all_close(
                &[tile_x, tile_y, tile_width],
                &[x, speaker_y + row + 12.0, column]
            ),
            "the tile of {user} is at {tile_x}, {tile_y}, {tile_width} wide"
        );
        x += column + 12.0;
    }
}

#[test]
fn the_room_row_and_the_chat_button_switch_the_middle_panel() {
    let mut shell = Harness::new();
    assert!(shell.exists("chat-panel"));

    // A click on the room the user is in shows it.
    shell.click("room-1");
    assert_eq!(shell.model.snapshot().center, CenterView::Room);
    assert!(shell.exists("room-panel"));
    assert!(!shell.exists("chat-panel"));

    // The chat button of the room header goes back to the channel.
    shell.click("room-chat");
    assert_eq!(shell.model.snapshot().center, CenterView::Chat);
    assert_eq!(shell.text("chat-title"), "clips-and-links");

    // So does a text channel; and joining another room shows that room.
    shell.click("room-1");
    shell.click("channel-3");
    assert!(shell.exists("chat-panel"));
    shell.click("room-2");
    assert_eq!(shell.text("room-title"), "Late night");
    assert!(shell.exists("stage-person-1"));

    // Leaving the room leaves its view.
    shell.click("leave-button");
    assert_eq!(shell.model.snapshot().center, CenterView::Chat);
    assert!(shell.exists("chat-panel"));
}

#[test]
fn the_room_holds_at_the_smallest_supported_window() {
    use parties_ui::theme::metrics::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};

    let mut shell = Harness::room();
    shell.tree.resize(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT);
    shell.pass();

    let (width, height) = (WINDOW_MIN_WIDTH as f32, WINDOW_MIN_HEIGHT as f32);
    let panel = width - 576.0;
    assert_eq!(
        shell.bounds("room-panel"),
        (288.0, 52.0, panel, height - 64.0)
    );
    // The tiles keep their three columns and stay inside the panel.
    let (x, _, column, _) = shell.bounds("stage-person-2");
    assert_eq!(x, 304.0);
    assert!(
        close(column, (panel - 32.0 - 24.0) / 3.0),
        "column {column}"
    );
    let (x, y, tile_width, tile_height) = shell.bounds("stage-person-5");
    assert!(close(x + tile_width, 288.0 + panel - 16.0));
    assert!(close(y + tile_height, height - 12.0 - 16.0));
}

// --- Watching a stream ---

#[test]
fn a_watched_stream_fills_the_panel_above_a_strip_of_people() {
    let mut shell = Harness::stream();

    // The members panel is closed in this frame: the room reaches the edge.
    assert_eq!(shell.bounds("room-panel"), (288.0, 52.0, 1140.0, 836.0));
    // The stream, then 12 px, then a strip of 116 px, 16 px inside the panel.
    assert_eq!(shell.bounds("stream-view"), (304.0, 120.0, 1108.0, 624.0));
    assert_eq!(shell.text("stream-view-owner"), "ivan");
    // Everyone but the one who shares, the speaker first, in four equal
    // tiles.
    let mut x = 304.0;
    for user in [2, 1, 3, 5] {
        let (tile_x, tile_y, width, height) = shell.bounds(&format!("strip-person-{user}"));
        assert_eq!((tile_x, tile_y, width, height), (x, 756.0, 268.0, 116.0));
        x += 268.0 + 12.0;
    }
    assert!(!shell.exists("strip-person-4"));
    assert!(shell.has_class("strip-person-2", "speaking"));
    // The tiles of the room are not built while a stream is watched.
    assert!(!shell.exists("stage-stream-4"));

    // The bar lies along the bottom of the picture, 12 px inside it.
    let (x, y, width, height) = shell.bounds("stream-bar");
    assert_eq!((x, width, height), (316.0, 1084.0, 46.0));
    assert_eq!(y + height, 120.0 + 624.0 - 12.0);
    assert_eq!(shell.text("stream-volume-value"), "70%");
}

#[test]
fn watch_opens_the_stream_and_the_room_row_goes_back_to_the_tiles() {
    let mut shell = Harness::room();
    assert!(!shell.exists("stream-view"));

    shell.click("stage-stream-4-watch");
    let view = shell
        .model
        .snapshot()
        .stream_view
        .expect("a stream is watched");
    assert_eq!(view.owner.0, 4);
    assert!(shell.exists("stream-view"));
    // A stream opens without its diagnostics.
    assert!(!shell.exists("stream-diagnostics"));

    // The room the user is in, clicked while it is in view: back to tiles.
    shell.click("room-1");
    assert_eq!(shell.model.snapshot().stream_view, None);
    assert!(shell.exists("stage-stream-4"));
    assert!(!shell.exists("stream-view"));

    // The corner button of the tile opens the stream as well; leaving the
    // room ends the watching.
    shell.click("stage-stream-4-expand");
    assert!(shell.exists("stream-view"));
    shell.click("leave-button");
    assert_eq!(shell.model.snapshot().stream_view, None);
}

#[test]
fn the_diagnostics_card_and_the_volume_follow_their_controls() {
    let mut shell = Harness::stream();
    assert!(shell.exists("stream-diagnostics"));
    assert!(shell.has_class("stream-diagnostics-toggle", "on"));

    shell.click("stream-diagnostics-close");
    assert!(!shell.exists("stream-diagnostics"));
    assert!(!shell.has_class("stream-diagnostics-toggle", "on"));

    shell.click("stream-diagnostics-toggle");
    assert!(shell.exists("stream-diagnostics"));

    shell.model.stream_volume_signal().set(30);
    shell.pass();
    assert_eq!(shell.text("stream-volume-value"), "30%");
    assert_eq!(
        shell.model.snapshot().stream_view.map(|view| view.volume),
        Some(30)
    );
    // The slider goes up to twice the sound as it was sent, as a voice's.
    shell.model.stream_volume_signal().set(180);
    shell.pass();
    assert_eq!(shell.text("stream-volume-value"), "180%");
}

#[test]
fn the_speaker_of_the_stream_bar_mutes_the_stream_and_a_silent_stream_has_it_dimmed() {
    let mut shell = Harness::stream();
    // The stream has sound: its speaker is a button, its slider is live.
    assert!(shell.exists("stream-mute") && shell.exists("stream-volume"));
    assert!(!shell.has_class("stream-sound", "inert"));
    assert!(!shell.has_class("stream-mute", "on"));

    shell.click("stream-mute");
    assert!(shell.has_class("stream-mute", "on"));
    assert_eq!(
        shell.model.snapshot().stream_view.map(|view| view.muted),
        Some(true)
    );
    // Muted, the slider keeps what it stands at.
    assert_eq!(shell.text("stream-volume-value"), "70%");
    shell.click("stream-mute");
    assert!(!shell.has_class("stream-mute", "on"));
    assert_eq!(
        shell.model.snapshot().stream_view.map(|view| view.muted),
        Some(false)
    );

    // A stream without sound the user hears: the three are dimmed, and a
    // click on the speaker changes nothing.
    let mut state = fixtures::glass_stream(&Pictures::none());
    if let Some(view) = &mut state.stream_view {
        view.has_sound = false;
    }
    let mut silent = Harness::with(state);
    assert!(silent.has_class("stream-sound", "inert"));
    silent.click("stream-mute");
    assert_eq!(
        silent.model.snapshot().stream_view.map(|view| view.muted),
        Some(false)
    );
    assert!(!silent.has_class("stream-mute", "on"));
}

#[test]
fn the_tile_of_a_stream_with_sound_says_so() {
    // The room of the fixture has ivan's screen; with sound it carries a
    // speaker next to its format, without it none.
    let mut shell = Harness::room();
    assert!(shell.exists("stage-stream-4"));
    assert!(!shell.exists("stage-stream-4-sound"));

    let mut state = fixtures::glass_room(&Pictures::none());
    for room in &mut state.voice_rooms {
        for stream in &mut room.streams {
            stream.sound = true;
        }
    }
    let mut shell = Harness::with(state);
    assert!(shell.exists("stage-stream-4-sound"));
    // The same in the grid of several streams.
    let mut state = fixtures::glass_streams(&Pictures::none());
    for room in &mut state.voice_rooms {
        for stream in &mut room.streams {
            stream.sound = stream.owner.0 == 4;
        }
    }
    let mut shell = Harness::with(state);
    assert!(shell.exists("stage-stream-4-sound"));
    assert!(!shell.exists("stage-stream-2-sound"));
}

// --- The join dialog ---

#[test]
fn the_join_dialog_sits_in_the_middle_over_a_scrim() {
    let mut shell = Harness::join();

    // 500 wide and as high as what it shows, centred across the window
    // and 20 px above its middle.
    assert_eq!(shell.bounds("join-dialog"), JOIN_DIALOG);
    // The scrim that closes the dialog starts under the title bar, which
    // stays in reach.
    let (_, y, width, _) = shell.bounds("dialog-scrim");
    assert_eq!((y, width), (52.0, 1440.0));
    assert!(shell.exists("window-close"));

    // One field for the code, as wide as the dialog inside its padding,
    // and none for an address: the code holds it.
    assert_eq!(shell.bounds("join-code"), (494.0, 337.0, 452.0, 40.0));
    assert!(!shell.exists("join-address"));
    assert!(shell.exists("join-name"));
    let (_, name_y, name_width, _) = shell.bounds("join-name");
    assert_eq!(name_width, 452.0);
    assert!(name_y > 337.0 + 40.0);

    // What the code holds, and under it what the party answered: its
    // name, once it did.
    assert_eq!(
        shell.text("join-leads"),
        "Leads to the party at night.example.org:7800"
    );
    assert_eq!(
        shell.text("join-key"),
        "The code names the party's key: a server with another key is refused."
    );
    assert_eq!(shell.text("join-server"), "Night Shift \u{b7} 12 online");
    let (_, leads_y, _, _) = shell.bounds("join-leads");
    let (_, key_y, _, _) = shell.bounds("join-key");
    let (_, server_y, _, _) = shell.bounds("join-server");
    assert!(leads_y > 377.0 && key_y > leads_y && server_y > key_y);
    for absent in [
        "join-hint",
        "join-invalid",
        "join-address-only",
        "join-error",
        "join-unverified",
    ] {
        assert!(!shell.exists(absent), "{absent}");
    }
    // The buttons end at the dialog's padding.
    let (_, y, _, height) = shell.bounds("join-dialog");
    let (_, continue_y, _, continue_height) = shell.bounds("join-continue");
    assert_eq!(continue_y + continue_height, y + height - 24.0);
}

/// Where the join dialog of the design stands: a whole code, and the
/// party's answer.
const JOIN_DIALOG: (f32, f32, f32, f32) = (470.0, 225.0, 500.0, 410.0);

/// The padding of the join dialog, and the spaces of its column: between
/// the field of the code and what it holds, above the line of the party
/// and above a refusal, from the last of those to the field of the name
/// (a space, the label and a space), from that field to the line about
/// codes, and from it to the buttons.
const JOIN_PADDING: f32 = 24.0;
const JOIN_GAPS: [f32; 6] = [10.0, 8.0, 36.0, 18.0, 20.0, JOIN_PADDING];

/// Checks that the join dialog in `shell` is as high as what it shows: it
/// is centred as the layer puts a dialog, every part of it lies inside it,
/// and from the field of the code down each part follows the one above it
/// after the space the design gives them, with nothing kept for a part
/// that is not there. Returns the dialog's height.
fn join_dialog_fits(shell: &mut Harness) -> f32 {
    let (x, y, width, height) = shell.bounds("join-dialog");
    assert_eq!(width, 500.0);
    assert_eq!(x, (1440.0 - width) / 2.0);
    assert_eq!(y, ((900.0 - height) / 2.0 - 20.0).round());

    // The parts from top to bottom, with the space above each.
    let mut parts = vec![("join-code", 0.0), ("join-holds", JOIN_GAPS[0])];
    if shell.exists("join-server") {
        parts.push(("join-server", JOIN_GAPS[1]));
    }
    if shell.exists("join-error") {
        parts.push(("join-error", JOIN_GAPS[1]));
    }
    parts.extend([
        ("join-name", JOIN_GAPS[2]),
        ("join-no-code", JOIN_GAPS[3]),
        ("join-continue", JOIN_GAPS[4]),
    ]);
    let mut above: Option<(&str, f32)> = None;
    for (id, gap) in parts {
        let (part_x, part_y, part_width, part_height) = shell.bounds(id);
        // Nothing is cut off by the dialog's edge.
        assert!(
            part_x >= x + JOIN_PADDING - 0.5
                && part_x + part_width <= x + width - JOIN_PADDING + 0.5
                && part_y + part_height <= y + height - JOIN_PADDING + 0.5,
            "{id} at {:?} is not inside the dialog at {:?}",
            (part_x, part_y, part_width, part_height),
            (x, y, width, height)
        );
        if let Some((above_id, bottom)) = above {
            // The line of the party is a line of text in a row of its
            // height, which it may sit half a pixel inside.
            assert!(
                (part_y - bottom - gap).abs() <= 0.5,
                "{id} starts {} under {above_id}, not {gap}",
                part_y - bottom
            );
        }
        above = Some((id, part_y + part_height));
    }
    // The buttons end at the padding: nothing under them.
    let (_, bottom) = above.expect("the buttons");
    assert_eq!(bottom, y + height - JOIN_GAPS[5]);

    // What the code holds ends with its last line: the column keeps no
    // room for a line that is not there.
    let (_, holds_y, _, holds_height) = shell.bounds("join-holds");
    let last = ["join-hint", "join-invalid", "join-address-only", "join-key"]
        .into_iter()
        .find(|id| shell.exists(id))
        .expect("a line of what the code holds");
    let (_, last_y, _, last_height) = shell.bounds(last);
    assert!(
        last_y + last_height <= holds_y + holds_height + 0.5,
        "{last} is cut off"
    );
    if last != "join-invalid" {
        // A typing mistake may take one line of the two kept for it.
        assert!(
            holds_y + holds_height - (last_y + last_height) <= 1.0,
            "{} px are kept under {last}",
            holds_y + holds_height - (last_y + last_height)
        );
    }
    height
}

#[test]
fn the_join_dialog_is_as_high_as_what_it_shows() {
    // The field empty, as Home's button opens it: the hint under it and
    // nothing else.
    let mut shell = Harness::home();
    shell.click("home-join");
    assert!(shell.exists("join-hint"));
    assert!(!shell.exists("join-server") && !shell.exists("join-error"));
    let empty = join_dialog_fits(&mut shell);
    assert_eq!(empty, 369.0);

    // Nothing pasted and "Join": the refusal stands under the hint.
    shell.click("join-continue");
    assert!(shell.exists("join-error"));
    let refused = join_dialog_fits(&mut shell);
    assert_eq!(refused, empty + 8.0 + 34.0);

    // A whole code and the party's answer, as the design draws it.
    let mut shell = Harness::join();
    assert!(shell.exists("join-server") && !shell.exists("join-error"));
    assert_eq!(join_dialog_fits(&mut shell), JOIN_DIALOG.3);

    // A whole code the party refused: its answer and the refusal.
    let mut state = fixtures::glass_join(&Pictures::none());
    state.join.as_mut().expect("the dialog").error =
        Some("This code was already used or has expired.".to_owned());
    let mut shell = Harness::with(state);
    assert_eq!(join_dialog_fits(&mut shell), JOIN_DIALOG.3 + 8.0 + 34.0);
}

#[test]
fn the_dialog_says_what_its_text_holds_and_is_as_high_as_that() {
    let with = |holds: JoinHolds, server: JoinServer| {
        let mut state = fixtures::glass_join(&Pictures::none());
        let dialog = state.join.as_mut().expect("the dialog");
        dialog.holds = holds;
        dialog.server = server;
        Harness::with(state)
    };

    // An empty field says how a join code looks; nothing was asked of
    // anyone, and the line of the party says nothing.
    let mut shell = with(JoinHolds::Nothing, JoinServer::Unknown);
    assert_eq!(
        shell.text("join-hint"),
        "A join code is about fifty characters long. Capitals matter."
    );
    let (hint_x, _, hint_width, _) = shell.bounds("join-hint");
    assert!(
        hint_x + hint_width <= JOIN_DIALOG.0 + JOIN_DIALOG.2 - 24.0,
        "the hint is {hint_width} wide"
    );
    assert!(!shell.exists("join-server"));
    assert!(!shell.exists("join-leads") && !shell.exists("join-key"));
    assert_eq!(join_dialog_fits(&mut shell), 369.0);

    let mut shell = with(JoinHolds::Unfinished, JoinServer::Unknown);
    assert_eq!(
        shell.text("join-hint"),
        "This is not a whole join code yet."
    );
    assert_eq!(join_dialog_fits(&mut shell), 369.0);

    // A typing mistake is told under the field, in the place of what the
    // code would hold: nothing was sent, and nothing can be.
    let mut shell = with(
        JoinHolds::Invalid {
            reason: JoinHolds::typing_mistake().to_owned(),
        },
        JoinServer::Unknown,
    );
    assert_eq!(
        shell.text("join-invalid"),
        "This code has a typing mistake. Compare it with the one you were given."
    );
    assert!(!shell.exists("join-leads") && !shell.exists("join-server"));
    // Two lines are kept for what is wrong.
    assert_eq!(join_dialog_fits(&mut shell), 352.0 + 32.0);

    // A code without a secret says so, on the lines under the key line,
    // and all of it stays above the line of the party.
    let mut shell = with(
        JoinHolds::Party {
            address: "[2001:db8::7]:7800".to_owned(),
            admits: false,
        },
        JoinServer::Looking,
    );
    assert_eq!(
        shell.text("join-leads"),
        "Leads to the party at [2001:db8::7]:7800"
    );
    assert_eq!(
        shell.text("join-address-only"),
        "This code only says where the party is. It lets you in if you are a member already, or if anyone may join the party."
    );
    assert_eq!(shell.text("join-server"), "Looking for the party\u{2026}");
    let (_, note_y, note_width, note_height) = shell.bounds("join-address-only");
    let (_, server_y, _, _) = shell.bounds("join-server");
    assert!(note_width <= 452.0, "the note is {note_width} wide");
    assert!(
        note_y + note_height <= server_y,
        "the note ends at {} and the line of the party starts at {server_y}",
        note_y + note_height
    );
    // The two lines of where it leads and the key, the two of the note,
    // and the line of the party.
    assert_eq!(
        join_dialog_fits(&mut shell),
        352.0 + 2.0 * 17.0 + 32.0 + 8.0 + 16.0
    );
}

#[test]
fn the_line_of_the_join_dialog_says_what_the_party_told_and_no_more() {
    let line = |server: JoinServer| {
        let mut state = fixtures::glass_join(&Pictures::none());
        state.join.as_mut().expect("the dialog").server = server;
        Harness::with(state).text("join-server")
    };
    let found = |online: Option<u32>, needs_code: bool| JoinServer::Found {
        name: "Night Shift".to_owned(),
        online,
        needs_code,
    };
    // A party may keep how many are there to its members.
    assert_eq!(line(found(None, false)), "Night Shift");
    assert_eq!(
        line(found(None, true)),
        "Night Shift \u{b7} new people need a join code"
    );
    assert_eq!(line(found(Some(0), false)), "Night Shift \u{b7} 0 online");
    assert_eq!(
        line(found(Some(3), true)),
        "Night Shift \u{b7} 3 online \u{b7} new people need a join code"
    );
    // The name is text of whoever answered: it is drawn as it is.
    assert_eq!(
        line(JoinServer::Found {
            name: "<b>{name}</b> %s".to_owned(),
            online: None,
            needs_code: false,
        }),
        "<b>{name}</b> %s"
    );
    assert_eq!(line(JoinServer::Looking), "Looking for the party\u{2026}");
    // An answer nobody vouches for: that somebody is there, and nothing
    // of what was said. The line fits the dialog.
    assert_eq!(
        line(JoinServer::Answers),
        "A server answers at this address. Its key is checked when you join."
    );
    let mut state = fixtures::glass_join(&Pictures::none());
    state.join.as_mut().expect("the dialog").server = JoinServer::Answers;
    let mut shell = Harness::with(state);
    let (line_x, _, line_width, _) = shell.bounds("join-server");
    assert!(
        line_x + line_width <= JOIN_DIALOG.0 + JOIN_DIALOG.2 - 24.0,
        "the line is {line_width} wide"
    );
    assert_eq!(join_dialog_fits(&mut shell), JOIN_DIALOG.3);
    assert_eq!(
        line(JoinServer::Unreachable),
        "No party with this key answers at this address."
    );
    assert_eq!(
        line(JoinServer::NotAsked),
        "Nothing was sent to this party yet."
    );
}

#[test]
fn a_party_that_answers_says_on_home_what_it_told() {
    let state_of = |link: PartyLink| {
        let mut state = fixtures::glass_home(&Pictures::none());
        state.home.parties[1].link = link;
        let mut shell = Harness::with(state);
        shell.text("party-state-2")
    };
    let answers = |online: Option<u32>, capacity: u32| PartyLink::Reachable {
        online,
        capacity,
        latency_ms: 41,
    };
    assert_eq!(state_of(answers(Some(7), 32)), "7 of 32 online");
    // A party without a limit, and one that keeps its numbers to its
    // members.
    assert_eq!(state_of(answers(Some(7), 0)), "7 online");
    assert_eq!(state_of(answers(None, 0)), "Online");
    assert_eq!(state_of(answers(None, 32)), "Online");
    assert_eq!(
        state_of(PartyLink::Offline {
            last_seen: "3 days ago".to_owned()
        }),
        "Offline"
    );
}

#[test]
fn a_refused_code_is_shown_until_the_code_is_edited() {
    let mut shell = Harness::home();
    shell.click("home-join");
    assert_eq!(
        shell.model.snapshot().join.map(|dialog| dialog.code),
        Some(String::new().into())
    );

    // Nothing pasted: there is nothing to join with.
    shell.click("join-continue");
    assert_eq!(
        shell.text("join-error-text"),
        "Paste a whole join code first."
    );

    // Typing takes the refusal away.
    shell
        .model
        .join_code_dialog_signal()
        .set("1M8K9".to_owned());
    shell.pass();
    assert!(!shell.exists("join-error"));

    // The code the fixture knows as used.
    shell
        .model
        .join_code_dialog_signal()
        .set(fixtures::REFUSED_JOIN_CODE.to_owned());
    shell.click("join-continue");
    assert_eq!(
        shell.text("join-error-text"),
        "This code was already used or has expired."
    );
    assert!(shell.exists("join-dialog"));
}

#[test]
fn cancel_and_the_scrim_close_the_join_dialog() {
    let mut shell = Harness::join();
    shell.click("join-cancel");
    assert_eq!(shell.model.snapshot().join, None);
    assert!(!shell.exists("join-dialog"));
    assert!(shell.exists("home"), "Home is still under it");

    let mut shell = Harness::join();
    // A press on the scrim next to the dialog, not on it.
    shell.tree.mouse_move(200.0, 800.0);
    shell.tree.mouse_down(200.0, 800.0, MouseButton::Left);
    shell.tree.mouse_up(200.0, 800.0, MouseButton::Left);
    shell.pass();
    assert_eq!(shell.model.snapshot().join, None);

    // A press inside the dialog keeps it open.
    let mut shell = Harness::join();
    shell.click("join-server");
    assert!(shell.model.snapshot().join.is_some());
}

// --- The check of a party's key ---

#[test]
fn the_key_of_a_new_party_is_shown_before_it_is_trusted() {
    let mut shell = Harness::with(fixtures::glass_trust(&Pictures::none()));

    // 480 x 432, centred across the window and 20 px above its middle.
    assert_eq!(shell.bounds("trust-dialog"), (480.0, 214.0, 480.0, 432.0));
    assert_eq!(shell.text("trust-fingerprint"), "71:08:BB:6E:20:91:4F:3A");
    assert!(shell.exists("trust-match"));
    assert!(shell.has_class("trust-remember", "on"));

    shell.click("trust-remember");
    assert!(!shell.has_class("trust-remember", "on"));

    // Cancel leaves the party untrusted and Home in view.
    shell.click("trust-cancel");
    let state = shell.model.snapshot();
    assert_eq!(state.trust, None);
    assert_eq!(state.switcher.view, View::Home);
    assert!(!shell.exists("trust-dialog"));
}

#[test]
fn a_changed_key_can_only_be_refused() {
    let mut shell = Harness::with(fixtures::glass_key_changed(&Pictures::none()));

    assert_eq!(shell.bounds("trust-dialog"), (480.0, 201.0, 480.0, 458.0));
    assert_eq!(
        shell.text("trust-title"),
        "The key of Night Shift has changed"
    );
    assert_eq!(shell.text("trust-known"), "71:08:BB:6E:20:91:4F:3A");
    assert_eq!(shell.text("trust-presented"), "C4:1D:07:E2:9A:55:B0:6F");
    // No way on from here: the connect path never accepts a changed key.
    assert!(!shell.exists("trust-join"));

    // The way back is a new join code from the party's owner.
    assert_eq!(
        shell.text("trust-warning-text"),
        "This can mean someone is intercepting the connection. To trust a new key, ask the party's owner for a new join code."
    );

    shell.click("trust-disconnect");
    assert_eq!(shell.model.snapshot().trust, None);
    assert_eq!(shell.model.snapshot().switcher.view, View::Home);
}

/// A join code that names another key than the one this device trusts for
/// the party: both keys, one line of what trusting it means, and "Trust the
/// new key" beside Cancel.
#[test]
fn a_code_that_names_a_new_key_shows_both_keys_and_asks() {
    let mut state = fixtures::glass_home(&Pictures::none());
    state.trust = Some(TrustDialog {
        party_name: "Night Shift".to_owned(),
        address: "night.example.org:7800".to_owned(),
        kind: TrustKind::NewKeyInCode {
            known: "71:08:BB:6E:20:91:4F:3A".to_owned(),
            named: "q8C5vX0aZ2nRcM4tYb7Lw1eKd9HfJsUpG3iOaQxNz6E".to_owned(),
        },
    });
    let mut shell = Harness::with(state);

    assert_eq!(shell.bounds("trust-dialog"), (480.0, 201.0, 480.0, 458.0));
    assert_eq!(
        shell.text("trust-title"),
        "Trust a new key for Night Shift?"
    );
    assert_eq!(shell.text("trust-known"), "71:08:BB:6E:20:91:4F:3A");
    assert_eq!(
        shell.text("trust-named"),
        "q8C5vX0aZ2nRcM4tYb7Lw1eKd9HfJsUpG3iOaQxNz6E"
    );
    // The whole hash fits its box.
    let (x, _, width, _) = shell.bounds("trust-named");
    assert!(
        x >= 480.0 + 24.0 && x + width <= 960.0 - 24.0,
        "{x} {width}"
    );
    assert_eq!(
        shell.text("trust-warning-text"),
        "Trust it only if the party's owner gave you this code. Otherwise someone may be posing as the party."
    );
    assert!(shell.exists("trust-new-key"));
    assert!(!shell.exists("trust-disconnect"));

    shell.click("trust-cancel");
    assert_eq!(shell.model.snapshot().trust, None);
}

#[test]
fn the_plus_of_the_switcher_asks_for_a_join_code() {
    // From a party and from Home: the same dialog "Join with a code" of
    // Home opens, with the keyboard in its field.
    for mut shell in [Harness::new(), Harness::home()] {
        assert!(!shell.exists("join-dialog"));
        shell.click("switch-add");
        assert!(shell.model.snapshot().join.is_some());
        assert!(shell.exists("join-dialog"));
        assert!(shell.exists("join-code-input"));
        // And it closes again.
        shell.click("join-cancel");
        assert!(!shell.exists("join-dialog"));
    }
}

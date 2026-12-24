//! The one "back", step by step, and the tabs, without a window.

use std::sync::{Arc, Mutex};

use super::{Navigation, Place, Tab};
use crate::{
    commands::Command,
    components::phone::pages,
    fixtures::{self, Pictures},
    model::{
        ChatDrawer, ChatSearch, Confirm, MessageId, NewJoinCode, Prompt, ReplyDraft, RoleId,
        RoomRef, SettingsPage, ShellState, View,
    },
    view_model::ShellModel,
};

/// A phone on `state`, and the commands it sent since. Nobody answers them.
fn phone(state: ShellState) -> (Navigation, Arc<Mutex<Vec<Command>>>) {
    let sent: Arc<Mutex<Vec<Command>>> = Arc::default();
    let list = Arc::clone(&sent);
    let model = ShellModel::with_handler(
        state,
        Arc::new(move |_: &ShellModel, command| list.lock().unwrap().push(command)),
    );
    (Navigation::new(model, pages::routes), sent)
}

fn take(sent: &Mutex<Vec<Command>>) -> Vec<Command> {
    std::mem::take(&mut *sent.lock().unwrap())
}

fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

fn replying() -> ShellState {
    let mut state = party();
    state.chat.replying = Some(ReplyDraft {
        message: MessageId(3),
        author: "Sara".to_owned(),
        excerpt: "Hello".to_owned(),
    });
    state
}

#[test]
fn back_puts_the_keyboard_away_before_anything_else() {
    let (navigation, sent) = phone(replying());
    navigation.open(Place::Channel);
    take(&sent);
    navigation.keyboard_is(true);
    let away = navigation.keyboard_away();
    assert!(navigation.back());
    assert_eq!(away.get_untracked(), 1);
    assert_eq!(take(&sent), []);
    assert_eq!(navigation.place(), Place::Channel);

    navigation.keyboard_is(false);
    assert!(navigation.back());
    assert_eq!(away.get_untracked(), 1);
    assert_eq!(take(&sent), [Command::CancelReply]);
}

#[test]
fn back_leaves_one_layer_at_a_time() {
    let mut state = replying();
    state.prompt = Some(Prompt::Confirm(Confirm::leave("Night Shift")));
    let (navigation, sent) = phone(state.clone());
    navigation.open(Place::Channel);
    take(&sent);
    assert!(navigation.back());
    assert_eq!(take(&sent), [Command::CancelPrompt]);

    state.prompt = None;
    navigation.model().apply(state.clone());
    assert!(navigation.back());
    assert_eq!(take(&sent), [Command::CancelReply]);

    state.chat.replying = None;
    navigation.model().apply(state);
    assert!(navigation.back());
    assert_eq!(take(&sent), [Command::ShowLists]);
    assert_eq!(navigation.place(), Place::Channels);
}

#[test]
fn a_channel_that_is_gone_takes_the_chat_from_the_middle() {
    let mut state = party();
    let (navigation, sent) = phone(state.clone());
    let selected = state.selected_channel;
    navigation.open_channel(selected);
    navigation.follow();
    take(&sent);
    // The state goes on to another channel, whose messages nobody sees.
    state.text_channels.retain(|channel| channel.id != selected);
    state.selected_channel = state.text_channels[0].id;
    navigation.model().apply(state);
    navigation.follow();
    assert_eq!(navigation.place(), Place::Channels);
    assert_eq!(take(&sent), [Command::ShowLists]);
}

#[test]
fn a_layer_that_stays_takes_back_and_keeps_what_is_under_it() {
    let mut state = party();
    let mut code = NewJoinCode::draft(RoleId(4), "7 days");
    code.code = "code".to_owned().into();
    state.prompt = Some(Prompt::JoinCode(code));
    let (navigation, sent) = phone(state);
    navigation.open(Place::PartyMembers);
    take(&sent);
    assert!(navigation.back());
    assert_eq!(take(&sent), []);
    assert_eq!(navigation.place(), Place::PartyMembers);
}

#[test]
fn back_passes_over_the_layers_of_a_page_that_is_not_in_front() {
    let mut state = replying();
    state.chat.drawer = Some(ChatDrawer::Search(ChatSearch::default()));
    let (navigation, sent) = phone(state);
    navigation.open(Place::PartyMembers);
    take(&sent);
    assert!(navigation.back());
    // Only what the page says, as nobody answered the page before it.
    assert_eq!(take(&sent), [Command::ShowLists]);
    assert_eq!(navigation.place(), Place::Party);
}

#[test]
fn a_stream_is_left_only_from_the_room_itself() {
    let (navigation, sent) = phone(fixtures::glass_stream(&Pictures::none()));
    assert_eq!(navigation.place(), Place::Room);
    navigation.open(Place::RoomMembers);
    assert!(navigation.back());
    assert_eq!(navigation.place(), Place::Room);
    assert_eq!(take(&sent), []);
    assert!(navigation.back());
    assert_eq!(take(&sent), [Command::CloseStream]);
    assert_eq!(navigation.place(), Place::Room);
}

#[test]
fn back_goes_to_the_page_under_then_to_the_parties_and_then_out() {
    let (navigation, _) = phone(party());
    navigation.open(Place::Settings(SettingsPage::Keys));
    assert!(navigation.back());
    assert_eq!(navigation.place(), Place::You);
    // The tab Parties comes as it was left: on the page of the party.
    assert!(navigation.back());
    assert_eq!(navigation.place(), Place::Party);
    assert!(navigation.back());
    assert_eq!(navigation.place(), Place::YourParties);
    assert!(!navigation.back(), "the system takes it");
    assert_eq!(navigation.place(), Place::YourParties);
}

#[test]
fn no_page_moves_under_what_takes_the_whole_window() {
    let mut state = party();
    state.onboarding = fixtures::glass_welcome(&Pictures::none()).onboarding;
    let (navigation, sent) = phone(state);
    navigation.open(Place::PartyMembers);
    take(&sent);
    assert!(!navigation.back());
    assert_eq!(navigation.place(), Place::PartyMembers);
}

#[test]
fn the_room_of_another_party_takes_the_pages_of_the_first_away() {
    let (navigation, _) = phone(party());
    navigation.open(Place::PartyMembers);
    navigation.open(Place::Channel);
    navigation.follow();
    navigation.open_own_room();
    let mut state = party();
    let room = RoomRef::here(fixtures::ROOM_GENERAL, "Lounge", fixtures::PARTY_OLD_GUILD);
    state.me.room = Some(room);
    state.switcher.connected = Some(fixtures::PARTY_OLD_GUILD);
    state.switcher.view = View::Party(fixtures::PARTY_OLD_GUILD);
    navigation.model().apply(state);
    navigation.follow();
    assert_eq!(navigation.place(), Place::Room, "the phone asked for it");
    navigation.press(Tab::Chat);
    assert_eq!(navigation.place(), Place::Channels);
    // The page of a party is that of the one in front, its members are not.
    navigation.press(Tab::Parties);
    assert_eq!(navigation.place(), Place::Party);
}

#[test]
fn a_press_on_a_tab_says_whether_another_came_to_the_front() {
    let (navigation, _) = phone(party());
    assert!(navigation.press(Tab::You));
    assert!(!navigation.press(Tab::You));
    assert_eq!(navigation.place(), Place::You);
}

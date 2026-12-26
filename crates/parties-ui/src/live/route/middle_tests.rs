//! What the middle of the window shows, and whether a chat counts as looked
//! at by it: a window that shows only lists of the party has nothing read.

use parties_core::ChatMessage;

use super::super::effect::ChatCall;
use super::super::project::project;
use super::super::testing::{
    GENERAL, JONAS, LOBBY, ME, MY_SESSION, NOW, chat, data, image, message, one_party, table,
    voice_state,
};
use super::*;

/// A chat in which #general holds the messages up to `newest`, each with an
/// image, and nothing of it was read.
fn arrived(sources: &mut Sources, newest: u64) {
    let rows: Vec<ChatMessage> = (1..=newest)
        .map(|id| ChatMessage {
            attachments: vec![image(id, "image/png", 1000)],
            ..message(id, JONAS, "hello")
        })
        .collect();
    data(sources).chats.insert(GENERAL, chat(GENERAL, rows));
}

fn in_a_room(sources: &mut Sources, room: Option<u64>) {
    let states = room.map(|room| voice_state(MY_SESSION, ME, room));
    data(sources).voice_states = table(states.into_iter().collect(), |state| state.session_id);
}

/// A window on the party, which said that it shows only lists.
fn on_lists(sources: &Sources) -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    go(&mut view, sources, Command::ShowLists);
    view
}

fn go(view: &mut ViewState, sources: &Sources, command: Command) {
    route(view, sources, command, NOW);
}

/// How far the engine is told that the user has read.
fn read_to(view: &mut ViewState, sources: &Sources) -> Option<u64> {
    match chat_upkeep(view, sources).as_slice() {
        [] => None,
        [Effect::Chat(ask)] => match ask.call {
            ChatCall::MarkRead(id) => Some(id),
            ref other => panic!("only the marker was expected, not {other:?}"),
        },
        other => panic!("only the marker was expected, not {other:?}"),
    }
}

#[test]
fn what_arrives_while_only_lists_are_on_show_is_unread_until_the_channel_is_opened() {
    // Outside a room and in one: the room is not in the middle either.
    for room in [None, Some(LOBBY)] {
        let mut sources = one_party();
        in_a_room(&mut sources, room);
        arrived(&mut sources, 2);
        let mut view = on_lists(&sources);
        assert_eq!(read_to(&mut view, &sources), None, "{room:?}");
        arrived(&mut sources, 3);
        assert_eq!(read_to(&mut view, &sources), None, "{room:?}");
        assert!(wanted_previews(&view, &sources).is_empty(), "{room:?}");

        let channel = Command::SelectChannel(ChannelId(GENERAL));
        go(&mut view, &sources, channel);
        assert_eq!(read_to(&mut view, &sources), Some(3), "{room:?}");
        assert_eq!(wanted_previews(&view, &sources).len(), 3, "{room:?}");

        // Back on the list what arrives is unread again, and is read with
        // the next look at the chat.
        go(&mut view, &sources, Command::ShowLists);
        arrived(&mut sources, 4);
        assert_eq!(read_to(&mut view, &sources), None, "{room:?}");
        go(&mut view, &sources, Command::ShowChat);
        assert_eq!(read_to(&mut view, &sources), Some(4), "{room:?}");
    }
}

#[test]
fn a_room_that_is_left_does_not_bring_the_chat_over_the_lists() {
    let mut sources = one_party();
    in_a_room(&mut sources, Some(LOBBY));
    arrived(&mut sources, 2);
    let mut view = on_lists(&sources);
    go(&mut view, &sources, Command::ShowRoom);
    assert_eq!(project(&sources, &view, NOW).center, CenterView::Room);

    // A moderator took the user out: nobody asked for it.
    let mut taken_out = sources.clone();
    in_a_room(&mut taken_out, None);
    assert_eq!(project(&taken_out, &view, NOW).center, CenterView::Lists);
    assert_eq!(read_to(&mut view, &taken_out), None);

    go(&mut view, &sources, Command::LeaveRoom);
    assert_eq!(view.center, CenterView::Lists);
    assert_eq!(read_to(&mut view, &sources), None);
}

#[test]
fn a_room_that_is_left_leaves_the_chat_that_is_on_show() {
    let mut sources = one_party();
    in_a_room(&mut sources, Some(LOBBY));
    arrived(&mut sources, 2);
    let mut view = on_lists(&sources);
    go(&mut view, &sources, Command::ShowChat);
    go(&mut view, &sources, Command::LeaveRoom);
    assert_eq!(view.center, CenterView::Chat);
    assert_eq!(read_to(&mut view, &sources), Some(2));
}

#[test]
fn another_party_comes_to_the_front_with_its_lists() {
    let mut sources = one_party();
    arrived(&mut sources, 2);
    let mut view = on_lists(&sources);
    // The chat of another party was on show when this one connected.
    go(&mut view, &sources, Command::ShowChat);
    view.front = Some(2);
    show_party(&mut view, 1);
    assert_eq!(project(&sources, &view, NOW).center, CenterView::Lists);
    assert_eq!(read_to(&mut view, &sources), None);
}

/// The phone went into the pocket, or the window into the tray, with the test
/// of the microphone running.
#[test]
fn a_window_nobody_sees_hears_no_microphone() {
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Settings;
    view.settings_page = SettingsPage::VoiceAndAudio;
    assert_eq!(
        meter_effect(false, &view),
        Some(Effect::SetMonitoring(true))
    );
    sources.audio.microphone_test = true;
    assert_eq!(devices_upkeep(&mut view, &sources), []);

    view.shown = false;
    assert_eq!(
        meter_effect(true, &view),
        Some(Effect::SetMonitoring(false))
    );
    let ends = Effect::SetMicrophoneTest(false);
    assert_eq!(devices_upkeep(&mut view, &sources), [ends]);
}

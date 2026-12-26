//! Tests of the fixture core: each command leaves the state as a person
//! would expect it.

use super::*;
use crate::{
    fixtures::{
        CHANNEL_CLIPS, CHANNEL_OFF_TOPIC, MESSAGE_SARA, Pictures, ROOM_LATE_NIGHT, USER_TUXICK,
        glass_shell,
    },
    model::{ChatItem, RoomActivity, StreamSource, View},
    theme::LightId,
};

fn fixture() -> (FixtureCore, ShellState) {
    (FixtureCore::new(), glass_shell(&Pictures::none()))
}

fn own_member(state: &ShellState) -> &crate::model::Member {
    state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .find(|member| member.user == USER_TUXICK)
        .expect("the fixture lists the user among the members")
}

#[test]
fn selecting_a_channel_swaps_the_chat_and_clears_unread() {
    let (mut core, mut state) = fixture();
    core.handle(&mut state, Command::SelectChannel(CHANNEL_OFF_TOPIC));
    assert_eq!(state.selected_channel, CHANNEL_OFF_TOPIC);
    assert_eq!(state.chat.name, "off-topic");
    assert!(state.text_channels.iter().all(|channel| !channel.unread));

    core.handle(&mut state, Command::SelectChannel(CHANNEL_CLIPS));
    assert_eq!(state.chat.name, "clips-and-links");
    assert_eq!(
        state.chat.items.len(),
        8,
        "the parked chat comes back whole"
    );
}

#[test]
fn a_room_that_is_left_gives_way_to_what_the_window_shows_besides() {
    let (mut core, mut state) = fixture();
    let room = state.me.room.as_ref().expect("the user is in a room").id;
    core.handle(&mut state, Command::ShowRoom);
    core.handle(&mut state, Command::LeaveRoom);
    assert_eq!(state.center, CenterView::Chat);
    // A phone, which has no chat beside its lists.
    core.handle(&mut state, Command::ShowLists);
    core.handle(&mut state, Command::JoinRoom(room));
    assert_eq!(state.center, CenterView::Room);
    core.handle(&mut state, Command::LeaveRoom);
    assert_eq!(state.center, CenterView::Lists);
}

#[test]
fn the_two_menus_are_never_open_together() {
    let (mut core, mut state) = fixture();
    core.handle(&mut state, Command::ToggleStreamMenu);
    assert_eq!(state.open_menu, Some(VoiceBlockMenu::Stream));
    core.handle(&mut state, Command::TogglePresenceMenu);
    assert_eq!(state.open_menu, Some(VoiceBlockMenu::Presence));
    core.handle(&mut state, Command::TogglePresenceMenu);
    assert_eq!(state.open_menu, None);
}

#[test]
fn choosing_a_presence_updates_the_member_row_and_closes_the_menu() {
    let (mut core, mut state) = fixture();
    core.handle(&mut state, Command::TogglePresenceMenu);
    core.handle(&mut state, Command::SetPresence(Presence::Idle));
    assert_eq!(state.me.presence, Presence::Idle);
    assert_eq!(own_member(&state).presence, Presence::Idle);
    assert_eq!(own_member(&state).status, "In General");
    assert_eq!(state.open_menu, None);
}

#[test]
fn mute_and_deafen_mark_the_room_entry() {
    let (mut core, mut state) = fixture();
    let own_activity = |state: &ShellState| state.voice_rooms[0].members[0].activity;
    core.handle(&mut state, Command::ToggleMute);
    assert!(state.me.muted);
    assert_eq!(own_activity(&state), RoomActivity::Muted);
    core.handle(&mut state, Command::ToggleDeafen);
    assert_eq!(own_activity(&state), RoomActivity::Deafened);
    core.handle(&mut state, Command::ToggleMute);
    assert!(!state.me.muted && !state.me.deafened);
    assert_eq!(own_activity(&state), RoomActivity::Listening);
}

#[test]
fn joining_and_leaving_rooms_moves_the_user() {
    let (mut core, mut state) = fixture();
    core.handle(&mut state, Command::JoinRoom(ROOM_LATE_NIGHT));
    assert_eq!(state.voice_rooms[0].members.len(), 4);
    assert_eq!(state.voice_rooms[1].members[0].user, USER_TUXICK);
    assert_eq!(own_member(&state).status, "In Late night");

    core.handle(&mut state, Command::ToggleStream(StreamSource::Screen));
    assert!(state.me.streams.screen);
    core.handle(&mut state, Command::LeaveRoom);
    assert_eq!(state.me.room, None);
    assert_eq!(state.me.streams.live_count(), 0);
    assert_eq!(own_member(&state).status, "Online");
    core.handle(&mut state, Command::ToggleStream(StreamSource::Screen));
    assert!(!state.me.streams.screen, "no stream outside a room");
}

#[test]
fn reactions_toggle_and_count() {
    let (mut core, mut state) = fixture();
    let reaction = |state: &ShellState, index: usize| {
        state
            .chat
            .items
            .iter()
            .find_map(|item| match item {
                ChatItem::Message(message) if message.id == MESSAGE_SARA => {
                    Some(message.reactions[index].clone())
                }
                _ => None,
            })
            .expect("the fixture has Sara's message")
    };
    core.handle(
        &mut state,
        Command::ToggleReaction {
            message: MESSAGE_SARA,
            index: 1,
        },
    );
    assert_eq!(
        (reaction(&state, 1).count, reaction(&state, 1).mine),
        (3, true)
    );
    core.handle(
        &mut state,
        Command::ToggleReaction {
            message: MESSAGE_SARA,
            index: 0,
        },
    );
    assert_eq!(
        (reaction(&state, 0).count, reaction(&state, 0).mine),
        (3, false)
    );
}

#[test]
fn sending_appends_the_draft_and_clears_it() {
    let (mut core, mut state) = fixture();
    let before = state.chat.items.len();
    core.handle(&mut state, Command::SendDraft);
    assert_eq!(state.chat.items.len(), before + 1);
    assert!(state.draft.is_empty());
    core.handle(&mut state, Command::SendDraft);
    assert_eq!(
        state.chat.items.len(),
        before + 1,
        "an empty draft sends nothing"
    );
}

#[test]
fn light_and_view_follow_commands() {
    let (mut core, mut state) = fixture();
    core.handle(&mut state, Command::CycleLight);
    assert_eq!(state.light, LightId::Ember);
    core.handle(&mut state, Command::SetLight(LightId::Moss));
    assert_eq!(state.light, LightId::Moss);
    core.handle(&mut state, Command::ShowView(View::Home));
    assert_eq!(state.switcher.view, View::Home);
}

#[test]
fn retrying_only_changes_a_party_that_is_offline() {
    use crate::{
        fixtures::{NIGHT_SHIFT, PARTY_OLD_GUILD},
        model::PartyLink,
    };

    let (mut core, mut state) = fixture();
    let link = |state: &ShellState, id| {
        state
            .home
            .parties
            .iter()
            .find(|card| card.id == id)
            .expect("the fixture has the party")
            .link
            .clone()
    };
    let connected = link(&state, NIGHT_SHIFT);

    core.handle(&mut state, Command::RetryParty(PARTY_OLD_GUILD));
    assert_eq!(
        link(&state, PARTY_OLD_GUILD),
        PartyLink::Reconnecting { attempt: 1 }
    );

    core.handle(&mut state, Command::RetryParty(NIGHT_SHIFT));
    assert_eq!(link(&state, NIGHT_SHIFT), connected);
}

#[test]
fn the_join_dialog_opens_empty_and_closes_on_cancel() {
    use crate::fixtures::FIXTURE_JOIN_CODE;
    use crate::model::JoinHolds;

    let (mut core, mut state) = fixture();
    let mut before = state.clone();

    // The clipboard belongs to the shell; the window only says it was done.
    core.handle(&mut state, Command::CopyFingerprint);
    assert_eq!(state.toasts.len(), 1);
    assert_eq!(state.toasts[0].text, "Fingerprint copied");
    before.toasts.clone_from(&state.toasts);
    assert_eq!(state, before);

    // Home has no field of its own: the dialog opens empty, for the code
    // to be pasted into its one field.
    core.handle(&mut state, Command::JoinWithCode);
    let dialog = state.join.clone().expect("the dialog is open");
    assert_eq!(
        (dialog.code.as_str(), &dialog.holds),
        ("", &JoinHolds::Nothing)
    );
    assert_eq!(dialog.name, state.me.name);
    assert_eq!(dialog.error, None);

    // Cancel drops what was pasted and leaves everything as it was.
    state.join.as_mut().expect("still open").code = FIXTURE_JOIN_CODE.to_owned().into();
    core.handle(&mut state, Command::CancelJoin);
    assert_eq!(state, before, "cancel leaves everything as it was");
}

#[test]
fn continuing_refuses_what_is_no_code_and_a_used_code_and_enters_with_a_good_one() {
    use crate::{
        fixtures::{FIXTURE_JOIN_CODE, NIGHT_SHIFT, REFUSED_JOIN_CODE},
        model::{JoinHolds, TrustKind},
    };

    let (mut core, mut state) = fixture();
    state.switcher.view = View::Home;
    let error = |state: &ShellState| state.join.as_ref().and_then(|dialog| dialog.error.clone());

    core.handle(&mut state, Command::JoinWithCode);
    state.join.as_mut().expect("open").code = "FRE0g".to_owned().into();
    core.handle(&mut state, Command::ContinueJoin);
    assert_eq!(
        error(&state).as_deref(),
        Some("Paste a whole join code first.")
    );
    assert_eq!(
        state.join.as_ref().map(|dialog| dialog.holds.clone()),
        Some(JoinHolds::Unfinished)
    );
    // An address is no join code: there is nowhere to type one.
    state.join.as_mut().expect("still open").code = "night.example.org:7800".to_owned().into();
    core.handle(&mut state, Command::ContinueJoin);
    assert!(matches!(
        state.join.as_ref().map(|dialog| &dialog.holds),
        Some(JoinHolds::Invalid { .. })
    ));
    assert!(state.join.is_some(), "the dialog stays");

    state.join.as_mut().expect("still open").code = REFUSED_JOIN_CODE.to_owned().into();
    core.handle(&mut state, Command::ContinueJoin);
    assert_eq!(
        error(&state).as_deref(),
        Some("This code was already used or has expired.")
    );

    // Case is part of a code: in lower case it is none.
    state.join.as_mut().expect("still open").code = FIXTURE_JOIN_CODE.to_lowercase().into();
    core.handle(&mut state, Command::ContinueJoin);
    assert_eq!(
        state.join.as_ref().map(|dialog| dialog.holds.clone()),
        Some(JoinHolds::Invalid {
            reason: JoinHolds::typing_mistake().to_owned()
        })
    );

    // A code that is taken, as a message wrapped it: the client enters
    // the party. The code names the party's key, so no key is shown for
    // the user to compare.
    let (first, second) = FIXTURE_JOIN_CODE.split_at(28);
    state.join.as_mut().expect("still open").code = format!("{first}\n{second}=").into();
    core.handle(&mut state, Command::ContinueJoin);
    assert_eq!(state.join, None);
    assert_eq!(state.trust, None);
    assert_eq!(state.switcher.view, View::Party(NIGHT_SHIFT));

    // The check of a key is for a saved party the client has no key for:
    // its dialog follows its own commands.
    state.switcher.view = View::Home;
    state.trust = Some(crate::fixtures::first_contact(
        "night.example.org:7800".to_owned(),
        false,
    ));
    core.handle(&mut state, Command::SetRememberKey(false));
    assert!(matches!(
        state.trust.as_ref().map(|trust| &trust.kind),
        Some(TrustKind::FirstContact {
            remember: false,
            ..
        })
    ));
    // Another key than the one on show is not trusted.
    let asked = state.trust.clone().expect("the question");
    core.handle(&mut state, Command::TrustParty("cobalt".to_owned()));
    assert_eq!(state.trust, Some(asked.clone()));
    let key = asked.kind.asks_about().expect("a key to trust").to_owned();
    core.handle(&mut state, Command::TrustParty(key.clone()));
    assert_eq!(state.trust, None);
    assert_eq!(state.switcher.view, View::Party(NIGHT_SHIFT));

    // With no dialog open there is nothing to continue or to trust.
    let settled = state.clone();
    core.handle(&mut state, Command::ContinueJoin);
    core.handle(&mut state, Command::TrustParty(key));
    core.handle(&mut state, Command::SetRememberKey(true));
    assert_eq!(state, settled);
}

#[test]
fn the_voice_settings_follow_their_commands() {
    use crate::model::{InputMode, SettingsPage};

    let (mut core, mut state) = fixture();
    let before = state.voice.clone();

    core.handle(&mut state, Command::SetInputMode(InputMode::PushToTalk));
    core.handle(&mut state, Command::SetNoiseSuppression(false));
    core.handle(&mut state, Command::SetEchoCancellation(false));
    core.handle(&mut state, Command::SetAutomaticGain(true));
    assert_eq!(state.voice.input_mode, InputMode::PushToTalk);
    assert!(!state.voice.noise_suppression);
    assert!(!state.voice.echo_cancellation);
    assert!(state.voice.automatic_gain);

    // A test of a device changes no setting: the test of the microphone
    // is on until it is pressed again.
    let changed = state.voice.clone();
    core.handle(&mut state, Command::TestMicrophone);
    assert!(state.voice.microphone_test);
    core.handle(&mut state, Command::TestMicrophone);
    core.handle(&mut state, Command::TestOutput);
    assert_eq!(state.voice, changed);
    assert_eq!(state.voice.sensitivity_db, before.sensitivity_db);

    core.handle(&mut state, Command::ShowSettingsPage(SettingsPage::Keys));
    assert_eq!(state.settings_page, SettingsPage::Keys);
    core.handle(&mut state, Command::SetBackdropBlur(false));
    assert!(!state.backdrop_blur);
}

#[test]
fn the_app_settings_follow_their_commands() {
    use crate::model::AppSwitch;

    let (mut core, mut state) = fixture();
    assert!(state.app.is_on(AppSwitch::CloseToTray));
    assert!(!state.app.is_on(AppSwitch::StartMinimised));

    core.handle(
        &mut state,
        Command::SetAppSwitch(AppSwitch::CloseToTray, false),
    );
    core.handle(
        &mut state,
        Command::SetAppSwitch(AppSwitch::StartMinimised, true),
    );
    assert!(!state.app.is_on(AppSwitch::CloseToTray));
    assert!(state.app.is_on(AppSwitch::StartMinimised));

    // What opens outside the window changes nothing in it.
    let before = state.clone();
    core.handle(&mut state, Command::OpenLogsFolder);
    assert_eq!(state, before);
}

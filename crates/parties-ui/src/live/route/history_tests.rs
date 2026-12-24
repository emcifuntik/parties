//! Going back and forward over the places of the live client: what of them
//! is still there, and what the way back never does.

use parties_core::ShareKind as VideoKind;
use parties_perm::Permissions;
use parties_proto::v2::ChannelKind;

use super::super::project::project;
use super::super::testing::{
    GENERAL, JONAS, LOBBY, NOW, channel, data, in_lobby, party_data, sources, stream, table,
};
use super::*;
use crate::commands::AdminCommand;
use crate::model::{PartyPlace, Place, StreamSource, UserId};

const CLIPS: u64 = 77;
const NIGHT: PartyId = PartyId(1);
const FILMS: PartyId = PartyId(2);

/// The Lobby and these text channels.
fn channels(text: &[u64]) -> parties_core::Table<u64, parties_proto::v2::Channel> {
    let text = text
        .iter()
        .map(|id| channel(*id, ChannelKind::Text, "text"));
    let lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    table(text.chain([lobby]).collect(), |channel| channel.id)
}

/// Two parties, both connected: the first with two text channels, a room
/// with the user in it and the screen of Jonas.
fn two_parties() -> Sources {
    let mut night = party_data("Night Shift");
    night.channels = channels(&[GENERAL, CLIPS]);
    night.server_permissions |= Permissions::MANAGE_ROLES;
    in_lobby(
        &mut night,
        vec![],
        vec![stream(9, JONAS, VideoKind::Screen)],
    );
    sources(vec![
        (1, "Night Shift", Some(night)),
        (2, "Film Club", Some(party_data("Film Club"))),
    ])
}

/// One turn, as the driver makes it.
fn turn(view: &mut ViewState, sources: &Sources, command: Command) -> Vec<Effect> {
    let effects = route(view, sources, command, NOW);
    chat_upkeep(view, sources);
    stream_upkeep(view, sources);
    note_place(view, sources, &project(sources, view, NOW));
    effects
}

fn place(view: &ViewState, sources: &Sources) -> Place {
    Place::of(&project(sources, view, NOW)).expect("a place")
}

/// Where going back, or forward, leads.
fn go(view: &mut ViewState, sources: &Sources, command: Command) -> Place {
    turn(view, sources, command);
    place(view, sources)
}

const fn chat(channel: u64) -> Place {
    Place::Party(NIGHT, PartyPlace::Chat(ChannelId(channel)))
}

/// The window on Home, after a first turn.
fn at_home(sources: &Sources) -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    turn(&mut view, sources, Command::ShowView(View::Home));
    view
}

#[test]
fn every_kind_of_place_is_gone_back_to_and_forward_again() {
    let sources = two_parties();
    let mut view = at_home(&sources);
    let watch = Command::WatchStream(UserId(JONAS), StreamSource::Screen);
    let steps = [
        Command::ShowSettingsPage(SettingsPage::Keys),
        Command::ShowView(View::Settings),
        Command::ShowSettingsPage(SettingsPage::Hotkeys),
        Command::ShowView(View::Party(NIGHT)),
        Command::SelectChannel(ChannelId(CLIPS)),
        Command::ShowRoom,
        watch,
        Command::ShowPartySettings(PartySettingsPage::Roles),
        Command::ShowPartySettings(PartySettingsPage::Members),
        Command::ShowView(View::Party(FILMS)),
    ];
    for step in steps {
        turn(&mut view, &sources, step);
    }
    let party = |part| Place::Party(NIGHT, part);
    let back = [
        party(PartyPlace::Settings(PartySettingsPage::Members)),
        party(PartyPlace::Settings(PartySettingsPage::Roles)),
        party(PartyPlace::Stream(UserId(JONAS), StreamSource::Screen)),
        party(PartyPlace::Room(RoomId(LOBBY))),
        chat(CLIPS),
        chat(GENERAL),
        Place::Settings(SettingsPage::Hotkeys),
        Place::Settings(SettingsPage::Keys),
        Place::Home,
    ];
    let films = place(&view, &sources);
    for expected in back {
        assert_eq!(go(&mut view, &sources, Command::GoBack), expected);
    }
    // At the end nothing moves.
    assert_eq!(go(&mut view, &sources, Command::GoBack), Place::Home);
    for expected in back.into_iter().rev().skip(1).chain([films]) {
        assert_eq!(go(&mut view, &sources, Command::GoForward), expected);
    }
}

#[test]
fn a_place_that_is_gone_is_passed() {
    let mut sources = two_parties();
    let mut view = at_home(&sources);
    for step in [
        Command::ShowView(View::Party(FILMS)),
        Command::ShowView(View::Party(NIGHT)),
        Command::SelectChannel(ChannelId(CLIPS)),
        Command::ShowRoom,
        Command::WatchStream(UserId(JONAS), StreamSource::Screen),
        Command::ShowView(View::Settings),
    ] {
        turn(&mut view, &sources, step);
    }
    // The stream is over, the room is left, the channel is deleted, and the
    // other party has no connection.
    in_lobby(data(&mut sources), vec![], vec![]);
    data(&mut sources).voice_states = Default::default();
    data(&mut sources).channels = channels(&[GENERAL]);
    sources.sessions.truncate(1);
    turn(&mut view, &sources, Command::CloseMenus);

    let mut effects = turn(&mut view, &sources, Command::GoBack);
    assert_eq!(place(&view, &sources), chat(GENERAL));
    effects.extend(turn(&mut view, &sources, Command::GoBack));
    assert_eq!(place(&view, &sources), Place::Home);
    // No room was joined and no party connected to for it.
    assert_eq!(effects, []);
}

#[test]
fn a_channel_that_is_deleted_in_front_of_the_user_is_no_place_of_its_own() {
    let mut sources = two_parties();
    let mut view = at_home(&sources);
    turn(&mut view, &sources, Command::ShowView(View::Party(NIGHT)));
    turn(
        &mut view,
        &sources,
        Command::SelectChannel(ChannelId(CLIPS)),
    );
    data(&mut sources).channels = channels(&[GENERAL]);
    turn(&mut view, &sources, Command::CloseMenus);
    assert_eq!(place(&view, &sources), chat(GENERAL));
    assert_eq!(go(&mut view, &sources, Command::GoBack), Place::Home);
}

#[test]
fn the_way_back_keeps_the_draft_and_the_role_that_is_edited() {
    let sources = two_parties();
    let mut view = at_home(&sources);
    turn(&mut view, &sources, Command::ShowView(View::Party(NIGHT)));
    view.draft = "half a sentence".to_owned();
    turn(
        &mut view,
        &sources,
        Command::SelectChannel(ChannelId(CLIPS)),
    );
    assert_eq!(view.draft, "");
    let effects = turn(&mut view, &sources, Command::GoBack);
    // As a press on the channel does: the text of each channel is kept.
    assert_eq!(view.draft, "half a sentence");
    assert!(
        !(effects.iter()).any(|effect| matches!(effect, Effect::Request(_))),
        "{effects:?}"
    );

    let roles = Command::ShowPartySettings(PartySettingsPage::Roles);
    turn(&mut view, &sources, roles);
    let hoist = Command::Admin(AdminCommand::SetRoleHoisted(true));
    turn(&mut view, &sources, hoist);
    let edited = view.admin.role_draft.clone();
    assert!(edited.is_some());
    let page = place(&view, &sources);
    assert_eq!(go(&mut view, &sources, Command::GoBack), chat(GENERAL));
    assert_eq!(go(&mut view, &sources, Command::GoForward), page);
    assert_eq!(view.admin.role_draft, edited);
}

#[test]
fn nothing_is_gone_back_to_in_the_first_run() {
    let sources = two_parties();
    let mut view = at_home(&sources);
    turn(&mut view, &sources, Command::ShowView(View::Settings));
    view.onboarding = ViewState::new(false, "Mila").onboarding;
    assert!(view.onboarding.is_some());
    turn(&mut view, &sources, Command::GoBack);
    view.onboarding = None;
    assert_eq!(view.view, View::Settings);
}

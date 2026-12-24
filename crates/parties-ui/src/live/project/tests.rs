//! The projection, on sources made by hand.

use core::time::Duration;
use std::sync::Arc;

use parties_core::video::Codec;
use parties_core::{
    ConnectionState, DisconnectReason, Reach, ServerAnswer, ServerDetails, ShareKind as VideoKind,
    VideoStream,
};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind, TrackKind, overwrite::Target};

use super::super::testing::{
    EVERYONE, GENERAL, JONAS, LOBBY, ME, MY_SESSION, NOW, channel, data, member, one_party,
    party_data, role, sources, stream, streams, table, voice_state,
};
use super::super::view::ViewState;
use super::*;
use crate::model::{
    Access, AdminChannel, AuditActor, AuditCategory, AuditPart, CenterView, CodeStatus,
    CodecChoice, MemberActions, MemberFilter, OverrideState, PartySettingsPage, RoleColor, RoleId,
    RoleKind, RoomActivity, RoomId, SettingsPage, StreamSource, ToastKind, UserId,
};

/// The window on the party with the id 1.
fn on_party() -> ViewState {
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(1);
    view.view = View::Party(PartyId(1));
    view
}

fn names(members: &[crate::model::Member]) -> Vec<&str> {
    members.iter().map(|member| member.name.as_str()).collect()
}

// --- Home and the switcher ---

#[test]
fn a_party_of_the_database_without_a_session_is_offline_on_home() {
    let mut sources = sources(vec![(1, "Night Shift", None), (2, "Old Guild", None)]);
    sources.client.parties[0].last_connected_ms = Some(NOW - 3 * 86_400_000);
    let view = ViewState::new(true, "Mila");

    let state = project(&sources, &view, NOW);

    assert_eq!(state.switcher.view, View::Home);
    assert_eq!(state.switcher.connected, None);
    let tabs: Vec<_> = state
        .switcher
        .parties
        .iter()
        .map(|tab| (tab.id, tab.name.as_str(), tab.reachable))
        .collect();
    assert_eq!(
        tabs,
        [
            (PartyId(1), "Night Shift", true),
            (PartyId(2), "Old Guild", true)
        ]
    );
    let cards = &state.home.parties;
    assert_eq!(
        cards[0].link,
        PartyLink::Offline {
            last_seen: "3 days ago".to_owned()
        }
    );
    assert_eq!(
        cards[1].link,
        PartyLink::Offline {
            last_seen: "never".to_owned()
        }
    );
    assert_eq!(cards[0].address, "night-shift.example.org:7800");
    assert!(
        cards
            .iter()
            .all(|card| card.rooms.is_empty() && !card.locked)
    );
    // No party is in front: the party view has nothing, and the user is the
    // name of the profile.
    assert_eq!(state.party.name, "");
    assert!(state.voice_rooms.is_empty() && state.text_channels.is_empty());
    assert_eq!(state.me.name, "Mila");
    assert_eq!(state.me.user, UserId(0));
}

/// What a party answered to the server query, signed by its pinned key.
fn answered(details: Option<ServerDetails>) -> Reach {
    Reach::Online(ServerAnswer {
        name: "Night Shift".to_owned(),
        details,
        round_trip: Duration::from_millis(41),
        verified: true,
        compatible: true,
    })
}

#[test]
fn a_saved_party_that_answers_is_online_on_home_with_what_it_tells() {
    let mut sources = sources(vec![
        (1, "Night Shift", None),
        (2, "Old Guild", None),
        (3, "Cinema Sunday", None),
        (4, "Quiet Corner", None),
    ]);
    // One tells everything, one keeps its numbers to its members, one has
    // no limit, and one was not asked.
    sources.reach.insert(
        1,
        answered(Some(ServerDetails {
            users: 7,
            capacity: 32,
            needs_join_credential: true,
        })),
    );
    sources.reach.insert(2, answered(None));
    sources.reach.insert(
        3,
        answered(Some(ServerDetails {
            users: 2,
            capacity: 0,
            needs_join_credential: false,
        })),
    );

    let state = project(&sources, &ViewState::new(true, "Mila"), NOW);

    let cards = &state.home.parties;
    assert_eq!(
        cards[0].link,
        PartyLink::Reachable {
            online: Some(7),
            capacity: 32,
            latency_ms: 41
        }
    );
    assert!(cards[0].locked, "the party said that it needs a join code");
    assert_eq!(
        cards[1].link,
        PartyLink::Reachable {
            online: None,
            capacity: 0,
            latency_ms: 41
        }
    );
    assert!(!cards[1].locked, "it did not say");
    assert_eq!(
        cards[2].link,
        PartyLink::Reachable {
            online: Some(2),
            capacity: 0,
            latency_ms: 41
        }
    );
    assert!(matches!(cards[3].link, PartyLink::Offline { .. }));
    // The name of a card is the one on record: an answer is asked for how
    // the party is, not for what it is called.
    assert_eq!(cards[0].name, "Night Shift");
    assert_eq!(cards[1].name, "Old Guild");
    assert!(cards.iter().all(|card| card.rooms.is_empty()));
}

#[test]
fn a_party_that_is_silent_or_answers_with_another_key_is_not_online() {
    let mut sources = sources(vec![(1, "Night Shift", None), (2, "Old Guild", None)]);
    sources.client.parties[0].last_connected_ms = Some(NOW - 3 * 86_400_000);
    sources.client.parties[1].last_connected_ms = Some(NOW - 86_400_000);
    sources.reach.insert(1, Reach::Silent);
    // Somebody answers at the address of the second party, and not with
    // its key: nothing of that is the party's state, and the card says
    // that somebody else is there.
    sources.reach.insert(2, Reach::WrongKey);

    let state = project(&sources, &ViewState::new(true, "Mila"), NOW);

    let cards = &state.home.parties;
    assert_eq!(
        cards[0].link,
        PartyLink::Offline {
            last_seen: "3 days ago".to_owned()
        }
    );
    assert_eq!(cards[1].link, PartyLink::OtherServer);
    assert!(
        cards
            .iter()
            .all(|card| !card.locked && !card.link.is_online() && card.rooms.is_empty())
    );
    // The name and the address are those on record.
    assert_eq!(cards[1].name, "Old Guild");

    // What the client does itself says more than a query: a connect that
    // is under way, and a session.
    let mut view = ViewState::new(true, "Mila");
    view.connecting.insert(2);
    let state = project(&sources, &view, NOW);
    assert_eq!(
        state.home.parties[1].link,
        PartyLink::Reconnecting { attempt: 1 }
    );
    let mut sources = one_party();
    sources.reach.insert(1, Reach::WrongKey);
    let state = project(&sources, &ViewState::new(true, "Mila"), NOW);
    assert!(state.home.parties[0].link.is_connected());
}

#[test]
fn a_session_says_how_its_party_is_whatever_a_query_answered() {
    let mut sources = one_party();
    // An answer from before the client connected, which has not run out
    // yet.
    sources.reach.insert(
        1,
        answered(Some(ServerDetails {
            users: 99,
            capacity: 100,
            needs_join_credential: true,
        })),
    );
    let view = ViewState::new(true, "Mila");
    let state = project(&sources, &view, NOW);
    assert_eq!(
        state.home.parties[0].link,
        PartyLink::Connected {
            online: 2,
            capacity: 2,
            latency_ms: 0
        }
    );
    assert!(!state.home.parties[0].locked);

    // A party that is being connected to says so, answer or not.
    let mut sources = super::super::testing::sources(vec![(1, "Night Shift", None)]);
    sources.reach.insert(1, answered(None));
    let mut view = ViewState::new(true, "Mila");
    view.connecting.insert(1);
    let state = project(&sources, &view, NOW);
    assert_eq!(
        state.home.parties[0].link,
        PartyLink::Reconnecting { attempt: 1 }
    );
}

#[test]
fn a_connected_party_shows_its_people_and_rooms_on_home() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.voice_states = table(
        vec![
            voice_state(MY_SESSION, ME, LOBBY),
            voice_state(71, JONAS, LOBBY),
        ],
        |state| state.session_id,
    );
    Arc::make_mut(&mut party.settings).join_policy = v2::JoinPolicy::JoinCode as i32;
    Arc::make_mut(&mut party.settings).max_members = 32;

    let state = project(&sources, &ViewState::new(true, "Mila"), NOW);

    let card = &state.home.parties[0];
    assert_eq!(
        card.link,
        PartyLink::Connected {
            online: 2,
            capacity: 32,
            latency_ms: 0
        }
    );
    assert!(card.locked);
    assert_eq!(card.rooms.len(), 1);
    assert_eq!(card.rooms[0].name, "Lobby");
    assert_eq!(card.rooms[0].people, 2);
    let initials: Vec<_> = card.rooms[0]
        .avatars
        .iter()
        .map(|avatar| avatar.initials.as_str())
        .collect();
    assert_eq!(initials, ["M", "J"]);
}

#[test]
fn a_party_that_is_being_connected_says_so_and_a_failed_one_is_dimmed() {
    let sources = sources(vec![(1, "Night Shift", None), (2, "Old Guild", None)]);
    let mut view = ViewState::new(true, "Mila");
    view.connecting.insert(1);
    view.unreachable.insert(2);

    let state = project(&sources, &view, NOW);

    assert_eq!(
        state.home.parties[0].link,
        PartyLink::Reconnecting { attempt: 1 }
    );
    assert!(state.switcher.parties[0].reachable);
    assert!(!state.switcher.parties[1].reachable);
}

#[test]
fn the_identity_card_shows_the_short_fingerprint() {
    let sources = one_party();
    let state = project(&sources, &ViewState::new(true, "Mila"), NOW);
    let fingerprint = &state.home.identity.fingerprint;
    assert_eq!(fingerprint.len(), 23, "eight bytes in hex with colons");
    assert_eq!(fingerprint, &fingerprint.to_uppercase());
    assert_eq!(state.home.identity.key, KeyStorage::Device);
}

// --- Several sessions ---

#[test]
fn the_party_in_front_is_the_one_the_window_shows() {
    let mut cinema = party_data("Cinema Sunday");
    cinema.channels = table(vec![channel(900, ChannelKind::Text, "films")], |channel| {
        channel.id
    });
    let sources = sources(vec![
        (1, "Night Shift", Some(party_data("Night Shift"))),
        (2, "Cinema Sunday", Some(cinema)),
    ]);
    let mut view = on_party();

    let night = project(&sources, &view, NOW);
    assert_eq!(night.party.name, "Night Shift");
    assert_eq!(night.switcher.connected, Some(PartyId(1)));
    assert_eq!(night.text_channels[0].name, "general");

    view.front = Some(2);
    view.view = View::Party(PartyId(2));
    let cinema = project(&sources, &view, NOW);
    assert_eq!(cinema.party.name, "Cinema Sunday");
    assert_eq!(cinema.switcher.connected, Some(PartyId(2)));
    assert_eq!(cinema.text_channels[0].name, "films");
    assert_eq!(cinema.selected_channel, ChannelId(900));
    // Home lists both as connected, whichever is in front.
    assert!(
        cinema
            .home
            .parties
            .iter()
            .all(|card| card.link.is_connected())
    );
}

#[test]
fn a_view_of_a_party_that_left_the_list_is_home() {
    let sources = one_party();
    let mut view = on_party();
    view.view = View::Party(PartyId(44));
    assert_eq!(project(&sources, &view, NOW).switcher.view, View::Home);
}

// --- Reconnect ---

#[test]
fn a_lost_session_shows_the_banner_until_it_is_back() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.connection = ConnectionState::Reconnecting {
        attempt: 2,
        retry_in: Duration::from_millis(3200),
    };
    party.voice.channel_id = Some(LOBBY);
    let view = on_party();

    let lost = project(&sources, &view, NOW);
    let banner = lost.reconnecting.expect("the banner is shown");
    assert_eq!(banner.title(), "Reconnecting to Night Shift, attempt 2");
    assert_eq!(banner.detail(), "Next try in 4 s. You will rejoin Lobby.");
    assert_eq!(
        lost.home.parties[0].link,
        PartyLink::Reconnecting { attempt: 2 }
    );
    assert!(!lost.switcher.parties[0].reachable);
    // The state as of the moment the connection was lost stays on show.
    assert_eq!(lost.party.name, "Night Shift");

    data(&mut sources).connection = ConnectionState::Connected;
    let back = project(&sources, &view, NOW);
    assert_eq!(back.reconnecting, None);
    assert!(back.home.parties[0].link.is_connected());
}

#[test]
fn the_banner_is_about_the_party_in_front_when_two_are_lost() {
    let mut first = party_data("Night Shift");
    first.connection = ConnectionState::Reconnecting {
        attempt: 5,
        retry_in: Duration::ZERO,
    };
    let mut second = party_data("Cinema Sunday");
    second.connection = ConnectionState::Reconnecting {
        attempt: 1,
        retry_in: Duration::from_secs(1),
    };
    let sources = sources(vec![
        (1, "Night Shift", Some(first)),
        (2, "Cinema Sunday", Some(second)),
    ]);
    let mut view = on_party();
    view.front = Some(2);

    let banner = project(&sources, &view, NOW).reconnecting.unwrap();
    assert_eq!(banner.party_id, Some(PartyId(2)));
    assert_eq!(banner.rejoin, None);

    // With no party in front it is the first that is trying.
    view.front = None;
    let banner = project(&sources, &view, NOW).reconnecting.unwrap();
    assert_eq!(
        (banner.party.as_str(), banner.next_try.as_str()),
        ("Night Shift", "now")
    );
}

#[test]
fn a_session_that_stays_disconnected_is_offline() {
    let mut sources = one_party();
    data(&mut sources).connection = ConnectionState::Disconnected(DisconnectReason::Flapping);
    let state = project(&sources, &on_party(), NOW);
    assert!(matches!(
        state.home.parties[0].link,
        PartyLink::Offline { .. }
    ));
    assert_eq!(state.reconnecting, None);
}

// --- Identifiers ---

#[test]
fn identifiers_above_32_bits_come_through_whole() {
    let big = u64::from(u32::MAX) + 1000;
    let mut party = party_data("Night Shift");
    party.user_id = big + 1;
    party.me = Arc::new(member(big + 1, "Mila"));
    party.members = table(
        vec![member(big + 1, "Mila"), member(big + 2, "Jonas")],
        |member| member.user_id,
    );
    party.channels = table(
        vec![
            channel(big + 10, ChannelKind::Voice, "Lobby"),
            channel(big + 11, ChannelKind::Text, "general"),
        ],
        |channel| channel.id,
    );
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::EMPTY),
            role(big + 20, "Moderator", 1, Permissions::KICK_MEMBERS),
        ],
        |role| role.id,
    );
    party.voice_states = table(vec![voice_state(big + 30, big + 2, big + 10)], |state| {
        state.session_id
    });
    let sources = sources(vec![(big + 40, "Night Shift", Some(party))]);
    let mut view = ViewState::new(true, "Mila");
    view.front = Some(big + 40);
    view.view = View::Party(PartyId(big + 40));

    let state = project(&sources, &view, NOW);

    assert_eq!(state.switcher.view, View::Party(PartyId(big + 40)));
    assert_eq!(state.me.user, UserId(big + 1));
    assert_eq!(state.voice_rooms[0].id, RoomId(big + 10));
    assert_eq!(state.voice_rooms[0].members[0].user, UserId(big + 2));
    assert_eq!(state.selected_channel, ChannelId(big + 11));
    assert!(
        state
            .party_admin
            .roles
            .list
            .iter()
            .any(|role| role.id == RoleId(big + 20))
    );
}

#[test]
fn rows_in_another_order_give_the_same_projection() {
    let rows = |reverse: bool| {
        let mut party = party_data("Night Shift");
        let mut members = vec![
            member(ME, "Mila"),
            member(JONAS, "Jonas"),
            member(9, "anna"),
            member(10, "Zed"),
        ];
        let mut channels = vec![
            channel(LOBBY, ChannelKind::Voice, "Lobby"),
            channel(52, ChannelKind::Voice, "Quiet"),
            channel(GENERAL, ChannelKind::Text, "general"),
            channel(53, ChannelKind::Text, "clips"),
        ];
        let mut roles = vec![
            role(EVERYONE, "everyone", 0, Permissions::EMPTY),
            role(101, "Moderator", 2, Permissions::KICK_MEMBERS),
            role(102, "Regular", 1, Permissions::EMPTY),
        ];
        let mut voices = vec![
            voice_state(71, JONAS, LOBBY),
            voice_state(72, 9, LOBBY),
            voice_state(73, 10, 52),
        ];
        if reverse {
            members.reverse();
            channels.reverse();
            roles.reverse();
            voices.reverse();
        }
        party.members = table(members, |member| member.user_id);
        party.channels = table(channels, |channel| channel.id);
        party.roles = table(roles, |role| role.id);
        party.voice_states = table(voices, |state| state.session_id);
        party.member_count = 4;
        sources(vec![(1, "Night Shift", Some(party))])
    };
    let view = on_party();
    let forwards = project(&rows(false), &view, NOW);
    let backwards = project(&rows(true), &view, NOW);
    assert_eq!(forwards, backwards);
    // And the order is the one the lists have: by position and id, by rank,
    // by name whatever its case.
    let rooms: Vec<_> = forwards.voice_rooms.iter().map(|room| room.id).collect();
    assert_eq!(rooms, [RoomId(LOBBY), RoomId(52)]);
    assert_eq!(
        names(&forwards.members.groups[0].members),
        ["anna", "Jonas", "Mila", "Zed"]
    );
}

// --- The party in front ---

#[test]
fn the_header_says_whether_the_user_owns_the_party() {
    let mut sources = one_party();
    let view = on_party();
    assert!(!project(&sources, &view, NOW).party.owned);
    data(&mut sources).owner_id = ME;
    let state = project(&sources, &view, NOW);
    assert!(state.party.owned);
    assert_eq!((state.party.online, state.party.capacity), (2, 2));
}

#[test]
fn channels_follow_their_position() {
    let mut sources = one_party();
    let mut late = channel(60, ChannelKind::Text, "late");
    late.position = 5;
    let mut early = channel(61, ChannelKind::Text, "early");
    early.position = 0;
    let mut general = channel(GENERAL, ChannelKind::Text, "general");
    general.position = 2;
    data(&mut sources).channels = table(vec![late, early, general], |channel| channel.id);

    let state = project(&sources, &on_party(), NOW);
    let order: Vec<_> = state
        .text_channels
        .iter()
        .map(|channel| channel.name.as_str())
        .collect();
    assert_eq!(order, ["early", "general", "late"]);
    assert!(state.voice_rooms.is_empty());
}

#[test]
fn a_channel_with_a_newer_message_than_the_marker_is_unread() {
    let mut sources = one_party();
    data(&mut sources).read_states = table(
        vec![v2::ReadState {
            channel_id: GENERAL,
            last_read_id: 4,
            last_message_id: 9,
            mention_count: 0,
        }],
        |marker| marker.channel_id,
    );
    assert!(project(&sources, &on_party(), NOW).text_channels[0].unread);
}

#[test]
fn the_open_channel_is_the_chosen_one_then_the_last_then_the_default() {
    let mut sources = one_party();
    data(&mut sources).channels = table(
        vec![
            channel(GENERAL, ChannelKind::Text, "general"),
            channel(52, ChannelKind::Text, "clips"),
            channel(53, ChannelKind::Text, "links"),
            channel(54, ChannelKind::Text, "news"),
        ],
        |channel| channel.id,
    );
    let mut view = on_party();
    let open = |sources: &Sources, view: &ViewState| project(sources, view, NOW).selected_channel;

    // Nothing is known: the first of the list.
    assert_eq!(open(&sources, &view), ChannelId(GENERAL));
    // The party names where new members land.
    Arc::make_mut(&mut data(&mut sources).settings).default_channel_id = 54;
    assert_eq!(open(&sources, &view), ChannelId(54));
    // The database remembers where the user was.
    sources.client.parties[0].last_channel = Some(53);
    assert_eq!(open(&sources, &view), ChannelId(53));
    // The user chose one in this run.
    view.selected_channel.insert(1, 52);
    let state = project(&sources, &view, NOW);
    assert_eq!(state.selected_channel, ChannelId(52));
    assert_eq!(state.chat.channel, ChannelId(52));
    assert_eq!(state.chat.name, "clips");
    assert!(state.chat.items.is_empty());
    // A choice that is gone falls back.
    view.selected_channel.insert(1, 999);
    assert_eq!(open(&sources, &view), ChannelId(53));
}

#[test]
fn a_room_lists_who_is_in_it_and_what_they_do() {
    let mut sources = one_party();
    let party = data(&mut sources);
    let mut muted = voice_state(71, JONAS, LOBBY);
    muted.self_muted = true;
    let mut deaf = voice_state(72, 9, LOBBY);
    deaf.self_deafened = true;
    let mut silenced = member(10, "Zed");
    silenced.server_muted = true;
    party.members = table(
        vec![
            member(ME, "Mila"),
            member(JONAS, "Jonas"),
            member(9, "Anna"),
            silenced,
            member(11, "Kai"),
        ],
        |member| member.user_id,
    );
    party.voice_states = table(
        vec![
            voice_state(MY_SESSION, ME, LOBBY),
            muted,
            deaf,
            voice_state(73, 10, LOBBY),
            voice_state(74, 11, LOBBY),
            // A second device of the same member is not a second person.
            voice_state(75, 11, LOBBY),
        ],
        |state| state.session_id,
    );
    party.tracks = [(
        5,
        v2::Track {
            id: 5,
            kind: TrackKind::Screen as i32,
            session_id: 74,
            user_id: 11,
            channel_id: LOBBY,
            codec: v2::VideoCodec::Av1 as i32,
            height: 1440,
            ..v2::Track::default()
        },
    )]
    .into_iter()
    .collect();
    // The room is the user's own: the session lists its streams.
    party.streams = streams(vec![VideoStream {
        session_id: 74,
        codec: Some(Codec::Av1),
        width: 2560,
        height: 1440,
        ..stream(5, 11, VideoKind::Screen)
    }]);

    let state = project(&sources, &on_party(), NOW);
    let room = &state.voice_rooms[0];
    let people: Vec<_> = room
        .members
        .iter()
        .map(|member| (member.name.as_str(), member.activity))
        .collect();
    assert_eq!(
        people,
        [
            ("Mila", RoomActivity::Listening),
            ("Jonas", RoomActivity::Muted),
            ("Anna", RoomActivity::Deafened),
            ("Zed", RoomActivity::Muted),
            ("Kai", RoomActivity::SharingScreen),
        ]
    );
    assert_eq!(room.streams.len(), 1);
    assert_eq!(room.streams[0].owner, UserId(11));
    assert_eq!(room.streams[0].source, StreamSource::Screen);
    assert_eq!(room.streams[0].quality, "1440p, AV1");
    assert_eq!(
        (state.me.room.as_ref()).map(|room| (room.name.as_str(), room.party_id)),
        Some(("Lobby", PartyId(1)))
    );
    // The members panel says where they are.
    let kai = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .find(|member| member.name == "Kai")
        .unwrap();
    assert_eq!(kai.status, "Sharing a screen");
    assert!(!kai.speaking);
}

#[test]
fn the_users_own_mute_is_theirs_before_the_server_says_so() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    party.voice.muted = true;

    let state = project(&sources, &on_party(), NOW);
    assert!(state.me.muted && !state.me.deafened);
    assert_eq!(
        state.voice_rooms[0].members[0].activity,
        RoomActivity::Muted
    );

    data(&mut sources).voice.deafened = true;
    let state = project(&sources, &on_party(), NOW);
    assert_eq!(
        state.voice_rooms[0].members[0].activity,
        RoomActivity::Deafened
    );
}

#[test]
fn the_middle_panel_shows_the_room_only_while_the_user_is_in_one() {
    let mut sources = one_party();
    let mut view = on_party();
    view.center = CenterView::Room;
    assert_eq!(project(&sources, &view, NOW).center, CenterView::Chat);
    data(&mut sources).voice_states = table(vec![voice_state(MY_SESSION, ME, LOBBY)], |state| {
        state.session_id
    });
    assert_eq!(project(&sources, &view, NOW).center, CenterView::Room);
}

#[test]
fn the_members_panel_groups_by_listed_role_then_online_then_offline() {
    let mut sources = one_party();
    let party = data(&mut sources);
    let mut moderators = role(101, "Moderators", 2, Permissions::KICK_MEMBERS);
    moderators.hoisted = true;
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::EMPTY),
            moderators,
            role(102, "Regular", 1, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    let mut jonas = member(JONAS, "Jonas");
    jonas.role_ids = vec![101, 102];
    let mut anna = member(9, "Anna");
    anna.role_ids = vec![102];
    anna.presence = v2::Presence::Idle as i32;
    let mut zed = member(10, "Zed");
    zed.presence = v2::Presence::Offline as i32;
    zed.last_seen_at_ms = u64::try_from(NOW - 86_400_000 - 3_600_000).unwrap();
    // A moderator who is offline is listed with the offline, not with the
    // moderators.
    let mut kai = member(11, "Kai");
    kai.role_ids = vec![101];
    kai.presence = v2::Presence::Offline as i32;
    party.members = table(vec![member(ME, "Mila"), jonas, anna, zed, kai], |member| {
        member.user_id
    });
    party.member_count = 5;

    let list = project(&sources, &on_party(), NOW).members;
    let groups: Vec<_> = list
        .groups
        .iter()
        .map(|group| (group.title.as_str(), group.count, names(&group.members)))
        .collect();
    assert_eq!(
        groups,
        [
            ("Moderators", Some(1), vec!["Jonas"]),
            ("Online", Some(2), vec!["Anna", "Mila"]),
            ("Offline", Some(2), vec!["Kai", "Zed"]),
        ]
    );
    assert_eq!(list.hidden, 0);
    assert_eq!(list.groups[1].members[0].status, "Idle");
    assert_eq!(list.groups[2].members[1].status, "Last seen yesterday");
}

#[test]
fn a_large_party_counts_the_offline_members_it_does_not_list() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.members_partial = true;
    party.member_count = 250;

    let list = project(&sources, &on_party(), NOW).members;
    let offline = list.groups.last().unwrap();
    assert_eq!(offline.title, "Offline");
    assert_eq!(offline.count, Some(248));
    assert!(offline.members.is_empty());
    assert_eq!(list.hidden, 248);
}

#[test]
fn the_user_goes_by_their_nickname_in_the_party() {
    let mut sources = one_party();
    let mut me = member(ME, "Mila");
    me.nickname = "Night Owl".to_owned();
    me.presence = v2::Presence::DoNotDisturb as i32;
    data(&mut sources).members = table(vec![me, member(JONAS, "Jonas")], |member| member.user_id);

    let state = project(&sources, &on_party(), NOW);
    assert_eq!(state.me.name, "Night Owl");
    assert_eq!(state.me.avatar.initials, "N");
    assert_eq!(state.me.presence, Presence::DoNotDisturb);
    assert_eq!(state.me.latency_ms, None);
    assert_eq!(
        state.profile.party_names[0].nickname.as_deref(),
        Some("Night Owl")
    );
    assert!(state.profile.party_names[0].connected);
}

#[test]
fn the_card_of_a_member_says_who_they_are_here() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::EMPTY),
            role(101, "Moderator", 2, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    let mut jonas = member(JONAS, "Jonas");
    jonas.role_ids = vec![101];
    jonas.server_muted = true;
    party.members = table(vec![member(ME, "Mila"), jonas], |member| member.user_id);
    party.voice_states = table(vec![voice_state(71, JONAS, LOBBY)], |state| {
        state.session_id
    });
    party.server_permissions |= Permissions::KICK_MEMBERS;
    let mut view = on_party();
    view.profile_card = Some(JONAS);
    sources.audio.users.insert(
        (crate::live::SessionKey(1), JONAS),
        parties_core::UserAudio {
            volume: 1.4,
            muted: true,
        },
    );

    let card = project(&sources, &view, NOW)
        .profile_card
        .expect("the card is open");
    assert_eq!(card.name, "Jonas");
    assert!(!card.is_self);
    assert_eq!(card.role, Some(RoleId(101)));
    assert_eq!(card.status, "Online, in Lobby");
    assert_eq!(card.member_since, "9 Oct 2025");
    assert_eq!((card.volume, card.muted_for_me), (140, true));
    assert!(card.server_muted);
    // Jonas outranks Mila: she may kick, but not him.
    assert_eq!(card.actions, MemberActions::default());
    // What a member's record does not carry is empty, not made up.
    assert_eq!(card.fingerprint, "");
    assert_eq!(card.joined_with, "");

    // Nobody moderates themself, and a card of someone who is gone closes.
    view.profile_card = Some(ME);
    let own = project(&sources, &view, NOW).profile_card.unwrap();
    assert!(own.is_self && !own.actions.moderates());
    view.profile_card = Some(4242);
    assert_eq!(project(&sources, &view, NOW).profile_card, None);
}

#[test]
fn what_has_no_source_is_neutral() {
    let sources = one_party();
    let state = project(&sources, &on_party(), NOW);
    assert_eq!(state.stream_view, None);
    assert_eq!(state.share, None);
    assert_eq!(state.me.streams, crate::model::Streams::default());
    assert_eq!(state.voice.input_level, 0.0);
    // The engine has not said yet which encoders the machine has.
    assert_eq!(state.video.encoder, VideoSettings::looking_for_encoder());
    assert_eq!(state.profile.picture, None);
    assert!(state.me.avatar.picture.is_none());
}

#[test]
fn notices_keep_their_order() {
    let mut view = ViewState::new(true, "Mila");
    view.done("first", NOW);
    view.failed("second", NOW);
    let toasts = project(&one_party(), &view, NOW).toasts;
    let shown: Vec<_> = toasts
        .iter()
        .map(|toast| (toast.id, toast.text.as_str(), toast.kind.clone()))
        .collect();
    assert_eq!(
        shown,
        [
            (1, "first", ToastKind::Done),
            (2, "second", ToastKind::Failed)
        ]
    );
}

// --- Settings ---

#[test]
fn the_settings_of_the_database_are_what_the_pages_show() {
    let mut sources = one_party();
    let settings = &mut sources.client.settings;
    settings.appearance.light = stored::Light::Ocean;
    settings.appearance.backdrop_blur = false;
    settings.video.share_bitrate_kbps = 7500;
    settings.video.codec = stored::CodecChoice::H265;
    settings.app.close_to_tray = false;
    settings.app.notify_streams = true;
    settings.appearance.show_chat_images = false;
    settings.app.recent_emoji = vec!["\u{1f525}".to_owned()];
    // The Voice and audio page is the engine's.
    let audio = &mut sources.audio;
    audio.settings.input_mode = stored::InputMode::PushToTalk;
    audio.settings.sensitivity = 0.5;
    audio.settings.output_volume = 0.8;
    audio.input.devices = vec![parties_core::DeviceInfo::new("yeti", "Blue Yeti")];
    audio.input.choice = parties_core::DeviceChoice::Specific(parties_core::DeviceId::new("yeti"));
    let mut view = ViewState::new(true, "Mila");
    view.settings_page = SettingsPage::Appearance;

    let state = project(&sources, &view, NOW);

    assert_eq!(state.light, LightId::Ocean);
    assert!(!state.backdrop_blur);
    assert_eq!(state.settings_page, SettingsPage::Appearance);
    assert_eq!(state.voice.input_mode, InputMode::PushToTalk);
    assert_eq!(
        (state.voice.sensitivity_db, state.voice.output_volume),
        (-30, 80)
    );
    assert_eq!(state.voice.input_device, "Blue Yeti");
    assert_eq!(state.voice.output_device, "System default");
    assert_eq!(state.video.share_bitrate_mbps, 8);
    assert_eq!(state.video.codec, CodecChoice::H265);
    assert_eq!(state.video.camera_resolution, "1280 \u{d7} 720 (720p)");
    assert!(!state.app.is_on(AppSwitch::CloseToTray));
    assert!(state.app.is_on(AppSwitch::NotifyStreams));
    assert!(!state.show_chat_images);
    assert_eq!(state.recent_emoji, ["\u{1f525}"]);
    assert_eq!(state.profile.display_name, "Mila");
}

#[test]
fn every_light_has_its_name_in_the_database() {
    for light in LightId::ALL {
        assert_eq!(light_id(stored_light(light)), light);
    }
    assert_eq!(mbps(500), 1);
    assert_eq!(mbps(2000), 2);
    assert_eq!(mbps(20_000), 20);
}

// --- Party settings ---

fn with_roles() -> Sources {
    let mut sources = one_party();
    let party = data(&mut sources);
    let mut moderator = role(101, "Moderator", 2, Permissions::KICK_MEMBERS);
    moderator.color = 0x00E8_619B;
    moderator.hoisted = true;
    party.roles = table(
        vec![
            // Speaking takes being allowed into the room.
            role(
                EVERYONE,
                "everyone",
                0,
                Permissions::VIEW_CHANNEL | Permissions::CONNECT | Permissions::SPEAK,
            ),
            moderator,
            role(102, "Regular", 1, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    let mut jonas = member(JONAS, "Jonas");
    jonas.role_ids = vec![101];
    party.members = table(
        vec![member(ME, "Mila"), jonas, member(1, "Olga")],
        |member| member.user_id,
    );
    party.member_count = 3;
    sources
}

#[test]
fn the_role_list_leads_with_the_owner_and_ends_with_everyone() {
    let roles = project(&with_roles(), &on_party(), NOW).party_admin.roles;
    let list: Vec<_> = roles
        .list
        .iter()
        .map(|role| (role.name.as_str(), role.kind, role.member_count))
        .collect();
    assert_eq!(
        list,
        [
            ("Owner", RoleKind::Owner, 1),
            ("Moderator", RoleKind::Custom, 1),
            ("Regular", RoleKind::Custom, 0),
            ("everyone", RoleKind::Everyone, 3),
        ]
    );
    assert_eq!(roles.list[0].holders[0].name, "Olga");
    assert_eq!(roles.list[1].color, RoleColor::Pink);
    assert_eq!(roles.list[1].holders[0].name, "Jonas");
    assert!(roles.list[3].holders.is_empty());
    // The editor starts on the first role anyone edits, saved.
    assert_eq!(roles.draft.id, RoleId(101));
    assert!(!roles.unsaved());
}

#[test]
fn the_draft_of_the_role_editor_is_the_users_until_it_is_saved() {
    let sources = with_roles();
    let mut view = on_party();
    let saved = project(&sources, &view, NOW).party_admin.roles.list[2].clone();
    let mut draft = saved.clone();
    draft.permissions |= Permissions::BAN_MEMBERS;
    view.admin.role_draft = Some(draft);

    let roles = project(&sources, &view, NOW).party_admin.roles;
    assert_eq!(roles.draft.id, RoleId(102));
    assert_eq!(
        roles.change_summary().as_deref(),
        Some("Ban members turned on for Regular")
    );

    // What the user types into the name field is the name of the draft.
    view.admin.role_name_typed = Some("Veteran".to_owned());
    let roles = project(&sources, &view, NOW).party_admin.roles;
    assert_eq!(roles.draft.name, "Veteran");
    assert_eq!(
        roles.change_summary().as_deref(),
        Some("2 changes to Regular")
    );

    // A draft of a role that is gone gives way to the first role.
    view.admin.role_name_typed = None;
    view.admin.role_draft.as_mut().unwrap().id = RoleId(555);
    assert_eq!(
        project(&sources, &view, NOW).party_admin.roles.draft.id,
        RoleId(101)
    );
}

#[test]
fn a_colour_of_the_wire_is_the_nearest_swatch() {
    for color in RoleColor::ALL {
        assert_eq!(role_color(wire_color(color)), color);
    }
    assert_eq!(role_color(0), RoleColor::Grey);
    assert_eq!(role_color(0x00FF_0000), RoleColor::Red);
    assert_eq!(role_color(0x0000_00FF), RoleColor::Blue);
}

#[test]
fn the_members_page_lists_the_directory_and_the_loaded_pages_by_rank() {
    let mut sources = with_roles();
    data(&mut sources).member_count = 4;
    let mut view = on_party();
    let mut paged = member(30, "Bea");
    paged.presence = v2::Presence::Offline as i32;
    paged.role_ids = vec![102];
    let pages = view.admin.pages.entry(1).or_default();
    pages.members.insert(30, paged);
    // A page repeats a member the directory has: the directory's row stands.
    pages.members.insert(JONAS, member(JONAS, "Stale Jonas"));
    view.admin.member_filter = MemberFilter::Online;
    view.admin.member_menu = Some(JONAS);

    let members = project(&sources, &view, NOW).party_admin.members;
    let rows: Vec<_> = members
        .rows
        .iter()
        .map(|row| (row.name.as_str(), row.role, row.is_self))
        .collect();
    assert_eq!(
        rows,
        [
            ("Jonas", RoleId(101), false),
            ("Bea", RoleId(102), false),
            ("Mila", RoleId(EVERYONE), true),
            ("Olga", RoleId(EVERYONE), false),
        ]
    );
    assert_eq!((members.total, members.online), (4, 3));
    assert_eq!(members.filter, MemberFilter::Online);
    assert_eq!(members.menu, Some(UserId(JONAS)));
    assert_eq!(members.rows[0].last_seen, "Online now");
    assert_eq!(members.rows[1].last_seen, "Offline");
    assert_eq!(members.rows[0].joined, "9 Oct 2025");
}

#[test]
fn join_codes_and_bans_are_known_by_handles() {
    let sources = with_roles();
    let mut view = on_party();
    let big = u64::from(u32::MAX) + 5;
    let pages = view.admin.pages.entry(1).or_default();
    pages.codes = vec![
        v2::JoinCode {
            id: big,
            label: "For Nadia".to_owned(),
            creator_id: ME,
            expires_at_ms: u64::try_from(NOW + 86_400_000).unwrap(),
            role_ids: vec![102],
            state: v2::JoinCodeState::Active as i32,
            ..v2::JoinCode::default()
        },
        v2::JoinCode {
            id: 12,
            creator_id: JONAS,
            state: v2::JoinCodeState::Spent as i32,
            redeemed_by: vec![1],
            ..v2::JoinCode::default()
        },
    ];
    pages.bans = vec![v2::Ban {
        id: big + 1,
        user_id: 77,
        display_name: "IceTroll".to_owned(),
        actor_id: JONAS,
        reason: "Harassment".to_owned(),
        expires_at_ms: u64::try_from(NOW + 7 * 86_400_000).unwrap(),
    }];
    pages.name_rows();
    let handle = pages.handles.get(big).unwrap();

    let admin = project(&sources, &view, NOW).party_admin;
    let codes = &admin.join_codes.codes;
    assert_eq!(codes.len(), 2);
    assert_eq!(codes[0].id, handle);
    assert_eq!(codes[0].status, CodeStatus::Unused);
    assert!(codes[0].mine);
    assert_eq!(codes[0].role, RoleId(102));
    assert_eq!(codes[0].expires, "in 24 hours");
    assert_eq!(codes[0].note, "For Nadia");
    assert_eq!(codes[0].prefix, "");
    assert_eq!(codes[1].status, CodeStatus::Used);
    assert_eq!(codes[1].creator, "Jonas");
    assert_eq!(codes[1].note, "by Olga");
    assert_eq!(codes[1].expires, "");
    assert_eq!(codes[1].role, RoleId(EVERYONE));
    assert_ne!(codes[0].id, codes[1].id);

    assert_eq!(admin.bans.len(), 1);
    assert_eq!(admin.bans[0].name.as_deref(), Some("IceTroll"));
    assert_eq!(admin.bans[0].reason, "Harassment, until 21 Mar 2026");
    assert!(admin.bans[0].by.starts_with("Jonas, "));
    assert_eq!(
        view.admin.pages[&1].handles.id(admin.bans[0].id),
        Some(big + 1)
    );
}

#[test]
fn an_audit_entry_reads_as_a_sentence() {
    let sources = with_roles();
    let mut view = on_party();
    let pages = view.admin.pages.entry(1).or_default();
    pages.audit = vec![
        v2::AuditEntry {
            id: 900,
            actor_id: JONAS,
            action: v2::AuditAction::MemberKicked as i32,
            target: Some(v2::AuditTarget {
                kind: v2::AuditTargetKind::Member as i32,
                id: 55,
                name: "Maks".to_owned(),
            }),
            reason: "spam".to_owned(),
            ..v2::AuditEntry::default()
        },
        v2::AuditEntry {
            id: 800,
            actor_id: 0,
            action: v2::AuditAction::MemberTimeoutEnded as i32,
            ..v2::AuditEntry::default()
        },
        v2::AuditEntry {
            id: 700,
            actor_id: 4040,
            action: 9999,
            ..v2::AuditEntry::default()
        },
    ];
    pages.audit_has_older = true;

    let audit = project(&sources, &view, NOW).party_admin.audit;
    assert!(audit.has_older);
    assert_eq!(audit.entries[0].actor.name(), "Jonas");
    assert_eq!(
        audit.entries[0].action,
        [
            AuditPart::Text("kicked Maks".to_owned()),
            AuditPart::Text(": spam".to_owned())
        ]
    );
    assert_eq!(audit.entries[0].category, AuditCategory::Members);
    assert_eq!(audit.entries[1].actor, AuditActor::Server);
    assert_eq!(
        audit.entries[1].action,
        [AuditPart::Text("ended the timeout of a member".to_owned())]
    );
    // An action and an actor this version does not know still read.
    assert_eq!(audit.entries[2].actor.name(), "A former member");
    assert_eq!(
        audit.entries[2].action,
        [AuditPart::Text(
            "did something this version does not know".to_owned()
        )]
    );
}

#[test]
fn the_channels_page_lists_everyone_first_and_checks_the_users_permission() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    let mut lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    lobby.user_limit = 8;
    lobby.overwrites = vec![v2::Overwrite {
        target: Some(Target::RoleId(101)),
        allow: Permissions::SPEAK.bits(),
        deny: 0,
    }];
    party.channels = table(
        vec![lobby, channel(GENERAL, ChannelKind::Text, "general")],
        |channel| channel.id,
    );
    party.voice_states = table(vec![voice_state(71, JONAS, LOBBY)], |state| {
        state.session_id
    });
    let mut view = on_party();
    view.admin.channel_name = "Lobby".to_owned();

    let channels = project(&sources, &view, NOW).party_admin.channels;
    assert_eq!(channels.selected, AdminChannel::Voice(RoomId(LOBBY)));
    assert_eq!(channels.name, "Lobby");
    assert_eq!(channels.user_limit, "8");
    assert_eq!(channels.people_now, 1);
    let overridden: Vec<_> = channels.overrides.iter().map(|entry| entry.role).collect();
    assert_eq!(overridden, [RoleId(EVERYONE), RoleId(101)]);
    assert_eq!(channels.target, RoleId(EVERYONE));
    assert_eq!(
        channels.overrides[1].state(Permissions::SPEAK),
        OverrideState::Allow
    );
    // The user holds `everyone` only, which may speak.
    assert_eq!(channels.effective.member, "Mila");
    assert_eq!(channels.effective.permission, "Speak");
    assert!(channels.effective.allowed);
    assert_eq!(channels.effective.reason, "Decided by what everyone may do");
}

#[test]
fn an_override_of_everyone_decides_against_the_role() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    let mut lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    lobby.overwrites = vec![v2::Overwrite {
        target: Some(Target::RoleId(EVERYONE)),
        allow: 0,
        deny: Permissions::SPEAK.bits(),
    }];
    party.channels = table(vec![lobby], |channel| channel.id);
    let view = on_party();

    let check = project(&sources, &view, NOW).party_admin.channels.effective;
    assert!(!check.allowed);
    assert_eq!(
        check.reason,
        "Decided by the everyone override in this channel"
    );

    // The owner is above every override.
    data(&mut sources).owner_id = ME;
    let check = project(&sources, &view, NOW).party_admin.channels.effective;
    assert!(check.allowed);
    assert_eq!(check.reason, "Decided by owning the party");
}

#[test]
fn a_text_channel_checks_sending_and_a_role_the_user_added_is_listed() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::VIEW_CHANNEL),
            role(101, "Moderator", 2, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    let mut view = on_party();
    view.admin.channel = Some(AdminChannel::Text(ChannelId(GENERAL)));
    view.admin.extra_overrides = vec![RoleId(101)];
    view.admin.override_target = Some(RoleId(101));

    let channels = project(&sources, &view, NOW).party_admin.channels;
    assert_eq!(channels.selected, AdminChannel::Text(ChannelId(GENERAL)));
    assert_eq!(channels.target, RoleId(101));
    assert_eq!(channels.overrides.len(), 2);
    assert_eq!(channels.effective.permission, "Send messages");
    assert!(!channels.effective.allowed);
    assert_eq!(channels.effective.reason, "No role of Mila grants it");
}

#[test]
fn overview_counts_what_the_session_mirrors() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    party.voice_states = table(
        vec![voice_state(71, JONAS, LOBBY), voice_state(72, JONAS, LOBBY)],
        |state| state.session_id,
    );
    Arc::make_mut(&mut party.settings).description = "Late hours".to_owned();
    Arc::make_mut(&mut party.settings).default_channel_id = GENERAL;
    Arc::make_mut(&mut party.settings).max_unused_join_codes_per_member = 5;
    let mut view = on_party();
    view.admin.name = "Night Shift".to_owned();
    view.admin.description = "Late hours".to_owned();

    let admin = project(&sources, &view, NOW).party_admin;
    assert_eq!(admin.name, "Night Shift");
    assert_eq!(admin.description, "Late hours");
    assert_eq!(admin.address, "night.example.org:7800");
    assert_eq!(admin.fingerprint.len(), 23);
    assert_eq!(admin.default_channel, "general");
    assert_eq!(admin.join_codes.unused_per_member, "5 codes");
    let stats = &admin.stats;
    assert_eq!((stats.members, stats.online, stats.in_voice), (3, 3, 1));
    assert_eq!(
        (
            stats.voice_rooms,
            stats.voice_rooms_in_use,
            stats.text_channels
        ),
        (1, 1, 1)
    );
    // Nobody asked the server what it stores.
    assert_eq!(stats.storage_used, "");
    assert_eq!(stats.storage_fraction, 0.0);

    view.admin.pages.entry(1).or_default().stats = Some(v2::FetchServerStatsResult {
        attachment_bytes: 3 << 30,
        database_bytes: 1 << 30,
        host: Some(v2::HostConfiguration {
            max_file_storage: 16 * 1024,
            ..v2::HostConfiguration::default()
        }),
        ..v2::FetchServerStatsResult::default()
    });
    let stats = project(&sources, &view, NOW).party_admin.stats;
    assert_eq!(
        (stats.storage_used.as_str(), stats.storage_total.as_str()),
        ("4 GB", "16 GB")
    );
    assert_eq!(stats.storage_fraction, 0.25);
}

#[test]
fn a_window_on_no_party_has_empty_party_settings() {
    let sources = sources(vec![(1, "Night Shift", None)]);
    let mut view = on_party();
    view.party_settings = Some(crate::model::PartySettingsPage::Roles);
    let state = project(&sources, &view, NOW);
    assert_eq!(state.party_settings, None);
    assert!(state.party_admin.roles.list.is_empty());
    assert!(state.party_admin.members.rows.is_empty());
}

// --- What the window gained: lists, the crop dialog, the chat's header ---

#[test]
fn an_open_list_offers_what_its_field_has_and_marks_the_choice_in_use() {
    let mut sources = one_party();
    sources.client.settings.video.camera_frame_rate = stored::FrameRate::Fps60;
    let mut view = on_party();
    view.open_list = Some(crate::model::ListField::CameraFrameRate);

    let list = project(&sources, &view, NOW)
        .open_list
        .expect("the list is open");
    let options: Vec<_> = list
        .options
        .iter()
        .map(|option| (option.label.as_str(), option.selected))
        .collect();
    assert_eq!(
        options,
        [
            ("15 fps", false),
            ("30 fps", false),
            ("60 fps", true),
            // Above the limit of the default roles: marked.
            ("120 fps (your roles allow 60)", false)
        ]
    );

    // A field without a source has no list, whatever the view state says.
    view.open_list = Some(crate::model::ListField::InputDevice);
    assert_eq!(project(&sources, &view, NOW).open_list, None);
    // The list of a party's settings needs its party.
    view.open_list = Some(crate::model::ListField::JoinPolicy);
    assert!(project(&sources, &view, NOW).open_list.is_some());
    view.front = None;
    assert_eq!(project(&sources, &view, NOW).open_list, None);
}

#[test]
fn the_lists_of_the_chats_header_open_empty() {
    let sources = one_party();
    let mut view = on_party();
    let chat = project(&sources, &view, NOW).chat;
    assert_eq!(chat.drawer, None);
    assert!(!chat.has_older && chat.replying.is_none() && chat.editing.is_none());
    assert!(chat.typing.is_empty() && chat.uploads.is_empty() && chat.menu.is_none());
    assert!(!chat.can_moderate);

    view.chat_drawer = Some(crate::live::view::Drawer::Pinned);
    assert_eq!(
        project(&sources, &view, NOW).chat.drawer,
        Some(crate::model::ChatDrawer::Pinned(Vec::new()))
    );
    view.chat_drawer = Some(crate::live::view::Drawer::Search);
    view.chat_search = "camera".to_owned();
    assert_eq!(
        project(&sources, &view, NOW).chat.drawer,
        Some(crate::model::ChatDrawer::Search(crate::model::ChatSearch {
            query: "camera".to_owned(),
            // Nothing can search yet: there is no result, not an empty one.
            results: None,
        }))
    );
}

#[test]
fn the_picture_being_adjusted_is_shown_as_the_view_state_holds_it() {
    let picture = crate::model::Picture::from_bytes(vec![1, 2, 3]);
    let mut view = ViewState::new(true, "Mila");
    assert_eq!(project(&one_party(), &view, NOW).crop, None);
    view.crop = Some(crate::model::PictureCrop::new(picture, (400, 300)).at(200, (0.5, 0.5)));
    let crop = project(&one_party(), &view, NOW)
        .crop
        .expect("the dialog is open");
    assert_eq!((crop.zoom, crop.width, crop.height), (200, 400, 300));
}

#[test]
fn the_permission_is_resolved_for_the_member_who_was_picked() {
    let mut sources = with_roles();
    let party = data(&mut sources);
    let mut lobby = channel(LOBBY, ChannelKind::Voice, "Lobby");
    // Moderators may not speak in the lobby; everyone else may.
    lobby.overwrites = vec![v2::Overwrite {
        target: Some(Target::RoleId(101)),
        allow: 0,
        deny: Permissions::SPEAK.bits(),
    }];
    party.channels = table(vec![lobby], |channel| channel.id);
    let mut view = on_party();

    let own = project(&sources, &view, NOW).party_admin.channels.effective;
    assert_eq!(own.member, "Mila");
    assert!(own.allowed);

    // Jonas holds Moderator.
    view.admin.effective_member = Some(JONAS);
    let jonas = project(&sources, &view, NOW).party_admin.channels.effective;
    assert_eq!(jonas.member, "Jonas");
    assert_eq!(jonas.avatar.initials, "J");
    assert!(!jonas.allowed);
    assert_eq!(
        jonas.reason,
        "Decided by the Moderator override in this channel"
    );

    // Someone the window does not know any more: the user again.
    view.admin.effective_member = Some(4242);
    let gone = project(&sources, &view, NOW).party_admin.channels.effective;
    assert_eq!(gone.member, "Mila");
}

// --- Voice: who speaks, the latency, the meter, the devices ---

#[test]
fn who_speaks_is_marked_in_the_room_and_in_the_members_panel() {
    let mut sources = one_party();
    let party = data(&mut sources);
    let mut muted = voice_state(72, 9, LOBBY);
    muted.self_muted = true;
    party.members = table(
        vec![
            member(ME, "Mila"),
            member(JONAS, "Jonas"),
            member(9, "Anna"),
        ],
        |member| member.user_id,
    );
    party.voice_states = table(
        vec![
            voice_state(MY_SESSION, ME, LOBBY),
            voice_state(71, JONAS, LOBBY),
            muted,
        ],
        |state| state.session_id,
    );
    // Jonas speaks; so, the engine says, does Anna, who is muted: a muted
    // member is shown muted.
    party.speaking = Arc::new([71, 72].into_iter().collect());

    let state = project(&sources, &on_party(), NOW);
    let people: Vec<_> = state.voice_rooms[0]
        .members
        .iter()
        .map(|member| (member.name.as_str(), member.activity))
        .collect();
    assert_eq!(
        people,
        [
            ("Mila", RoomActivity::Listening),
            ("Jonas", RoomActivity::Speaking),
            ("Anna", RoomActivity::Muted),
        ]
    );
    let speaking: Vec<_> = state
        .members
        .groups
        .iter()
        .flat_map(|group| &group.members)
        .filter(|member| member.speaking)
        .map(|member| member.name.as_str())
        .collect();
    assert_eq!(speaking, ["Anna", "Jonas"]);

    // Nobody speaks any more.
    data(&mut sources).speaking = Arc::default();
    let state = project(&sources, &on_party(), NOW);
    assert_eq!(
        state.voice_rooms[0].members[1].activity,
        RoomActivity::Listening
    );
    assert!(
        state
            .members
            .groups
            .iter()
            .flat_map(|group| &group.members)
            .all(|member| !member.speaking)
    );
}

#[test]
fn the_latency_is_the_round_trip_time_of_the_connection() {
    let mut sources = one_party();
    let view = on_party();
    let state = project(&sources, &view, NOW);
    assert_eq!(state.me.latency_ms, None);
    data(&mut sources).rtt = Some(Duration::from_micros(41_700));
    let state = project(&sources, &view, NOW);
    assert_eq!(state.me.latency_ms, Some(41));
    assert_eq!(
        state.home.parties[0].link,
        PartyLink::Connected {
            online: 2,
            capacity: 2,
            latency_ms: 41
        }
    );
}

#[test]
fn the_meter_shows_the_level_only_while_its_page_is_in_view() {
    let mut sources = one_party();
    sources.audio.level = 0.6;
    let mut view = ViewState::new(true, "Mila");
    // Home: the page is not in view.
    assert!(!meter_in_view(&view));
    assert_eq!(project(&sources, &view, NOW).voice.input_level, 0.0);
    view.view = View::Settings;
    view.settings_page = SettingsPage::VoiceAndAudio;
    assert!(meter_in_view(&view));
    assert_eq!(project(&sources, &view, NOW).voice.input_level, 0.6);
    view.settings_page = SettingsPage::Keys;
    assert_eq!(project(&sources, &view, NOW).voice.input_level, 0.0);
}

#[test]
fn a_client_without_a_microphone_is_told_so_and_not_given_a_default() {
    use parties_core::{DeviceError, DeviceInfo, DeviceProblem};
    // What the engine says of a direction that has no device.
    let no_device = || {
        DeviceProblem::Unavailable(DeviceError::NoDevice(
            parties_audio::device::Direction::Capture,
        ))
    };
    let mut sources = one_party();
    let mut view = ViewState::new(true, "Mila");
    view.view = View::Settings;
    view.settings_page = SettingsPage::VoiceAndAudio;
    let shown = |sources: &Sources| project(sources, &view, NOW).voice;
    let said = |sources: &Sources| {
        let voice = shown(sources);
        (voice.input_device, voice.no_microphone)
    };

    // Before the engine's audio was used its list is empty too: that is
    // not yet a machine without a microphone.
    assert_eq!(said(&sources), ("System default".to_owned(), false));

    // The engine listed nothing and could open nothing: what
    // `--audio speakers` and a machine without a microphone give.
    sources.audio.input.problem = Some(no_device());
    assert_eq!(said(&sources), ("No microphone".to_owned(), true));
    // Nothing to choose from: the list does not open.
    assert_eq!(
        lists::listed(crate::model::ListField::InputDevice, &sources, &view),
        None
    );
    // The level, should the path of the meter still carry one, is its own
    // field; the page draws no bar for it.
    sources.audio.level = 0.6;
    assert!(shown(&sources).no_microphone);
    // A name the database kept for a microphone that is not there does not
    // stand in the field either: nothing is there.
    sources.audio.input.wanted_name = Some("Old Headset".to_owned());
    assert_eq!(said(&sources), ("No microphone".to_owned(), true));
    // The speakers are not touched by it.
    assert_eq!(shown(&sources).output_device, "System default");

    // A microphone that is there and that the system does not let the
    // client hear: as little to choose or to test, and the field says why.
    sources.audio.input.devices = vec![DeviceInfo::new("mic", "Desk microphone")];
    sources.audio.input.problem = Some(DeviceProblem::Unavailable(DeviceError::NotAllowed));
    assert_eq!(said(&sources), ("Microphone not allowed".to_owned(), true));
    // While the system asks, nothing is refused yet.
    sources.audio.input.problem = Some(DeviceProblem::Unavailable(DeviceError::NotAnswered));
    assert!(!shown(&sources).no_microphone);
    sources.audio.input.devices.clear();
    sources.audio.input.problem = Some(no_device());

    // A microphone that is listed and does not open is another thing: it
    // is named, and another can be chosen.
    sources.audio.input.wanted_name = None;
    sources.audio.input.devices = vec![DeviceInfo::new("mic", "Desk microphone")];
    assert_eq!(said(&sources), ("System default".to_owned(), false));
    assert!(lists::listed(crate::model::ListField::InputDevice, &sources, &view).is_some());

    // The speakers failing says nothing about the microphone.
    sources.audio.input = parties_core::DeviceState::default();
    sources.audio.output.problem = Some(no_device());
    assert_eq!(said(&sources), ("System default".to_owned(), false));
}

#[test]
fn a_device_field_names_the_device_or_the_systems_default() {
    use parties_core::{DeviceChoice, DeviceId, DeviceInfo};
    let mut sources = one_party();
    let view = ViewState::new(true, "Mila");
    let shown = |sources: &Sources| project(sources, &view, NOW).voice;
    assert_eq!(shown(&sources).input_device, "System default");
    assert_eq!(shown(&sources).output_device, "System default");

    sources.audio.output.devices = vec![
        DeviceInfo::new("spk", "Speakers"),
        DeviceInfo::new("hp", "Headphones"),
    ];
    sources.audio.output.choice = DeviceChoice::Specific(DeviceId::new("hp"));
    assert_eq!(shown(&sources).output_device, "Headphones");
    // A device that is chosen and not there: the name the database kept.
    sources.audio.output.choice = DeviceChoice::Specific(DeviceId::new("gone"));
    sources.audio.output.wanted_name = Some("Old Headset".to_owned());
    assert_eq!(shown(&sources).output_device, "Old Headset");

    // The sensitivity is a position on the meter in the engine, and dB on
    // the page; a volume is 1 for unchanged, and percent on the page.
    assert_eq!(sensitivity_db(0.0), -60);
    assert_eq!(sensitivity_db(0.1), -54);
    assert_eq!(sensitivity_db(1.0), 0);
    assert_eq!(volume_percent(1.0), 100);
    assert_eq!(volume_percent(1.4), 140);
}

#[test]
fn moderation_is_offered_only_below_the_users_rank_and_only_what_they_may() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.roles = table(
        vec![
            role(EVERYONE, "everyone", 0, Permissions::EMPTY),
            role(101, "Moderator", 2, Permissions::EMPTY),
            role(102, "Regular", 1, Permissions::EMPTY),
        ],
        |role| role.id,
    );
    // Mila is a moderator; Jonas holds `roles`.
    let members = |roles: Vec<u64>| {
        let mut mila = member(ME, "Mila");
        mila.role_ids = vec![101];
        let mut jonas = member(JONAS, "Jonas");
        jonas.role_ids = roles;
        table(vec![mila, jonas], |member| member.user_id)
    };
    party.members = members(vec![102]);
    // A moderator who may kick and mute, but not ban.
    party.server_permissions = Permissions::KICK_MEMBERS | Permissions::MUTE_MEMBERS;
    let mut view = on_party();
    view.profile_card = Some(JONAS);
    let actions = |sources: &Sources, view: &ViewState| {
        project(sources, view, NOW).profile_card.unwrap().actions
    };
    assert_eq!(
        actions(&sources, &view),
        MemberActions {
            mute: true,
            kick: true,
            ..MemberActions::default()
        },
        "no Ban without the permission"
    );
    // The same rows on the Members page.
    let rows = project(&sources, &view, NOW).party_admin.members.rows;
    let row = rows.iter().find(|row| row.user == UserId(JONAS)).unwrap();
    assert_eq!(row.actions, actions(&sources, &view));

    // The same rank: nothing.
    data(&mut sources).members = members(vec![101]);
    assert_eq!(actions(&sources, &view), MemberActions::default());
    // The owner: nothing, whatever the ranks.
    let party = data(&mut sources);
    party.members = members(Vec::new());
    party.owner_id = JONAS;
    assert_eq!(actions(&sources, &view), MemberActions::default());
    // An administrator is bound by the rank too.
    let party = data(&mut sources);
    party.owner_id = 0;
    party.server_permissions = Permissions::ADMINISTRATOR;
    party.members = members(vec![101]);
    assert_eq!(actions(&sources, &view), MemberActions::default());
    data(&mut sources).members = members(vec![102]);
    assert_eq!(actions(&sources, &view), MemberActions::ALL);
}

#[test]
fn the_settings_offer_only_the_pages_the_permissions_open() {
    let mut sources = one_party();
    let party = data(&mut sources);
    party.owner_id = 0;
    party.server_permissions = Permissions::EMPTY;
    let view = on_party();
    let access = |sources: &Sources| project(sources, &view, NOW).party.access;
    assert_eq!(access(&sources), Access::none());

    // A moderator who may kick and see the log, nothing else.
    data(&mut sources).server_permissions = Permissions::KICK_MEMBERS | Permissions::VIEW_AUDIT_LOG;
    assert_eq!(
        access(&sources).pages,
        [PartySettingsPage::Members, PartySettingsPage::AuditLog]
    );
    assert!(!access(&sources).create_codes);
    data(&mut sources).server_permissions = Permissions::CREATE_JOIN_CODES;
    assert_eq!(access(&sources).pages, [PartySettingsPage::JoinCodes]);
    assert!(access(&sources).create_codes);
    // The owner sees everything.
    data(&mut sources).owner_id = ME;
    assert_eq!(access(&sources), Access::all());
}

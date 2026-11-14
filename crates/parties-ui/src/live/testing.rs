//! Sources made by hand, for the tests of the projection and of routing.

use std::collections::BTreeMap;
use std::sync::Arc;

use parties_core::{ConnectionState, Table, VoiceIntent};
use parties_identity::{Host, PublicKey, SigningKey};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind};
use parties_store::{PartyAddress, Settings};

use super::source::{
    ClientData, IdentityData, PartyData, PartyRecord, SessionKey, SessionSource, Sources,
};
use crate::model::{KeyStorage, PartyIcon};

/// 2026-03-14 12:00:00 UTC, in milliseconds since the Unix epoch.
pub const NOW: i64 = 1_773_446_400_000 + 12 * 3_600_000;

/// The user of the tests.
pub const ME: u64 = 7;
pub const JONAS: u64 = 8;
pub const EVERYONE: u64 = 100;
pub const LOBBY: u64 = 50;
pub const GENERAL: u64 = 51;
/// The session id the server gave the user's connection.
pub const MY_SESSION: u64 = 70;

pub fn key(seed: u8) -> PublicKey {
    SigningKey::from_seed(&[seed; 32]).public_key()
}

pub fn member(user_id: u64, name: &str) -> v2::Member {
    v2::Member {
        user_id,
        display_name: name.to_owned(),
        presence: v2::Presence::Online as i32,
        joined_at_ms: 1_760_000_000_000,
        ..v2::Member::default()
    }
}

pub fn channel(id: u64, kind: ChannelKind, name: &str) -> v2::Channel {
    v2::Channel {
        id,
        revision: 1,
        kind: kind as i32,
        name: name.to_owned(),
        ..v2::Channel::default()
    }
}

pub fn role(id: u64, name: &str, position: u32, permissions: Permissions) -> v2::Role {
    v2::Role {
        id,
        revision: 1,
        name: name.to_owned(),
        position,
        permissions: permissions.bits(),
        ..v2::Role::default()
    }
}

pub fn voice_state(session_id: u64, user_id: u64, channel_id: u64) -> v2::VoiceState {
    v2::VoiceState {
        session_id,
        user_id,
        channel_id,
        ..v2::VoiceState::default()
    }
}

/// A table of `rows`, whatever order they come in.
pub fn table<V>(rows: Vec<V>, id: impl Fn(&V) -> u64) -> Table<u64, V> {
    rows.into_iter().map(|row| (id(&row), row)).collect()
}

/// A small party, connected: the user and Jonas, `everyone`, a voice room
/// and a text channel. The owner is somebody else.
pub fn party_data(name: &str) -> PartyData {
    PartyData {
        connection: ConnectionState::Connected,
        server_key: key(1),
        address: PartyAddress::new(Host::parse("night.example.org").unwrap(), 7800).unwrap(),
        user_id: ME,
        server_session_id: MY_SESSION,
        settings: Arc::new(v2::ServerSettings {
            revision: 3,
            name: name.to_owned(),
            ..v2::ServerSettings::default()
        }),
        owner_id: 1,
        everyone_role_id: EVERYONE,
        me: Arc::new(member(ME, "Mila")),
        roles: table(
            vec![role(
                EVERYONE,
                "everyone",
                0,
                Permissions::VIEW_CHANNEL
                    | Permissions::CONNECT
                    | Permissions::SPEAK
                    | Permissions::SEND_MESSAGES,
            )],
            |role| role.id,
        ),
        channels: table(
            vec![
                channel(LOBBY, ChannelKind::Voice, "Lobby"),
                channel(GENERAL, ChannelKind::Text, "general"),
            ],
            |channel| channel.id,
        ),
        members: table(vec![member(ME, "Mila"), member(JONAS, "Jonas")], |member| {
            member.user_id
        }),
        members_partial: false,
        member_count: 2,
        voice_states: Table::default(),
        tracks: Table::default(),
        read_states: Table::default(),
        server_permissions: Permissions::VIEW_CHANNEL
            | Permissions::CONNECT
            | Permissions::SPEAK
            | Permissions::SEND_MESSAGES,
        channel_permissions: Arc::new(BTreeMap::new()),
        voice: VoiceIntent::default(),
        speaking: Arc::default(),
        rtt: None,
    }
}

pub fn record(id: u64, name: &str) -> PartyRecord {
    PartyRecord {
        id,
        name: name.to_owned(),
        address: format!("{}.example.org:7800", name.to_lowercase().replace(' ', "-")),
        icon: PartyIcon::Server,
        last_connected_ms: None,
        last_channel: None,
        nickname: None,
    }
}

pub fn session(key: u32, party: u64, data: PartyData) -> SessionSource {
    SessionSource {
        key: SessionKey(key),
        party: Some(party),
        data,
    }
}

/// A client with an identity, the name "Mila", and these parties; a party
/// with data has a session.
pub fn sources(parties: Vec<(u64, &str, Option<PartyData>)>) -> Sources {
    let mut settings = Settings::default();
    settings.account.display_name = "Mila".to_owned();
    let mut sessions = Vec::new();
    let mut records = Vec::new();
    for (index, (id, name, data)) in parties.into_iter().enumerate() {
        records.push(record(id, name));
        if let Some(data) = data {
            sessions.push(session(u32::try_from(index).unwrap() + 1, id, data));
        }
    }
    Sources {
        client: ClientData {
            identity: Some(IdentityData {
                fingerprint: Some(key(9).fingerprint()),
                storage: KeyStorage::Device,
                keys: Vec::new(),
            }),
            parties: records,
            settings,
        },
        sessions,
        audio: super::source::AudioData::silent(),
    }
}

/// One connected party with the id 1, "Night Shift".
pub fn one_party() -> Sources {
    sources(vec![(1, "Night Shift", Some(party_data("Night Shift")))])
}

/// The data of the only session of `sources`, to change it.
pub fn data(sources: &mut Sources) -> &mut PartyData {
    &mut sources.sessions[0].data
}

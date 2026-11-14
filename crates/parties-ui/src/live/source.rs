//! What the projection reads: the rows of the client database and the state
//! of each session, as plain values.
//!
//! The engine's [`SessionState`] cannot be made outside its crate, so a
//! [`PartyData`] is a copy of the parts the window shows. The copy is cheap:
//! every collection is a [`Table`] that shares its rows with the session.
//! A test builds a `PartyData` by hand.

use core::time::Duration;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parties_core::{
    AudioSettings, AudioState, ConnectionState, DeviceState, EngineState, SessionState,
    SessionSummary, Table, UserAudio, VoiceIntent,
};
use parties_identity::{Fingerprint, PublicKey};
use parties_perm::Permissions;
use parties_proto::v2::{self, ChannelKind};
use parties_store::{
    KeyHome, PartyAddress, PartyIcon as StoredIcon, Settings, Store, StoreError, Timestamp,
};

use crate::model::{KeyEntry, KeyKind, KeyStorage, PartyIcon};

/// The id of a session in its engine, as a number: what
/// `parties_core::SessionId::get` gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionKey(pub u32);

/// Everything the projection reads besides the view state.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The rows of the client database the window shows.
    pub client: ClientData,
    /// The sessions of the engine, in the order they were connected.
    pub sessions: Vec<SessionSource>,
    /// The audio of the engine: one microphone and one pair of speakers,
    /// whatever the number of sessions.
    pub audio: AudioData,
}

/// The audio of the engine, as the window shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioData {
    /// What the user set on the Voice and audio page. The engine keeps it
    /// between runs.
    pub settings: AudioSettings,
    /// The microphones: what there is, what was chosen, what runs.
    pub input: DeviceState,
    /// The speakers and headphones.
    pub output: DeviceState,
    /// How the user hears single members, by session and user id. Only
    /// what differs from the default is held.
    pub users: BTreeMap<(SessionKey, u64), UserAudio>,
    /// The level of the microphone, between 0 (the bottom of the meter)
    /// and 1. It has its own path into the window; here it is what a whole
    /// projection carries so that it agrees with that path.
    pub level: f32,
}

impl AudioData {
    /// No device, the settings of a new installation, silence.
    pub fn silent() -> Self {
        Self {
            settings: AudioSettings::default(),
            input: DeviceState::default(),
            output: DeviceState::default(),
            users: BTreeMap::new(),
            level: 0.0,
        }
    }

    /// The parts of the engine's audio the window shows.
    pub fn of(state: &AudioState, level: f32) -> Self {
        Self {
            settings: state.settings,
            input: state.input.clone(),
            output: state.output.clone(),
            users: state
                .users
                .iter()
                .map(|((session, user), audio)| ((SessionKey(session.get()), *user), *audio))
                .collect(),
            level,
        }
    }

    /// The engine's audio with what the window set and the engine has
    /// not been told yet: the settings, the chosen devices and how single
    /// members are heard stay as `set` has them; what only the engine
    /// knows (the devices there are, the ones that run, what went wrong)
    /// is the engine's.
    #[must_use]
    pub fn keeping_what_was_set(mut self, set: &Self) -> Self {
        self.settings = set.settings;
        for (state, set) in [
            (&mut self.input, &set.input),
            (&mut self.output, &set.output),
        ] {
            state.choice.clone_from(&set.choice);
            state.wanted_name.clone_from(&set.wanted_name);
        }
        self.users.clone_from(&set.users);
        self
    }

    /// How the user hears a member: what was set, or the default.
    pub fn user(&self, session: SessionKey, user: u64) -> UserAudio {
        self.users
            .get(&(session, user))
            .copied()
            .unwrap_or_default()
    }
}

impl Sources {
    /// No identity, no party, no session.
    pub fn empty() -> Self {
        Self {
            client: ClientData::empty(),
            sessions: Vec::new(),
            audio: AudioData::silent(),
        }
    }

    /// The session of a party, by the id of its record.
    pub fn session_of(&self, party: u64) -> Option<&SessionSource> {
        self.sessions
            .iter()
            .find(|session| session.party == Some(party))
    }

    /// The record of a party.
    pub fn party(&self, party: u64) -> Option<&PartyRecord> {
        self.client.parties.iter().find(|record| record.id == party)
    }

    /// The name the window shows for a party: what its server calls itself
    /// while connected, else the name on record.
    pub fn party_name(&self, party: u64) -> String {
        if let Some(session) = self.session_of(party)
            && !session.data.settings.name.is_empty()
        {
            return session.data.settings.name.clone();
        }
        self.party(party)
            .map(|record| record.name.clone())
            .unwrap_or_default()
    }
}

/// One session of the engine.
#[derive(Clone, Debug)]
pub struct SessionSource {
    pub key: SessionKey,
    /// The record of the party in the client database, as the window's
    /// `PartyId` holds it.
    pub party: Option<u64>,
    pub data: PartyData,
}

impl SessionSource {
    /// The session `summary` names, with its state.
    pub fn of(summary: &SessionSummary, state: &SessionState, rtt: Option<Duration>) -> Self {
        Self {
            key: SessionKey(summary.id.get()),
            party: state.party.or(summary.party).and_then(party_id),
            data: PartyData::of(state, rtt),
        }
    }
}

/// The id of a party's record as the window holds it. The database counts
/// from 1; an id that is not positive is no id.
pub fn party_id(id: parties_store::PartyId) -> Option<u64> {
    u64::try_from(id.get()).ok().filter(|id| *id != 0)
}

/// The sessions of `engine` whose state `state_of` can give, each with the
/// round-trip time of its connection.
pub fn sessions_of(
    engine: &EngineState,
    mut state_of: impl FnMut(&SessionSummary) -> Option<(Arc<SessionState>, Option<Duration>)>,
) -> Vec<SessionSource> {
    engine
        .sessions
        .iter()
        .filter_map(|summary| {
            let (state, rtt) = state_of(summary)?;
            Some(SessionSource::of(summary, &state, rtt))
        })
        .collect()
}

/// The state of one server, as its session mirrors it. Text in the rows is
/// text of the server: shown, never interpreted.
#[derive(Clone, Debug)]
pub struct PartyData {
    pub connection: ConnectionState,
    pub server_key: PublicKey,
    pub address: PartyAddress,
    pub user_id: u64,
    /// The id the server gave this connection among the member's sessions.
    pub server_session_id: u64,
    pub settings: Arc<v2::ServerSettings>,
    pub owner_id: u64,
    pub everyone_role_id: u64,
    pub me: Arc<v2::Member>,
    pub roles: Table<u64, v2::Role>,
    pub channels: Table<u64, v2::Channel>,
    pub members: Table<u64, v2::Member>,
    pub members_partial: bool,
    pub member_count: u32,
    pub voice_states: Table<u64, v2::VoiceState>,
    pub tracks: Table<u32, v2::Track>,
    pub read_states: Table<u64, v2::ReadState>,
    pub server_permissions: Permissions,
    pub channel_permissions: Arc<BTreeMap<u64, Permissions>>,
    pub voice: VoiceIntent,
    /// The sessions of the user's voice room that are speaking right now,
    /// by the id the server gave each connection.
    pub speaking: Arc<BTreeSet<u64>>,
    /// The round-trip time of the connection, as the transport estimates
    /// it; `None` while the session is not connected.
    pub rtt: Option<Duration>,
}

impl PartyData {
    /// The parts of a session's state the window shows, with the
    /// round-trip time of its voice diagnostics.
    pub fn of(state: &SessionState, rtt: Option<Duration>) -> Self {
        Self {
            connection: state.connection.clone(),
            server_key: state.server_key,
            address: state.address.clone(),
            user_id: state.user_id,
            server_session_id: state.server_session_id,
            settings: Arc::clone(&state.settings),
            owner_id: state.owner_id,
            everyone_role_id: state.everyone_role_id,
            me: Arc::clone(&state.me),
            roles: state.roles.clone(),
            channels: state.channels.clone(),
            members: state.members.clone(),
            members_partial: state.members_partial,
            member_count: state.member_count,
            voice_states: state.voice_states.clone(),
            tracks: state.tracks.clone(),
            read_states: state.read_states.clone(),
            server_permissions: state.server_permissions,
            channel_permissions: Arc::clone(&state.channel_permissions),
            voice: state.voice.clone(),
            speaking: Arc::clone(&state.speaking),
            rtt,
        }
    }

    /// A member of the directory, the user's own record included.
    pub fn member(&self, user_id: u64) -> Option<&v2::Member> {
        match self.members.get(user_id) {
            Some(member) => Some(member),
            None if user_id == self.user_id => Some(&self.me),
            None => None,
        }
    }

    /// The user's own record: the row of the directory when it has one (it
    /// is the one events keep current), else the record of the snapshot.
    pub fn own(&self) -> &v2::Member {
        self.members
            .get(self.user_id)
            .map_or(&*self.me, |member| &**member)
    }

    /// The name a member goes by in this party: the nickname when one is
    /// set, the display name otherwise.
    pub fn name_of(member: &v2::Member) -> &str {
        if member.nickname.is_empty() {
            &member.display_name
        } else {
            &member.nickname
        }
    }

    /// The name of a member by id; empty for one the directory does not
    /// hold.
    pub fn member_name(&self, user_id: u64) -> &str {
        self.member(user_id).map_or("", Self::name_of)
    }

    /// The channels of one kind in the order a list shows them: by
    /// position, then by id.
    pub fn channels_of(&self, kind: ChannelKind) -> Vec<&v2::Channel> {
        let mut channels: Vec<&v2::Channel> = self
            .channels
            .values()
            .filter(|channel| channel.kind == kind as i32)
            .map(|channel| &**channel)
            .collect();
        channels.sort_by_key(|channel| (channel.position, channel.id));
        channels
    }

    /// A channel of one kind, by id.
    pub fn channel(&self, id: u64, kind: ChannelKind) -> Option<&v2::Channel> {
        self.channels
            .get(id)
            .filter(|channel| channel.kind == kind as i32)
            .map(|channel| &**channel)
    }

    /// Whether a member speaks right now: any of their connections in the
    /// user's voice room does.
    pub fn is_speaking(&self, user_id: u64) -> bool {
        !self.speaking.is_empty()
            && self
                .voice_states
                .values()
                .any(|state| state.user_id == user_id && self.speaking.contains(&state.session_id))
    }

    /// The round-trip time in whole milliseconds.
    pub fn latency_ms(&self) -> Option<u32> {
        self.rtt
            .map(|rtt| u32::try_from(rtt.as_millis()).unwrap_or(u32::MAX))
    }

    /// The voice channel this connection is in, as the server says.
    pub fn own_room(&self) -> Option<u64> {
        self.voice_states
            .get(self.server_session_id)
            .map(|state| state.channel_id)
            .filter(|channel| *channel != 0)
    }

    /// Whether the user has a permission server-wide, as the server
    /// computed it.
    pub fn may(&self, permission: Permissions) -> bool {
        self.server_permissions.contains(permission)
            || self.server_permissions.contains(Permissions::ADMINISTRATOR)
            || (self.owner_id != 0 && self.owner_id == self.user_id)
    }

    /// The roles in the order the role list shows them: highest position
    /// first, `everyone` last.
    pub fn roles_by_rank(&self) -> Vec<&v2::Role> {
        let mut roles: Vec<&v2::Role> = self.roles.values().map(|role| &**role).collect();
        roles.sort_by_key(|role| {
            (
                role.id == self.everyone_role_id,
                core::cmp::Reverse(role.position),
                role.id,
            )
        });
        roles
    }

    /// The highest role a member holds besides `everyone`.
    pub fn top_role(&self, member: &v2::Member) -> Option<&v2::Role> {
        member
            .role_ids
            .iter()
            .filter(|id| **id != self.everyone_role_id)
            .filter_map(|id| self.roles.get(*id))
            .map(|role| &**role)
            .max_by_key(|role| (role.position, core::cmp::Reverse(role.id)))
    }
}

/// The rows of the client database the window shows.
#[derive(Clone, Debug, PartialEq)]
pub struct ClientData {
    /// The identity; `None` before the first run is over.
    pub identity: Option<IdentityData>,
    /// The parties, in the order of the list.
    pub parties: Vec<PartyRecord>,
    /// Every setting the database keeps.
    pub settings: Settings,
}

impl ClientData {
    /// A database with nothing in it.
    pub fn empty() -> Self {
        Self {
            identity: None,
            parties: Vec::new(),
            settings: Settings::default(),
        }
    }

    /// Reads the rows.
    ///
    /// # Errors
    ///
    /// A [`StoreError`] when a row cannot be read.
    pub fn load(store: &Store) -> Result<Self, StoreError> {
        let identity = store.identity()?.map(|identity| IdentityData {
            fingerprint: identity.primary.fingerprint(),
            storage: match identity.primary.home {
                KeyHome::Device => KeyStorage::Device,
                KeyHome::Passkey => KeyStorage::Passkey,
                KeyHome::HardwareKey => KeyStorage::HardwareKey,
            },
            keys: identity
                .keys()
                .filter_map(|key| {
                    let kind = match key.home {
                        // The key of this device is the identity card, not
                        // a row of the list.
                        KeyHome::Device => return None,
                        KeyHome::Passkey => KeyKind::Passkey,
                        KeyHome::HardwareKey => KeyKind::HardwareKey,
                    };
                    Some(StoredKey {
                        id: u32::try_from(key.id.get()).ok()?,
                        kind,
                        label: key.label.clone(),
                        added_at_ms: key.added_at.unix_millis(),
                        last_used_at_ms: key.last_used_at.map(Timestamp::unix_millis),
                    })
                })
                .collect(),
        });
        let parties = store
            .parties()?
            .into_iter()
            .filter_map(|party| {
                Some(PartyRecord {
                    id: party_id(party.id)?,
                    name: party.name,
                    address: party.address.to_string(),
                    icon: match party.icon {
                        StoredIcon::Server => PartyIcon::Server,
                        StoredIcon::Moon => PartyIcon::Moon,
                        StoredIcon::Film => PartyIcon::Film,
                        StoredIcon::Shield => PartyIcon::Shield,
                    },
                    last_connected_ms: party.last_connected_at.map(Timestamp::unix_millis),
                    last_channel: party.last_channel,
                    nickname: party.nickname,
                })
            })
            .collect();
        Ok(Self {
            identity,
            parties,
            settings: store.settings()?,
        })
    }
}

/// The identity, as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IdentityData {
    /// The fingerprint of the key the client signs in with; `None` for a
    /// key whose fingerprint this version cannot compute (a hardware key).
    pub fingerprint: Option<Fingerprint>,
    pub storage: KeyStorage,
    /// The passkeys and hardware keys of the identity.
    pub keys: Vec<StoredKey>,
}

/// One passkey or hardware key of the identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredKey {
    pub id: u32,
    pub kind: KeyKind,
    pub label: String,
    pub added_at_ms: i64,
    pub last_used_at_ms: Option<i64>,
}

impl StoredKey {
    /// The row of the Keys page for this key.
    pub fn entry(&self, now_ms: i64) -> KeyEntry {
        let added = super::text::date(self.added_at_ms);
        let detail = match self.last_used_at_ms {
            Some(used) => format!(
                "Added {added}, last used {}",
                super::text::ago(now_ms, used)
            ),
            None => format!("Added {added}"),
        };
        KeyEntry {
            id: self.id,
            kind: self.kind,
            name: self.label.clone(),
            detail,
        }
    }
}

/// One party of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PartyRecord {
    /// The id of the record: the window's `PartyId`.
    pub id: u64,
    pub name: String,
    /// Host and port, as the party was added.
    pub address: String,
    pub icon: PartyIcon,
    pub last_connected_ms: Option<i64>,
    /// The text channel that was open there last.
    pub last_channel: Option<u64>,
    /// The name the user goes by there, when they set one.
    pub nickname: Option<String>,
}

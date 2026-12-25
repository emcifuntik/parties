//! The mirror of one server's state
//! (`docs/architecture/03-protocol-v2.md` section 5.3,
//! `docs/architecture/08-client-design.md` section 2).
//!
//! A [`SessionState`] is a value: the session task owns the only one that
//! changes, and hands out copies behind an `Arc` that nobody can change.
//! Copying one copies a dozen pointers, because every collection is a
//! [`Table`] that shares its rows.
//!
//! The mirror is filled from the `Ready` snapshot and kept current from
//! events. Both are plain functions of the state and the message, without
//! I/O, so they are tested without a connection.

mod apply;
mod change;
mod connection;
mod former;
mod leaving;
mod perms;
mod table;
pub(crate) mod texts;
mod voice;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use parties_identity::PublicKey;
use parties_perm::{Permissions, RoleLimits};
use parties_proto::names;
use parties_proto::v2::{
    self, AuthOk, Channel, ChannelKind, Member, ReadState, Ready, Role, ServerSettings, Track,
    VoiceState,
};
use parties_store::{PartyAddress, PartyId};

use crate::chat::Chat;
use crate::transfer::{Transfer, TransferId};
use crate::video::{Music, Share, ShareKind, VideoStream};

pub use self::change::{Change, ChangeBatch, Row};
pub use self::connection::{ConnectionState, DisconnectReason, Removal, RemovalKind};
pub use self::former::{FormerNames, MAX_FORMER_NAMES};
pub use self::table::Table;
pub use self::voice::VoiceDiagnostics;

pub(crate) use self::apply::EventFault;

/// What the session keeps about voice across connections: it is not the
/// server's state but the user's intent, and a reconnect restores it
/// (`docs/architecture/08-client-design.md` section 2, "Reconnect").
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceIntent {
    /// The voice channel the session is in, or was in when the connection
    /// was lost: the one a reconnect joins again. `None` when the user is
    /// in no voice channel.
    pub channel_id: Option<u64>,
    /// The user muted themselves.
    pub muted: bool,
    /// The user deafened themselves.
    pub deafened: bool,
    /// The session has the microphone and is in a voice room, and for
    /// longer than [`UNHEARD_AFTER`](crate::limits::UNHEARD_AFTER) the
    /// server has given it no track there: nobody hears the user. It goes
    /// on asking. `false` for a member who may not speak in the room.
    pub unheard: bool,
}

/// Everything the client knows about one server, at one moment.
///
/// The rows are the messages of the schema as the server sent them
/// (`parties_proto::v2`), and text in them is text of the server:
/// untrusted, to be shown as text and never interpreted.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct SessionState {
    /// Incremented by every input that changed something. A
    /// [`ChangeBatch`] names the revision it led to.
    pub revision: u64,
    /// Where the connection stands. While it is not
    /// [`ConnectionState::Connected`] the rest is the state as of the
    /// moment the connection was lost.
    pub connection: ConnectionState,
    /// The identity key of the server: the key of this session's pin.
    pub server_key: PublicKey,
    /// Where the server is reached.
    pub address: PartyAddress,
    /// The party's record in the client database, once there is one.
    pub party: Option<PartyId>,
    /// The member's user id on this server.
    pub user_id: u64,
    /// The id the server gave the current connection among the member's
    /// sessions. It changes with every reconnect.
    pub server_session_id: u64,
    /// The sequence number of the last event applied, or of the snapshot.
    pub seq: u64,
    /// The runtime settings of the server.
    pub settings: Arc<ServerSettings>,
    /// The owner of the server; 0 while it has none.
    pub owner_id: u64,
    /// The built-in role every member has.
    pub everyone_role_id: u64,
    /// The member's own record.
    pub me: Arc<Member>,
    /// All roles, by id.
    pub roles: Table<u64, Role>,
    /// The channels and categories the member may view, by id.
    pub channels: Table<u64, Channel>,
    /// The member directory, by user id: all members of a small server,
    /// the online ones of a large one ([`SessionState::members_partial`]).
    pub members: Table<u64, Member>,
    /// [`SessionState::members`] holds only a part of the directory.
    pub members_partial: bool,
    /// How many members the server has.
    pub member_count: u32,
    /// The names of people who are no longer members, by user id: what the
    /// server said, and the names of the members this session saw go.
    /// [`SessionState::members`] comes first.
    pub former: FormerNames,
    /// The voice states of the channels the member may view, by session
    /// id.
    pub voice_states: Table<u64, VoiceState>,
    /// The published tracks of those channels, by track id.
    pub tracks: Table<u32, Track>,
    /// The unread markers, by channel id.
    pub read_states: Table<u64, ReadState>,
    /// The member's effective permissions server-wide, as the server
    /// computed them.
    pub server_permissions: Permissions,
    /// The member's effective permissions in the channels the server sent
    /// them for. [`SessionState::permissions_in`] also covers the others.
    pub channel_permissions: Arc<BTreeMap<u64, Permissions>>,
    /// The limits the server applies to the member server-wide.
    pub limits: RoleLimits,
    /// The user's voice intent on this server.
    pub voice: VoiceIntent,
    /// The sessions of the user's voice room that are speaking right now,
    /// by the session id of their voice state: members whose voice
    /// arrives, and the user's own session while its microphone is sent.
    /// Empty outside a voice room. A row turns on with the first audible
    /// packet and off a quarter of a second after the last, so that it
    /// does not flicker between words.
    pub speaking: Arc<BTreeSet<u64>>,
    /// The chats the user has open, by channel id: a window of each
    /// channel's messages, who is typing there, and the uploads of the
    /// message being written ([`crate::chat`]). At most
    /// [`MAX_OPEN_CHATS`](crate::limits::MAX_OPEN_CHATS). They belong to
    /// the session, not to one connection: a reconnect keeps them and
    /// brings them up to date.
    pub chats: Table<u64, Chat>,
    /// The uploads and downloads of the session ([`crate::transfer`]).
    pub transfers: Table<TransferId, Transfer>,
    /// The video streams of the voice room the user is in, by track id:
    /// who shares a screen or a camera there, what its publisher
    /// announced of it, and whether the user watches it
    /// ([`crate::video`]). The user's own shares are among them. Empty
    /// outside a voice room and while the session is not connected.
    pub streams: Table<u32, VideoStream>,
    /// What the user shares, by kind: at most a screen and a camera. A
    /// share is here from the moment it was asked for until it ends; it
    /// does not outlive its room or its connection.
    pub shares: Table<ShareKind, Share>,
    /// The music the user shares into the voice room, from the moment it
    /// was asked for until it ends
    /// ([`VideoControl::share_music`](crate::VideoControl::share_music)).
    /// Like a share it does not outlive its room or its connection.
    pub music: Option<Arc<Music>>,
    /// What the server said in `Removed`, until the connection ends.
    pub(crate) removal: Option<Removal>,
}

impl SessionState {
    /// The state of a session that has just signed in for the first time.
    pub(crate) fn new(
        server_key: PublicKey,
        address: PartyAddress,
        party: Option<PartyId>,
        ready: Ready,
        accepted: &AuthOk,
    ) -> Self {
        let mut state = Self {
            revision: 0,
            connection: ConnectionState::Connected,
            server_key,
            address,
            party,
            user_id: 0,
            server_session_id: 0,
            seq: 0,
            settings: Arc::default(),
            owner_id: 0,
            everyone_role_id: 0,
            me: Arc::default(),
            roles: Table::default(),
            channels: Table::default(),
            members: Table::default(),
            members_partial: false,
            member_count: 0,
            former: FormerNames::default(),
            voice_states: Table::default(),
            tracks: Table::default(),
            read_states: Table::default(),
            server_permissions: Permissions::EMPTY,
            channel_permissions: Arc::default(),
            limits: RoleLimits::NONE,
            voice: VoiceIntent::default(),
            speaking: Arc::default(),
            chats: Table::default(),
            transfers: Table::default(),
            streams: Table::default(),
            shares: Table::default(),
            music: None,
            removal: None,
        };
        state.install(ready, accepted);
        state
    }

    /// Replaces the mirror with a state snapshot. What belongs to the
    /// session and not to one connection stays: the revision, the party,
    /// the address, the voice intent, the names of former members.
    ///
    /// A snapshot is taken as it is, but for a text that is longer than it
    /// may be ([`texts`]). A field the server left out reads as
    /// empty, and of two rows with one id the later stays: nothing a
    /// server sends here is an error.
    pub(crate) fn install(&mut self, ready: Ready, accepted: &AuthOk) {
        let ready = texts::of_snapshot(ready);
        self.connection = ConnectionState::Connected;
        self.removal = None;
        self.user_id = accepted.user_id;
        self.server_session_id = accepted.session_id;
        self.seq = ready.seq;
        self.settings = Arc::new(ready.settings.unwrap_or_default());
        self.owner_id = ready.owner_id;
        self.everyone_role_id = ready.everyone_role_id;
        self.me = Arc::new(ready.me.unwrap_or_else(|| Member {
            user_id: accepted.user_id,
            ..Member::default()
        }));
        self.roles = ready.roles.into_iter().map(|row| (row.id, row)).collect();
        self.channels = ready
            .channels
            .into_iter()
            .map(|row| (row.id, row))
            .collect();
        let members = ready
            .members
            .into_iter()
            .map(|row| (row.user_id, row))
            .collect();
        let before = core::mem::replace(&mut self.members, members);
        self.members_partial = ready.members_partial;
        self.keep_names_of_missing(&before);
        self.member_count = ready.member_count;
        self.voice_states = ready
            .voice_states
            .into_iter()
            // A state without a channel is no state (state.proto).
            .filter(|row| row.channel_id != 0)
            .map(|row| (row.session_id, row))
            .collect();
        self.tracks = ready.tracks.into_iter().map(|row| (row.id, row)).collect();
        self.read_states = ready
            .read_states
            .into_iter()
            .map(|row| (row.channel_id, row))
            .collect();
        self.server_permissions = Permissions::from_bits_truncate(ready.server_permissions);
        self.channel_permissions = Arc::new(
            ready
                .channel_permissions
                .iter()
                .map(|row| {
                    (
                        row.channel_id,
                        Permissions::from_bits_truncate(row.permissions),
                    )
                })
                .collect(),
        );
        self.limits = perms::limits(ready.limits.as_ref());
    }

    /// The name of the server; empty when it sent none.
    #[must_use]
    pub fn server_name(&self) -> &str {
        &self.settings.name
    }

    /// A member of the directory, the member's own record included.
    #[must_use]
    pub fn member(&self, user_id: u64) -> Option<&Arc<Member>> {
        match self.members.get(user_id) {
            Some(member) => Some(member),
            None if user_id == self.user_id => Some(&self.me),
            None => None,
        }
    }

    /// The name a member goes by on this server: the nickname when one is
    /// set, the display name otherwise
    /// (`docs/architecture/13-profiles-access-and-hardware-keys.md`
    /// section 4).
    #[must_use]
    pub fn member_name(member: &Member) -> &str {
        names::shown(&member.display_name, &member.nickname)
    }

    /// The voice state of this session's own connection: `None` when the
    /// user is in no voice channel.
    #[must_use]
    pub fn own_voice_state(&self) -> Option<&Arc<VoiceState>> {
        self.voice_states.get(self.server_session_id)
    }

    /// The session is in no voice channel any more, though no server says so:
    /// the user left while it was not connected.
    pub(crate) fn drop_own_voice_state(&mut self, changes: &mut Vec<Change>) {
        self.drop_voice_states(&[self.server_session_id], changes);
    }

    /// The voice states of one channel, in ascending order of the session
    /// ids.
    #[cfg(test)]
    pub fn voice_states_in(&self, channel_id: u64) -> impl Iterator<Item = &Arc<VoiceState>> {
        self.voice_states
            .values()
            .filter(move |state| state.channel_id == channel_id)
    }

    /// The tracks published in one channel, in ascending order of the
    /// track ids.
    pub fn tracks_in(&self, channel_id: u64) -> impl Iterator<Item = &Arc<Track>> {
        self.tracks
            .values()
            .filter(move |track| track.channel_id == channel_id)
    }

    /// The channels of one kind, in the order a list shows them: by
    /// position, then by id.
    #[must_use]
    pub fn channels_of(&self, kind: ChannelKind) -> Vec<&Arc<Channel>> {
        let mut channels: Vec<_> = self
            .channels
            .values()
            .filter(|channel| channel.kind == kind as i32)
            .collect();
        channels.sort_by_key(|channel| (channel.position, channel.id));
        channels
    }

    /// Whether a channel has messages the member has not acknowledged.
    #[must_use]
    pub fn is_unread(&self, channel_id: u64) -> bool {
        self.read_states
            .get(channel_id)
            .is_some_and(|marker| marker.last_message_id > marker.last_read_id)
    }

    /// How many messages of a channel mention the member and are not
    /// acknowledged.
    #[must_use]
    pub fn mention_count(&self, channel_id: u64) -> u32 {
        self.read_states
            .get(channel_id)
            .map_or(0, |marker| marker.mention_count)
    }

    /// Whether the channel is one the member may view that has a chat:
    /// every text channel and every voice channel, and no category.
    #[must_use]
    pub fn has_chat(&self, channel_id: u64) -> bool {
        self.channels.get(channel_id).is_some_and(|channel| {
            channel.kind == v2::ChannelKind::Text as i32
                || channel.kind == v2::ChannelKind::Voice as i32
        })
    }

    /// Whether the channel is a voice channel the member may view.
    pub(crate) fn is_voice_channel(&self, channel_id: u64) -> bool {
        self.channels
            .get(channel_id)
            .is_some_and(|channel| channel.kind == v2::ChannelKind::Voice as i32)
    }
}

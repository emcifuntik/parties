//! What a command produced, as a plain value.
//!
//! [`crate::exec`] makes an [`Output`]; [`crate::render`] turns it into a
//! table or into JSON. An output holds the messages of the protocol as the
//! server sent them: nothing is formatted here, and nothing of the server
//! is trusted.

use std::collections::BTreeMap;

use parties_core::SessionState;
use parties_proto::bytes::Bytes;
use parties_proto::v2;

use crate::settings::{SettingKey, SettingValue};

/// The names a table shows next to ids. They come from the mirror of the
/// server's state; an id that is not in it is shown as a number. JSON never
/// uses them: it carries ids.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Names {
    /// Role names by id.
    pub roles: BTreeMap<u64, String>,
    /// Channel names by id.
    pub channels: BTreeMap<u64, String>,
    /// The names of members by id, the nickname or the display name; for
    /// somebody who is no longer a member the last one the server knew.
    pub members: BTreeMap<u64, String>,
}

impl Names {
    /// The names the mirror holds now. It learns those of former members
    /// from the pages that name them.
    #[must_use]
    pub fn of(state: &SessionState) -> Self {
        let former = state.former.iter().map(|(id, name)| (id, name.to_owned()));
        let members = state
            .members
            .values()
            .map(|member| (member.user_id, SessionState::member_name(member).to_owned()));
        Self {
            roles: state
                .roles
                .values()
                .map(|role| (role.id, role.name.clone()))
                .collect(),
            channels: state
                .channels
                .values()
                .map(|channel| (channel.id, channel.name.clone()))
                .collect(),
            // Of two names for one id the later stays: the one a member has.
            members: former.chain(members).collect(),
        }
    }
}

/// The summary of `status`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Status {
    /// The name of the server.
    pub name: String,
    /// Where it was reached, as `host:port`.
    pub address: String,
    /// Its identity key.
    pub server_key: String,
    /// The fingerprint of the key.
    pub fingerprint: String,
    /// The six words of the key.
    pub words: String,
    /// The member this identity is.
    pub user_id: u64,
    /// The name the member goes by.
    pub user_name: String,
    /// The id of this connection on the server.
    pub session_id: u64,
    /// Whether the member owns the server.
    pub is_owner: bool,
    /// The owner of the server; 0 for none.
    pub owner_id: u64,
    /// The permissions the member holds server-wide.
    pub permissions: u64,
    /// The revision of the settings.
    pub settings_revision: u64,
    /// How many members the server has.
    pub members: u32,
    /// How many channels the member may view.
    pub channels: usize,
    /// How many roles the server has.
    pub roles: usize,
    /// How a new identity becomes a member.
    pub join_policy: v2::JoinPolicy,
}

/// One row of the permission catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionRow {
    /// The name.
    pub name: &'static str,
    /// The bit index.
    pub bit: u8,
    /// The group it is listed under.
    pub group: &'static str,
    /// `server` or `channel`.
    pub scope: &'static str,
    /// What it grants.
    pub grants: &'static str,
}

/// What a command produced.
#[derive(Clone, Debug, PartialEq)]
pub enum Output {
    /// The command was carried out and has nothing to show.
    Done,
    /// `status`
    Status(Box<Status>),
    /// `stats`
    Stats(Box<v2::FetchServerStatsResult>),
    /// The settings: `settings get`, and every command that changes them.
    Settings(Box<v2::ServerSettings>),
    /// `settings get KEY`
    Setting {
        /// The key.
        key: SettingKey,
        /// Its value.
        value: SettingValue,
    },
    /// `channel list`
    Channels(Vec<v2::Channel>),
    /// One channel: `channel show`, and every command that changes one.
    Channel(Box<v2::Channel>),
    /// `channel overwrite list`
    Overwrites {
        /// The channel.
        channel_id: u64,
        /// Its overwrites.
        overwrites: Vec<v2::Overwrite>,
    },
    /// `role list`
    Roles(Vec<v2::Role>),
    /// One role: `role show`, and every command that changes one.
    Role(Box<v2::Role>),
    /// `member list`
    Members {
        /// The members of the page or pages, in ascending order of id.
        members: Vec<v2::Member>,
        /// No member with a greater id matches.
        reached_end: bool,
    },
    /// `member show`
    Member {
        /// The member.
        member: Box<v2::Member>,
        /// Their sessions that are in a voice channel.
        voice: Vec<v2::VoiceState>,
    },
    /// `ban list`
    Bans {
        /// The bans, newest first.
        bans: Vec<v2::Ban>,
        /// There is no older ban.
        reached_end: bool,
    },
    /// The ban a command made.
    Ban(Box<v2::Ban>),
    /// `joincode list`
    JoinCodes {
        /// The codes, newest first.
        join_codes: Vec<v2::JoinCode>,
        /// There is no older code.
        reached_end: bool,
    },
    /// `joincode create`
    JoinCodeCreated {
        /// The record of the code.
        join_code: Box<v2::JoinCode>,
        /// The join code as people hand it on, in one piece: the server's
        /// address, the hash of its key and the secret. Shown once.
        code: String,
        /// The same as a link, for a QR code or a web page.
        link: String,
    },
    /// `audit tail`
    Audit {
        /// The entries.
        entries: Vec<v2::AuditEntry>,
        /// There is no further entry in the direction of the listing.
        reached_end: bool,
    },
    /// `permissions`
    Permissions(Vec<PermissionRow>),
    /// `identity show`, `identity new`
    Identity {
        /// The public key.
        public_key: String,
        /// Its fingerprint.
        fingerprint: String,
    },
    /// `settings picture show`, `settings picture set`: the picture of
    /// the server; `None` when it has none.
    Picture(Option<Box<ServerPicture>>),
}

/// The picture of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerPicture {
    /// Its SHA-512 hash, as the settings name it: 128 hex digits.
    pub sha512: String,
    /// `jpeg` or `png`, as its content says.
    pub format: &'static str,
    /// The file. Never printed: `--out` writes it.
    pub bytes: Bytes,
}

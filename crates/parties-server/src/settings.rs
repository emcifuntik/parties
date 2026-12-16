//! The runtime settings of a server
//! (`docs/rust-rewrite/06-server-design.md` section 8, second layer), and
//! what the host fixes before the database is opened (first layer).
//!
//! [`Settings`] is the typed form of the wire message `ServerSettings`. It
//! is stored in the database, sent to every member, and changed by
//! `UpdateServerSettings`. The join password is part of it but never leaves
//! the server: members only learn whether one is set.
//!
//! [`WorldConfig`] is what the host decides and no request can change: who
//! the owner is (decision D-27), the ceilings, and the identity key of the
//! server, which the world needs to check a key link.

use core::fmt;

use parties_identity::handshake::{PASSWORD_KEY_LEN, PasswordKdfParams, PasswordKey};
use parties_identity::{Host, PublicKey};
use parties_perm::{LimitKind, NewMemberPolicy, Permissions, RoleLimits};
use parties_proto::v2;

use crate::bounds::{
    DEFAULT_AFK_TIMEOUT_SECONDS, DEFAULT_MAX_JOIN_CODE_LIFETIME_SECONDS,
    DEFAULT_MAX_SESSIONS_PER_MEMBER, DEFAULT_MAX_UNUSED_JOIN_CODES_PER_MEMBER,
    DEFAULT_SESSION_CEILING, DEFAULT_SPEAKER_LIMIT,
};

/// How a new identity becomes a member
/// (`docs/rust-rewrite/04-connection-security.md` section 5.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JoinPolicy {
    /// Anyone who connects.
    Open,
    /// Whoever proves knowledge of the join password.
    Password,
    /// Whoever presents a valid, unused join code.
    JoinCode,
    /// Whoever a moderator approves.
    Approval,
}

impl JoinPolicy {
    /// The policy as the wire names it.
    #[must_use]
    pub const fn to_wire(self) -> v2::JoinPolicy {
        match self {
            Self::Open => v2::JoinPolicy::Open,
            Self::Password => v2::JoinPolicy::Password,
            Self::JoinCode => v2::JoinPolicy::JoinCode,
            Self::Approval => v2::JoinPolicy::Approval,
        }
    }

    /// Reads a policy from a message or from the database. `None` for the
    /// unspecified value and for one this version does not know.
    #[must_use]
    pub fn from_wire(value: i32) -> Option<Self> {
        match v2::JoinPolicy::try_from(value).ok()? {
            v2::JoinPolicy::Open => Some(Self::Open),
            v2::JoinPolicy::Password => Some(Self::Password),
            v2::JoinPolicy::JoinCode => Some(Self::JoinCode),
            v2::JoinPolicy::Approval => Some(Self::Approval),
            v2::JoinPolicy::Unspecified => None,
        }
    }
}

/// What the connectionless server query reveals
/// (`docs/rust-rewrite/03-protocol-v2.md` section 8).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueryVisibility {
    /// The query is not answered.
    Off,
    /// Name and protocol versions.
    Basic,
    /// Adds the user count, the capacity and "requires a join credential".
    Full,
}

impl QueryVisibility {
    /// The value as the wire names it.
    #[must_use]
    pub const fn to_wire(self) -> v2::QueryVisibility {
        match self {
            Self::Off => v2::QueryVisibility::Off,
            Self::Basic => v2::QueryVisibility::Basic,
            Self::Full => v2::QueryVisibility::Full,
        }
    }

    /// Reads a value from a message or from the database.
    #[must_use]
    pub fn from_wire(value: i32) -> Option<Self> {
        match v2::QueryVisibility::try_from(value).ok()? {
            v2::QueryVisibility::Off => Some(Self::Off),
            v2::QueryVisibility::Basic => Some(Self::Basic),
            v2::QueryVisibility::Full => Some(Self::Full),
            v2::QueryVisibility::Unspecified => None,
        }
    }
}

/// The join password as the server stores it: the Argon2id parameters and
/// the key derived with them
/// (`docs/rust-rewrite/04-connection-security.md` section 5.3).
///
/// The key is enough to make proofs for this server, so it is a secret:
/// `Debug` does not print it, and it is sent to nobody.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinPassword {
    params: PasswordKdfParams,
    key: [u8; PASSWORD_KEY_LEN],
}

impl JoinPassword {
    /// The verifier of a password: the parameters, which are within the
    /// accepted bounds by construction, and the key derived with them.
    #[must_use]
    pub const fn new(params: PasswordKdfParams, key: [u8; PASSWORD_KEY_LEN]) -> Self {
        Self { params, key }
    }

    /// The parameters a client needs to derive the same key. They are
    /// public: `HelloAck` carries them.
    #[must_use]
    pub const fn params(&self) -> &PasswordKdfParams {
        &self.params
    }

    /// The key, for the database and for checking a proof. This reveals the
    /// secret.
    #[must_use]
    pub const fn expose_key(&self) -> &[u8; PASSWORD_KEY_LEN] {
        &self.key
    }

    /// The key as the type that verifies a `password_proof`.
    #[must_use]
    pub fn verifier(&self) -> PasswordKey {
        PasswordKey::from_bytes(&self.key)
    }

    /// The parameters as `HelloAck` carries them.
    #[must_use]
    pub fn to_wire(&self) -> v2::PasswordKdf {
        v2::PasswordKdf {
            algorithm: v2::KdfAlgorithm::Argon2id as i32,
            salt: parties_proto::bytes::Bytes::copy_from_slice(self.params.salt()),
            memory_kib: self.params.memory_kib(),
            iterations: self.params.iterations(),
            parallelism: self.params.parallelism(),
        }
    }
}

impl fmt::Debug for JoinPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinPassword")
            .field("params", &self.params)
            .finish_non_exhaustive()
    }
}

/// The runtime settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Incremented by every change.
    pub revision: u64,
    /// The display name of the server.
    pub name: String,
    /// The description; may be empty.
    pub description: String,
    /// The channel a new member lands in.
    pub default_channel: Option<parties_perm::ChannelId>,
    /// The voice channel idle participants are moved to.
    pub afk_channel: Option<parties_perm::ChannelId>,
    /// Idle time after which a participant is moved to the AFK channel.
    pub afk_timeout_seconds: u32,
    /// How a new identity becomes a member.
    pub join_policy: JoinPolicy,
    /// The join password, when one is set.
    pub join_password: Option<JoinPassword>,
    /// The identity level a new identity needs.
    pub min_identity_level: u32,
    /// The restrictions on members who are not yet trusted.
    pub new_members: NewMemberPolicy,
    /// How many members the server admits; 0 for no limit of its own.
    pub max_members: u32,
    /// How many sessions may be connected at once; 0 for the host's
    /// ceiling.
    pub max_sessions: u32,
    /// How many sessions one member may have at once; 0 for no limit.
    pub max_sessions_per_member: u32,
    /// What the server query reveals.
    pub query_visibility: QueryVisibility,
    /// The server-wide caps on role limits.
    pub limit_caps: RoleLimits,
    /// How many speakers are forwarded at once in a large voice channel; 0
    /// for no limit.
    pub speaker_limit: u32,
    /// Whether members may have profile pictures.
    pub pictures_enabled: bool,
    /// Whether "last seen" is shown for offline members.
    pub show_last_seen: bool,
    /// The longest lifetime a join code may be given, in seconds.
    pub max_join_code_lifetime_seconds: u32,
    /// How many unused join codes one member may hold; 0 for no limit.
    pub max_unused_join_codes_per_member: u32,
    /// The longest chat message in characters; 0 reads as the default of
    /// 4000, and the ceiling is 8000.
    pub max_message_chars: u32,
    /// The slow mode a new text channel starts with, in seconds; 0 for off.
    pub default_slow_mode_seconds: u32,
    /// Messages older than this many days are removed; 0 keeps them.
    pub message_retention_days: u32,
    /// Attachments older than this many days are removed; 0 keeps them.
    pub file_retention_days: u32,
    /// The size the file store is kept under, in MiB: the oldest attachments
    /// are removed while it is over, and an upload that would take it over
    /// is refused. 0 removes nothing, ever: the host's ceiling then only
    /// refuses new uploads.
    pub file_storage_quota: u32,
    /// Audit entries older than this many days are removed; 0 keeps them.
    /// The floor is 30 days.
    pub audit_retention_days: u32,
}

impl Settings {
    /// The settings of a server that has just been created.
    ///
    /// New members come in with a join code, which is the default way to
    /// grow a private community
    /// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
    /// section 5); the owner's key is admitted without one. The server
    /// query reveals the name and nothing more, and "last seen" is not
    /// shown, until the operator decides otherwise.
    #[must_use]
    pub fn new_server(new_members: NewMemberPolicy) -> Self {
        Self {
            revision: 1,
            name: "Parties".to_owned(),
            description: String::new(),
            default_channel: None,
            afk_channel: None,
            afk_timeout_seconds: DEFAULT_AFK_TIMEOUT_SECONDS,
            join_policy: JoinPolicy::JoinCode,
            join_password: None,
            min_identity_level: 0,
            new_members,
            max_members: 0,
            max_sessions: 0,
            max_sessions_per_member: DEFAULT_MAX_SESSIONS_PER_MEMBER,
            query_visibility: QueryVisibility::Basic,
            limit_caps: RoleLimits::UNLIMITED,
            speaker_limit: DEFAULT_SPEAKER_LIMIT,
            pictures_enabled: true,
            show_last_seen: false,
            max_join_code_lifetime_seconds: DEFAULT_MAX_JOIN_CODE_LIFETIME_SECONDS,
            max_unused_join_codes_per_member: DEFAULT_MAX_UNUSED_JOIN_CODES_PER_MEMBER,
            max_message_chars: 0,
            default_slow_mode_seconds: 0,
            message_retention_days: 0,
            file_retention_days: 0,
            file_storage_quota: 0,
            audit_retention_days: 0,
        }
    }

    /// Whether any retention is switched on: whether the server has
    /// something to remove by age or by size.
    #[must_use]
    pub const fn has_retention(&self) -> bool {
        self.message_retention_days != 0
            || self.file_retention_days != 0
            || self.file_storage_quota != 0
            || self.audit_retention_days != 0
    }

    /// What a new identity needs in order to become a member, as `HelloAck`
    /// carries it.
    #[must_use]
    pub fn join_requirements(&self) -> v2::JoinRequirements {
        v2::JoinRequirements {
            policy: self.join_policy.to_wire() as i32,
            password_kdf: match (self.join_policy, &self.join_password) {
                (JoinPolicy::Password, Some(password)) => Some(password.to_wire()),
                _ => None,
            },
            min_identity_level: self.min_identity_level,
        }
    }
}

/// The wire form of caps: a limit that is not capped is not set.
#[must_use]
pub fn caps_to_wire(caps: &RoleLimits) -> v2::LimitCaps {
    let cap = |kind: LimitKind| {
        let value = caps.get(kind);
        (value != u32::MAX).then_some(value)
    };
    v2::LimitCaps {
        max_video_bitrate: cap(LimitKind::MaxVideoBitrate),
        max_video_height: cap(LimitKind::MaxVideoHeight),
        max_video_fps: cap(LimitKind::MaxVideoFps),
        max_aux_audio_bitrate: cap(LimitKind::MaxAuxAudioBitrate),
        max_upload_size: cap(LimitKind::MaxUploadSize),
        daily_upload_quota: cap(LimitKind::DailyUploadQuota),
        max_published_video_tracks: cap(LimitKind::MaxPublishedVideoTracks),
    }
}

/// Reads caps from a message: a limit that is not set is not capped.
#[must_use]
pub fn caps_from_wire(caps: &v2::LimitCaps) -> RoleLimits {
    RoleLimits {
        max_video_bitrate: caps.max_video_bitrate.unwrap_or(u32::MAX),
        max_video_height: caps.max_video_height.unwrap_or(u32::MAX),
        max_video_fps: caps.max_video_fps.unwrap_or(u32::MAX),
        max_aux_audio_bitrate: caps.max_aux_audio_bitrate.unwrap_or(u32::MAX),
        max_upload_size: caps.max_upload_size.unwrap_or(u32::MAX),
        daily_upload_quota: caps.daily_upload_quota.unwrap_or(u32::MAX),
        max_published_video_tracks: caps.max_published_video_tracks.unwrap_or(u32::MAX),
    }
}

/// The wire form of the limits of a role or of a member.
#[must_use]
pub const fn limits_to_wire(limits: &RoleLimits) -> v2::RoleLimits {
    v2::RoleLimits {
        max_video_bitrate: limits.max_video_bitrate,
        max_video_height: limits.max_video_height,
        max_video_fps: limits.max_video_fps,
        max_aux_audio_bitrate: limits.max_aux_audio_bitrate,
        max_upload_size: limits.max_upload_size,
        daily_upload_quota: limits.daily_upload_quota,
        max_published_video_tracks: limits.max_published_video_tracks,
    }
}

/// Reads the limits of a role from a message.
#[must_use]
pub const fn limits_from_wire(limits: &v2::RoleLimits) -> RoleLimits {
    RoleLimits {
        max_video_bitrate: limits.max_video_bitrate,
        max_video_height: limits.max_video_height,
        max_video_fps: limits.max_video_fps,
        max_aux_audio_bitrate: limits.max_aux_audio_bitrate,
        max_upload_size: limits.max_upload_size,
        daily_upload_quota: limits.daily_upload_quota,
        max_published_video_tracks: limits.max_published_video_tracks,
    }
}

/// The wire form of the new-member policy.
#[must_use]
pub const fn new_members_to_wire(policy: &NewMemberPolicy) -> v2::NewMemberPolicy {
    v2::NewMemberPolicy {
        period_ms: policy.period_ms,
        require_role: policy.require_role,
        restricted: policy.restricted.bits(),
    }
}

/// Reads the new-member policy from a message. `None` when the mask has
/// bit 63 set, which no permission uses.
#[must_use]
pub fn new_members_from_wire(policy: &v2::NewMemberPolicy) -> Option<NewMemberPolicy> {
    Some(NewMemberPolicy {
        period_ms: policy.period_ms,
        require_role: policy.require_role,
        restricted: Permissions::from_bits(policy.restricted)?,
    })
}

/// Where people reach the server from outside: what every join code of the
/// server carries (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
/// section 5.2). The host configures it; the server cannot know it, since
/// the address it listens on is seldom the address others reach it at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublicAddress {
    /// `[public] address`: an IPv4 address, an IPv6 address or a host name.
    pub host: Host,
    /// `[public] port`; `None` for the port the server listens on.
    pub port: Option<u16>,
}

/// What the host fixes before the server opens its database
/// (`docs/rust-rewrite/06-server-design.md` section 8, the bootstrap file).
/// No request changes any of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldConfig {
    /// The identity key of the server. A key link is a statement about this
    /// server, so the world needs it to check one.
    pub server_identity: PublicKey,
    /// `[owner] key`: the identity key of the owner. The account that holds
    /// this key is the owner, and the key is admitted whatever the join
    /// policy says. Without it, the owner the database records stays
    /// (decision D-27).
    pub owner_key: Option<PublicKey>,
    /// `[ceilings] max_connections`: how many sessions may be connected at
    /// once. The runtime setting `max_sessions` cannot exceed it.
    pub max_sessions: u32,
    /// `[ceilings] max_unauthenticated`. The world does not use it; it is
    /// shown read-only on the statistics page.
    pub max_unauthenticated: u32,
    /// `[ceilings] max_file_storage_gb`, in MiB: the most the file store
    /// may hold. An upload that would take the store over it is refused;
    /// no file is ever removed for it. The runtime setting
    /// `file_storage_quota` cannot exceed it; 0 for no ceiling.
    pub max_file_storage: u32,
    /// `[listen] addresses`, as text. Shown read-only on the statistics
    /// page.
    pub listen_addresses: Vec<String>,
    /// `[listen] port`. Shown read-only on the statistics page.
    pub port: u16,
    /// `[public]`: the address join codes carry. Without it the server
    /// makes no join codes: a code that does not say where the server is
    /// would be of no use to the person it is handed to.
    pub public_address: Option<PublicAddress>,
    /// Which defaults a new database starts with
    /// (`docs/rust-rewrite/05-permissions-and-roles.md` section 9).
    pub preset: parties_perm::Preset,
}

impl WorldConfig {
    /// The configuration of a server with this identity key, no configured
    /// owner, the default ceilings and the Friends preset.
    #[must_use]
    pub const fn new(server_identity: PublicKey) -> Self {
        Self {
            server_identity,
            owner_key: None,
            max_sessions: DEFAULT_SESSION_CEILING,
            max_unauthenticated: 0,
            max_file_storage: 0,
            listen_addresses: Vec::new(),
            port: parties_proto::version::DEFAULT_PORT,
            public_address: None,
            preset: parties_perm::Preset::Friends,
        }
    }

    /// The configuration as the statistics page shows it.
    #[must_use]
    pub fn to_wire(&self) -> v2::HostConfiguration {
        v2::HostConfiguration {
            listen_addresses: self.listen_addresses.clone(),
            port: u32::from(self.port),
            max_connections: self.max_sessions,
            max_unauthenticated: self.max_unauthenticated,
            max_file_storage: self.max_file_storage,
            public_address: self
                .public_address
                .as_ref()
                .map_or_else(String::new, |public| public.host.to_string()),
            public_port: self
                .public_address
                .as_ref()
                .map_or(0, |public| u32::from(public.port.unwrap_or(self.port))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caps_round_trip_and_an_unset_cap_is_no_cap() {
        let caps = RoleLimits::UNLIMITED
            .with(LimitKind::MaxVideoHeight, 720)
            .with(LimitKind::MaxUploadSize, 0);
        let wire = caps_to_wire(&caps);
        assert_eq!(wire.max_video_height, Some(720));
        assert_eq!(wire.max_upload_size, Some(0));
        assert_eq!(wire.max_video_fps, None);
        assert_eq!(caps_from_wire(&wire), caps);
        assert_eq!(
            caps_from_wire(&v2::LimitCaps::default()),
            RoleLimits::UNLIMITED
        );
    }

    #[test]
    fn the_password_parameters_are_announced_only_under_the_password_policy() {
        let params = PasswordKdfParams::recommended(&[7; 16]).expect("parameters");
        let mut settings = Settings::new_server(NewMemberPolicy::OFF);
        settings.join_password = Some(JoinPassword::new(params, [1; 32]));
        assert_eq!(settings.join_requirements().password_kdf, None);
        settings.join_policy = JoinPolicy::Password;
        let kdf = settings
            .join_requirements()
            .password_kdf
            .expect("announced");
        assert_eq!(kdf.salt.as_ref(), [7; 16]);
        assert_eq!(kdf.algorithm, v2::KdfAlgorithm::Argon2id as i32);
    }

    #[test]
    fn the_join_password_is_not_printed() {
        let params = PasswordKdfParams::recommended(&[7; 16]).expect("parameters");
        let password = JoinPassword::new(params, [0xAB; 32]);
        let printed = format!("{password:?}");
        assert!(!printed.contains("171") && !printed.to_lowercase().contains("abab"));
    }
}

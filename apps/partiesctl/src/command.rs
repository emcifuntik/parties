//! What a command line asks for, as a plain value.
//!
//! [`crate::cli::parse`] makes an [`Invocation`] out of the arguments and
//! does nothing else; [`crate::exec`] carries its [`Command`] out against an
//! engine. Nothing here reads a file, the environment or the network.
//!
//! Secrets in these values ([`Secret`], [`ClaimToken`], a join code) are
//! wiped when dropped and print nothing of themselves in `Debug`.

use core::fmt;
use core::net::IpAddr;
use core::time::Duration;
use std::path::PathBuf;

use parties_identity::{Host, JoinCode, PublicKey, Zeroizing};
use parties_perm::Permissions;
use parties_proto::v2;

use crate::settings::{LimitName, SettingKey, SettingValue};
use crate::text::Moment;

/// A secret text: a join password. Wiped when dropped; `Debug` prints
/// nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    /// Wraps a secret.
    #[must_use]
    pub fn new(text: String) -> Self {
        Self(Zeroizing::new(text))
    }

    /// The secret itself.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Takes the secret out, still wiped when dropped.
    #[must_use]
    pub fn into_inner(self) -> Zeroizing<String> {
        self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The 32 bytes of an ownership claim token. Wiped when dropped; `Debug`
/// prints nothing of it.
#[derive(Clone, PartialEq, Eq)]
pub struct ClaimToken(Zeroizing<[u8; 32]>);

impl ClaimToken {
    /// Reads a token as the server prints it: 64 hex digits.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() != 64 || !text.is_ascii() {
            return None;
        }
        let mut bytes = Zeroizing::new([0u8; 32]);
        for (index, pair) in text.as_bytes().chunks_exact(2).enumerate() {
            let high = char::from(pair[0]).to_digit(16)?;
            let low = char::from(pair[1]).to_digit(16)?;
            bytes[index] = u8::try_from(high * 16 + low).ok()?;
        }
        Some(Self(bytes))
    }

    /// Finds the token in what the server wrote: the token alone, or the
    /// text of `owner-claim.txt`, where it is a line of its own.
    #[must_use]
    pub fn find(text: &str) -> Option<Self> {
        text.lines().find_map(Self::parse)
    }

    /// The bytes of the token.
    #[must_use]
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

impl fmt::Debug for ClaimToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClaimToken(..)")
    }
}

/// Where a secret comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source<T> {
    /// An argument or an environment variable carried it.
    Given(T),
    /// The first line of standard input.
    Stdin,
    /// A file.
    File(PathBuf),
}

/// The server of `--server`: where it is, and what the link vouches for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerAddress {
    /// The host.
    pub host: Host,
    /// The UDP port.
    pub port: u16,
    /// The server's identity key, when the link carries it (`#k=`): the
    /// trust anchor.
    pub key: Option<PublicKey>,
    /// The join code, when the link carries one (`/j/`).
    pub join_code: Option<JoinCode>,
}

/// Which server to connect to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A server over the network.
    Server(ServerAddress),
    /// The server on this host, with the local token of its data directory
    /// (`docs/rust-rewrite/07-server-management.md` section 7).
    Local {
        /// The server's data directory, when `--server-data` names it;
        /// otherwise the one of `PARTIES_DATA_DIR`, or the server's
        /// default ([`crate::local::data_dir`]).
        data_dir: Option<PathBuf>,
    },
}

/// Where the identity comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdentitySource {
    /// A key file.
    KeyFile(PathBuf),
    /// The data directory of the desktop client: its database and the
    /// keystore of the operating system.
    ClientData(PathBuf),
}

/// The join credential of a first contact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinSecret {
    /// A join code.
    Code(Source<JoinCode>),
    /// The join password.
    Password(Source<Secret>),
}

/// The options every command takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The server; a command that talks to one needs it.
    pub server: Option<Target>,
    /// The identity; a command that talks to a server needs it.
    pub identity: Option<IdentitySource>,
    /// The file of the servers trusted on first use, when it is not the
    /// default one.
    pub known_servers: Option<PathBuf>,
    /// Trust the key a server presents at the first contact, and record
    /// it.
    pub trust_on_first_use: bool,
    /// The join credential.
    pub join: Option<JoinSecret>,
    /// The display name of a new member.
    pub display_name: Option<String>,
    /// Write the result as JSON.
    pub json: bool,
    /// How long connecting, and each request, may take.
    pub timeout: Duration,
    /// The reason the audit log keeps.
    pub reason: String,
}

/// A role on the command line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleRef {
    /// By id.
    Id(u64),
    /// `@everyone`: the role every member has.
    Everyone,
}

/// Who an overwrite is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverwriteTarget {
    /// Every member with this role.
    Role(RoleRef),
    /// One member.
    Member(u64),
}

/// How the permissions of a role change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionEdit {
    /// The whole new set.
    Set(Permissions),
    /// Bits to add and bits to take away; the others stay as they are.
    Change {
        /// The bits to add.
        grant: Permissions,
        /// The bits to take away.
        revoke: Permissions,
    },
}

/// A range of network addresses: an address and how many of its leading
/// bits count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AddressRange {
    /// The address; the bits after the prefix are zero.
    pub address: IpAddr,
    /// The length of the prefix.
    pub prefix_len: u8,
}

/// What an audit entry is about, as a filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AuditTargetFilter {
    /// The kind of thing.
    pub kind: v2::AuditTargetKind,
    /// The id; 0 for every target of the kind.
    pub id: u64,
}

/// A new channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChannel {
    /// Its name.
    pub name: String,
    /// Text, voice or a category.
    pub kind: v2::ChannelKind,
    /// The category it is created in; 0 for the top level.
    pub parent: u64,
    /// Its topic.
    pub topic: String,
    /// Voice: how many members may be in it; 0 for no limit.
    pub user_limit: u32,
    /// Text: the slow mode in seconds; 0 for off.
    pub slow_mode: u32,
    /// The channel's own caps.
    pub caps: Vec<(LimitName, Option<u32>)>,
}

/// A change to a channel. What is `None` stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChannelEdit {
    /// A new name.
    pub name: Option<String>,
    /// A new topic.
    pub topic: Option<String>,
    /// Another category; 0 for the top level.
    pub parent: Option<u64>,
    /// A new user limit.
    pub user_limit: Option<u32>,
    /// A new slow mode, in seconds.
    pub slow_mode: Option<u32>,
    /// Caps to set or to remove; the others stay as they are.
    pub caps: Vec<(LimitName, Option<u32>)>,
}

/// A new role.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewRole {
    /// Its name.
    pub name: String,
    /// 0xRRGGBB; 0 for no colour.
    pub color: u32,
    /// The permissions it grants.
    pub permissions: Permissions,
    /// Listed separately in the member list.
    pub hoisted: bool,
    /// Anyone can mention it.
    pub mentionable: bool,
    /// Its members must sign in with a hardware key.
    pub requires_hardware_key: bool,
    /// Its limits.
    pub limits: Vec<(LimitName, u32)>,
}

/// A change to a role. What is `None` stays as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoleEdit {
    /// A new name.
    pub name: Option<String>,
    /// A new colour.
    pub color: Option<u32>,
    /// The permissions.
    pub permissions: Option<PermissionEdit>,
    /// Listed separately or not.
    pub hoisted: Option<bool>,
    /// Mentionable or not.
    pub mentionable: Option<bool>,
    /// Hardware key required or not.
    pub requires_hardware_key: Option<bool>,
    /// Limits to set; the others stay as they are.
    pub limits: Vec<(LimitName, u32)>,
}

/// A ban to make.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewBan {
    /// The member; 0 to ban an address range alone.
    pub member: u64,
    /// An address range.
    pub range: Option<AddressRange>,
    /// How long, in seconds; 0 for a ban that does not end.
    pub duration: u32,
    /// Also the address the member last connected from.
    pub with_address: bool,
    /// Also revoke the member's unused join codes.
    pub revoke_join_codes: bool,
}

/// Which part of the audit log to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditQuery {
    /// Keep reading new entries until stopped.
    pub follow: bool,
    /// How many entries at most; 0 for the server's default.
    pub limit: u32,
    /// Only entries older than this one.
    pub before: u64,
    /// Only entries newer than this one.
    pub after: u64,
    /// Only entries of this actor.
    pub actor: u64,
    /// Only entries of this action.
    pub action: Option<v2::AuditAction>,
    /// Only entries about this target.
    pub target: Option<AuditTargetFilter>,
    /// Only entries written at or after this moment.
    pub since: Option<Moment>,
    /// Only entries written before this moment.
    pub until: Option<Moment>,
}

/// One command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// `status`
    Status,
    /// `stats`
    Stats,

    /// `settings get [KEY]`
    SettingsGet {
        /// One setting, or all of them.
        key: Option<SettingKey>,
    },
    /// `settings set KEY VALUE ...`
    SettingsSet {
        /// The settings to change, in one request.
        changes: Vec<(SettingKey, SettingValue)>,
        /// The revision the change is based on; `None` for the current
        /// one.
        revision: Option<u64>,
    },
    /// `settings password`
    SettingsPassword {
        /// The new join password.
        password: Source<Secret>,
        /// As above.
        revision: Option<u64>,
    },
    /// `settings new-members`
    SettingsNewMembers {
        /// How long a member counts as new, in milliseconds.
        period_ms: Option<u64>,
        /// Whether a member without a role is restricted.
        require_role: Option<bool>,
        /// The permissions a restricted member loses.
        restricted: Option<Permissions>,
        /// As above.
        revision: Option<u64>,
    },
    /// `settings caps`
    SettingsCaps {
        /// Caps to set or to remove.
        caps: Vec<(LimitName, Option<u32>)>,
        /// As above.
        revision: Option<u64>,
    },

    /// `owner claim`
    OwnerClaim {
        /// The claim token.
        token: Source<ClaimToken>,
    },

    /// `channel list`
    ChannelList,
    /// `channel show ID`
    ChannelShow {
        /// The channel.
        id: u64,
    },
    /// `channel create`
    ChannelCreate(NewChannel),
    /// `channel update`, `channel rename`, `channel move`
    ChannelUpdate {
        /// The channel.
        id: u64,
        /// What changes.
        edit: ChannelEdit,
        /// The revision the change is based on; `None` for the current
        /// one.
        revision: Option<u64>,
    },
    /// `channel order`
    ChannelOrder {
        /// The category; 0 for the top level.
        parent: u64,
        /// Every channel of it, in the new order.
        ids: Vec<u64>,
    },
    /// `channel delete ID`
    ChannelDelete {
        /// The channel.
        id: u64,
    },
    /// `channel sync ID`
    ChannelSync {
        /// The channel.
        id: u64,
        /// As above.
        revision: Option<u64>,
    },
    /// `channel overwrite list ID`
    OverwriteList {
        /// The channel.
        channel: u64,
    },
    /// `channel overwrite set`
    OverwriteSet {
        /// The channel.
        channel: u64,
        /// Who the overwrite is for.
        target: OverwriteTarget,
        /// The bits it allows.
        allow: Permissions,
        /// The bits it denies.
        deny: Permissions,
        /// As above.
        revision: Option<u64>,
    },
    /// `channel overwrite delete`
    OverwriteDelete {
        /// The channel.
        channel: u64,
        /// Whose overwrite.
        target: OverwriteTarget,
        /// As above.
        revision: Option<u64>,
    },

    /// `role list`
    RoleList,
    /// `role show ROLE`
    RoleShow {
        /// The role.
        role: RoleRef,
    },
    /// `role create`
    RoleCreate(NewRole),
    /// `role update`
    RoleUpdate {
        /// The role.
        role: RoleRef,
        /// What changes.
        edit: RoleEdit,
        /// The revision the change is based on; `None` for the current
        /// one.
        revision: Option<u64>,
    },
    /// `role order`
    RoleOrder {
        /// Every role except `@everyone`, lowest first.
        ids: Vec<u64>,
    },
    /// `role delete ROLE`
    RoleDelete {
        /// The role.
        id: u64,
    },
    /// `role assign ROLE MEMBER`
    RoleAssign {
        /// The role.
        role: u64,
        /// The member.
        member: u64,
    },
    /// `role revoke ROLE MEMBER`
    RoleRevoke {
        /// The role.
        role: u64,
        /// The member.
        member: u64,
    },

    /// `member list`
    MemberList {
        /// Only members whose name contains this text.
        query: String,
        /// Only members with this role; 0 for any.
        role: u64,
        /// Only members with a greater id.
        after: u64,
        /// How many at most; 0 for the server's default.
        limit: u32,
        /// Every page, not only the first.
        all: bool,
    },
    /// `member show ID`
    MemberShow {
        /// The member.
        id: u64,
    },
    /// `member nickname ID [NICKNAME]`
    MemberNickname {
        /// The member.
        id: u64,
        /// The nickname; empty restores the display name.
        nickname: String,
    },
    /// `member kick ID`
    MemberKick {
        /// The member.
        id: u64,
    },
    /// `member ban`, `ban add`
    Ban(NewBan),
    /// `member unban`, `ban remove`
    Unban {
        /// The ban.
        ban: u64,
    },
    /// `member timeout ID DURATION`
    MemberTimeout {
        /// The member.
        id: u64,
        /// How long from now, in seconds; 0 lifts the timeout.
        duration: u32,
    },
    /// `member mute ID`
    MemberMute {
        /// The member.
        id: u64,
        /// Set or clear.
        muted: bool,
    },
    /// `member deafen ID`
    MemberDeafen {
        /// The member.
        id: u64,
        /// Set or clear.
        deafened: bool,
    },
    /// `member move ID CHANNEL`
    MemberMove {
        /// The member.
        id: u64,
        /// The voice channel to move them to.
        channel: u64,
        /// One session; 0 for every session in a voice channel.
        session: u64,
    },
    /// `member disconnect ID`
    MemberDisconnect {
        /// The member.
        id: u64,
        /// One session; 0 for every session in a voice channel.
        session: u64,
    },
    /// `member remove-picture ID`
    MemberRemovePicture {
        /// The member.
        id: u64,
    },

    /// `ban list`
    BanList {
        /// Only bans made before this one.
        before: u64,
        /// How many at most; 0 for the server's default.
        limit: u32,
        /// Every page.
        all: bool,
    },

    /// `joincode create`
    JoinCodeCreate {
        /// Free text for the creator.
        label: String,
        /// How often it can be redeemed; 0 for once.
        max_uses: u32,
        /// How long it is valid, in seconds; 0 for the server's default.
        lifetime: u32,
        /// The roles it grants.
        roles: Vec<u64>,
    },
    /// `joincode list`
    JoinCodeList {
        /// Only codes created before this one.
        before: u64,
        /// How many at most; 0 for the server's default.
        limit: u32,
        /// Every page.
        all: bool,
        /// Also codes that are spent, expired or revoked.
        include_inactive: bool,
        /// Only codes this member created; 0 for every visible code.
        creator: u64,
    },
    /// `joincode revoke ID`
    JoinCodeRevoke {
        /// The join code.
        id: u64,
    },

    /// `audit tail`
    AuditTail(AuditQuery),

    /// `message delete ID`
    MessageDelete {
        /// The message.
        id: u64,
    },
    /// `message pin ID`, `message unpin ID`
    MessagePin {
        /// The message.
        id: u64,
        /// Pin or unpin.
        pinned: bool,
    },

    /// `permissions`: the catalogue. Needs no server.
    Permissions,
    /// `identity new FILE`. Needs no server.
    IdentityNew {
        /// Where the key file is written.
        path: PathBuf,
    },
    /// `identity show`. Needs no server.
    IdentityShow,
}

impl Command {
    /// Whether the command talks to a server.
    #[must_use]
    pub const fn needs_server(&self) -> bool {
        !matches!(
            self,
            Self::Permissions | Self::IdentityNew { .. } | Self::IdentityShow
        )
    }

    /// Whether the command needs the identity.
    #[must_use]
    pub const fn needs_identity(&self) -> bool {
        !matches!(self, Self::Permissions | Self::IdentityNew { .. })
    }
}

/// A command line, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invocation {
    /// The options every command takes.
    pub options: Options,
    /// The command.
    pub command: Command,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_claim_token_is_64_hex_digits() {
        let text = "00112233445566778899aabbccddeeff00112233445566778899AABBCCDDEEFF";
        let token = ClaimToken::parse(text).expect("a token");
        assert_eq!(token.expose()[0], 0x00);
        assert_eq!(token.expose()[1], 0x11);
        assert_eq!(token.expose()[31], 0xff);
        assert_eq!(ClaimToken::parse(&format!("  {text}\n")), Some(token));
        assert_eq!(ClaimToken::parse(&text[1..]), None);
        assert_eq!(ClaimToken::parse(&format!("{text}00")), None);
        assert_eq!(ClaimToken::parse(&text.replace('a', "g")), None);
        assert_eq!(ClaimToken::parse(&text.replace("00", "é")), None);
        assert_eq!(ClaimToken::parse(""), None);
    }

    #[test]
    fn the_token_is_found_in_the_claim_file() {
        let token = "ab".repeat(32);
        let file = format!(
            "This server has no owner yet.\n\
             Server fingerprint: 00:11\n\
             Join link (put the server's host name in place of HOST): parties://HOST:7800#k=abc\n\
             One-time ownership claim token (valid for 24 hours, admits its bearer once as the owner):\n\
             {token}\n"
        );
        assert_eq!(ClaimToken::find(&file), ClaimToken::parse(&token));
        assert_eq!(ClaimToken::find(&token), ClaimToken::parse(&token));
        assert_eq!(ClaimToken::find("no token here\n"), None);
    }

    #[test]
    fn secrets_do_not_print() {
        let secret = Secret::new("hunter2".to_owned());
        assert_eq!(format!("{secret:?}"), "Secret(..)");
        let token = ClaimToken::parse(&"ab".repeat(32)).expect("a token");
        assert_eq!(format!("{token:?}"), "ClaimToken(..)");
        let source = Source::Given(secret);
        assert!(!format!("{source:?}").contains("hunter2"));
    }
}

//! What a server remembers: the state that is stored in the database and
//! held in memory by the world
//! (`docs/rust-rewrite/06-server-design.md` sections 5.1 and 7).
//!
//! [`Durable`] is that state as one value. The storage loads it
//! ([`crate::Storage::load`]) and the world holds it
//! ([`crate::World::durable`]); the two are equal after every request, which
//! is what the property tests check. Everything that lives only as long as
//! the process (sessions, voice states, tracks, presence) is not here, and
//! neither is the chat: messages are read from the database when someone
//! asks for them and are never held in memory.
//!
//! Identifiers of users, roles and channels are the newtypes of
//! `parties-perm`, because every one of them ends up in a call to the
//! permission engine.

use core::fmt;
use core::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::collections::BTreeMap;

use parties_identity::{PublicKey, Zeroizing};
use parties_perm::{
    ChannelId, Overwrite, OverwriteTarget, Role, RoleId, RoleLimits, Timestamp, UserId,
};
use parties_proto::ids::{AttachmentId, JoinCodeId};
use parties_proto::limits::{
    CONTENT_HASH_LEN, PICTURE_CACHE_KEY_LEN, PICTURE_HASH_LEN, UPLOAD_TOKEN_LEN,
};
use parties_proto::v2;

use crate::bounds::{MIN_BAN_PREFIX_V4, MIN_BAN_PREFIX_V6};
use crate::ids::BanId;
use crate::settings::Settings;

/// SHA-512 of a profile picture: how a picture is addressed everywhere
/// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 3.3).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PictureHash(pub [u8; PICTURE_HASH_LEN]);

impl PictureHash {
    /// Reads a hash from the bytes of a message. `None` unless there are
    /// exactly 64.
    #[must_use]
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        <[u8; PICTURE_HASH_LEN]>::try_from(bytes).ok().map(Self)
    }

    /// The 64 bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; PICTURE_HASH_LEN] {
        &self.0
    }
}

impl fmt::Debug for PictureHash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PictureHash(")?;
        for byte in &self.0[..4] {
            write!(f, "{byte:02x}")?;
        }
        write!(f, "..)")
    }
}

/// A role with everything the server stores about it. The part the
/// permission engine reads is [`RoleState::role`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoleState {
    /// Identifier, position, permission mask and limits.
    pub role: Role,
    /// Incremented by every change to the role.
    pub revision: u64,
    /// The display name.
    pub name: String,
    /// `0xRRGGBB`; 0 for no colour.
    pub color: u32,
    /// Members with this role are listed separately.
    pub hoisted: bool,
    /// Anyone can mention the role.
    pub mentionable: bool,
    /// Members holding the role must sign in with a hardware key. Stored and
    /// sent; a request that sets it is refused until hardware keys are
    /// verified (see the crate documentation).
    pub requires_hardware_key: bool,
    /// When the role was created.
    pub created_at: Timestamp,
}

/// The kind of a channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ChannelKind {
    /// Groups channels and carries overwrites they can be synced with.
    Category,
    /// A voice channel.
    Voice,
    /// A text channel.
    Text,
}

impl ChannelKind {
    /// The number the database stores, which is also the number of the kind
    /// on the wire.
    #[must_use]
    pub const fn code(self) -> i64 {
        match self {
            Self::Category => 1,
            Self::Voice => 2,
            Self::Text => 3,
        }
    }

    /// The kind in a word, as the audit log says it.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Category => "category",
            Self::Voice => "voice",
            Self::Text => "text",
        }
    }

    /// Reads a stored or transmitted number. `None` for a kind this version
    /// does not know.
    #[must_use]
    pub const fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Category),
            2 => Some(Self::Voice),
            3 => Some(Self::Text),
            _ => None,
        }
    }
}

/// A channel or a category.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelState {
    /// The identifier.
    pub id: ChannelId,
    /// Incremented by every change to the channel, its overwrites included.
    pub revision: u64,
    /// Category, voice or text.
    pub kind: ChannelKind,
    /// The category the channel is in; `None` at the top level. A category
    /// is always at the top level.
    pub parent: Option<ChannelId>,
    /// The place among the channels with the same parent, lowest first. The
    /// positions of one parent are 0, 1, 2 and so on without a gap.
    pub position: u32,
    /// The name.
    pub name: String,
    /// The topic; may be empty.
    pub topic: String,
    /// The channel's own overwrites, ordered by target, one per target, none
    /// of them empty.
    pub overwrites: Vec<Overwrite>,
    /// Voice: how many participants the channel takes; 0 for no limit.
    pub user_limit: u32,
    /// The channel's own caps on role limits; [`RoleLimits::UNLIMITED`] for
    /// none.
    pub limit_caps: RoleLimits,
    /// Text: the least time between two messages of one member; 0 for off.
    pub slow_mode_seconds: u32,
    /// When the channel was created.
    pub created_at: Timestamp,
}

impl ChannelState {
    /// The overwrite of the channel for `target`, if it has one.
    #[must_use]
    pub fn overwrite_for(&self, target: OverwriteTarget) -> Option<&Overwrite> {
        self.overwrites
            .iter()
            .find(|overwrite| overwrite.target() == target)
    }
}

/// The algorithm of an identity key. Only software Ed25519 keys sign in
/// today; the numbers are those of the wire and of the database, so the
/// hardware-backed kinds can be added without a migration.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyAlgorithm {
    /// A software Ed25519 key, or one derived from a passkey.
    Ed25519,
}

impl KeyAlgorithm {
    /// The number the database stores and the wire carries.
    #[must_use]
    pub const fn code(self) -> i64 {
        match self {
            Self::Ed25519 => 1,
        }
    }

    /// Reads a stored or transmitted number.
    #[must_use]
    pub const fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Ed25519),
            _ => None,
        }
    }
}

/// One key of an account
/// (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md` section 6.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AccountKey {
    /// The algorithm of the key.
    pub algorithm: KeyAlgorithm,
    /// The public key.
    pub key: PublicKey,
    /// Free text chosen by the user, for example "spare key".
    pub label: String,
    /// When the key was added to the account.
    pub added_at: Timestamp,
    /// When the key last signed in; `None` for never.
    pub last_used_at: Option<Timestamp>,
}

/// A member: an account that has joined the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberState {
    /// The identifier.
    pub id: UserId,
    /// The default display name.
    pub display_name: String,
    /// The name on this server; empty when the member set none.
    pub nickname: String,
    /// The roles the member has, in ascending order of identifier.
    /// `@everyone` is implied and never listed.
    pub roles: Vec<RoleId>,
    /// The profile picture the server holds for the member.
    pub picture: Option<PictureHash>,
    /// When the member joined.
    pub joined_at: Timestamp,
    /// When the member's last session ended; `None` before the first one
    /// has.
    pub last_seen_at: Option<Timestamp>,
    /// The member is timed out until this instant.
    pub timeout_until: Option<Timestamp>,
    /// The member's audio is not forwarded, in any channel.
    pub server_muted: bool,
    /// The member receives no audio.
    pub server_deafened: bool,
    /// The identity level the member showed when they joined.
    pub identity_level: u32,
    /// The join code that admitted the member, if one did. The code may
    /// have been removed since.
    pub joined_with_code: Option<JoinCodeId>,
    /// Who created that join code.
    pub invited_by: Option<UserId>,
    /// The address the member last connected from. Kept for one purpose: a
    /// ban "with the address" needs it
    /// (`docs/rust-rewrite/04-connection-security.md` sections 6.3 and 12).
    /// It is shown to nobody.
    pub last_address: Option<IpAddr>,
    /// The keys of the account, in the order they were added. Never empty.
    pub keys: Vec<AccountKey>,
}

impl MemberState {
    /// Whether the member has `role`. `@everyone` is not listed.
    #[must_use]
    pub fn has_role(&self, role: RoleId) -> bool {
        self.roles.binary_search(&role).is_ok()
    }

    /// The account's record of `key`.
    #[must_use]
    pub fn key(&self, key: &PublicKey) -> Option<&AccountKey> {
        self.keys.iter().find(|held| held.key == *key)
    }
}

/// A join code as the server keeps it. The code itself is not here: only
/// its hash (`docs/rust-rewrite/13-profiles-access-and-hardware-keys.md`
/// section 5.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinCodeRecord {
    /// The identifier; it also says when the code was created.
    pub id: JoinCodeId,
    /// SHA-256 over a domain label and the ten symbols of the code.
    pub code_hash: [u8; 32],
    /// Free text for the creator.
    pub label: String,
    /// Who created the code.
    pub creator: UserId,
    /// How often the code can be redeemed.
    pub max_uses: u32,
    /// When the code stops admitting anyone.
    pub expires_at: Timestamp,
    /// When someone revoked the code; `None` when nobody did.
    pub revoked_at: Option<Timestamp>,
    /// The roles a member who redeems the code gets, in ascending order.
    pub roles: Vec<RoleId>,
    /// The members who redeemed the code, in the order they did.
    pub redeemed_by: Vec<UserId>,
}

/// Whether a join code can still be redeemed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum JoinCodeStatus {
    /// It can be redeemed.
    Active,
    /// Every use is spent.
    Spent,
    /// It expired with uses left.
    Expired,
    /// Someone revoked it.
    Revoked,
}

impl JoinCodeRecord {
    /// How often the code has been redeemed.
    #[must_use]
    pub fn uses(&self) -> u32 {
        u32::try_from(self.redeemed_by.len()).unwrap_or(u32::MAX)
    }

    /// The state of the code at `now`. A code that expires at T has expired
    /// at T.
    #[must_use]
    pub fn status(&self, now: Timestamp) -> JoinCodeStatus {
        if self.revoked_at.is_some() {
            JoinCodeStatus::Revoked
        } else if self.uses() >= self.max_uses {
            JoinCodeStatus::Spent
        } else if now >= self.expires_at {
            JoinCodeStatus::Expired
        } else {
            JoinCodeStatus::Active
        }
    }
}

/// A range of addresses: an address and the number of leading bits that
/// count. IPv4 and IPv6 ranges are separate; an IPv4-mapped IPv6 address
/// (`::ffff:a.b.c.d`) is read as the IPv4 address it carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct IpRange {
    network: IpAddr,
    prefix_len: u8,
}

/// The prefix length is longer than the address.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a prefix of {prefix_len} bits is longer than the address")]
pub struct PrefixTooLong {
    /// The prefix length that was given.
    pub prefix_len: u8,
}

/// The address a peer really has: an IPv4-mapped IPv6 address becomes the
/// IPv4 address.
#[must_use]
pub fn canonical_ip(address: IpAddr) -> IpAddr {
    match address {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => IpAddr::V6(v6),
        },
        v4 @ IpAddr::V4(_) => v4,
    }
}

/// Whether a ban of an address can apply to `address`: never to a loopback
/// address (`127.0.0.0/8`, `::1`). A peer there is on the server's own
/// machine, where the local console connects from
/// (`docs/rust-rewrite/07-server-management.md` section 7): a ban that held
/// it would shut out the one way to lift the ban. A ban of a key still
/// refuses that key from a loopback address.
#[must_use]
pub fn address_can_be_banned(address: IpAddr) -> bool {
    !canonical_ip(address).is_loopback()
}

impl IpRange {
    /// The range of the addresses that share the first `prefix_len` bits of
    /// `address`. The bits after the prefix are cleared.
    ///
    /// # Errors
    ///
    /// [`PrefixTooLong`] for more than 32 bits of an IPv4 address or more
    /// than 128 of an IPv6 address.
    pub fn new(address: IpAddr, prefix_len: u8) -> Result<Self, PrefixTooLong> {
        let network = match canonical_ip(address) {
            IpAddr::V4(v4) => {
                if prefix_len > 32 {
                    return Err(PrefixTooLong { prefix_len });
                }
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(prefix_len))
                    .unwrap_or(0);
                IpAddr::V4(Ipv4Addr::from_bits(v4.to_bits() & mask))
            }
            IpAddr::V6(v6) => {
                if prefix_len > 128 {
                    return Err(PrefixTooLong { prefix_len });
                }
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(prefix_len))
                    .unwrap_or(0);
                IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() & mask))
            }
        };
        Ok(Self {
            network,
            prefix_len,
        })
    }

    /// The range that holds exactly one address.
    #[must_use]
    pub fn single(address: IpAddr) -> Self {
        let network = canonical_ip(address);
        let prefix_len = match network {
            IpAddr::V4(_) => 32,
            IpAddr::V6(_) => 128,
        };
        Self {
            network,
            prefix_len,
        }
    }

    /// The first address of the range.
    #[must_use]
    pub const fn network(&self) -> IpAddr {
        self.network
    }

    /// How many leading bits count.
    #[must_use]
    pub const fn prefix_len(&self) -> u8 {
        self.prefix_len
    }

    /// Whether the range is narrow enough to be banned: at least
    /// [`MIN_BAN_PREFIX_V4`] leading bits of an IPv4 address,
    /// [`MIN_BAN_PREFIX_V6`] of an IPv6 address. A wider one would shut out
    /// whole providers, or with a prefix of 0 everybody.
    #[must_use]
    pub const fn is_bannable(&self) -> bool {
        self.prefix_len
            >= match self.network {
                IpAddr::V4(_) => MIN_BAN_PREFIX_V4,
                IpAddr::V6(_) => MIN_BAN_PREFIX_V6,
            }
    }

    /// The range the address of a member is banned as: the address itself
    /// for IPv4, its /64 for IPv6, where one host has many addresses.
    #[must_use]
    pub fn of_member(address: IpAddr) -> Self {
        match canonical_ip(address) {
            v4 @ IpAddr::V4(_) => Self::single(v4),
            IpAddr::V6(v6) => Self {
                network: IpAddr::V6(Ipv6Addr::from_bits(v6.to_bits() & (u128::MAX << 64))),
                prefix_len: 64,
            },
        }
    }

    /// The first address of the range as its bytes in network byte order.
    #[must_use]
    pub fn network_bytes(&self) -> Vec<u8> {
        match self.network {
            IpAddr::V4(address) => address.octets().to_vec(),
            IpAddr::V6(address) => address.octets().to_vec(),
        }
    }

    /// Reads a range from the bytes of its first address, 4 or 16 of them,
    /// and a prefix length. `None` for another number of bytes or a prefix
    /// longer than the address. The bits after the prefix are cleared.
    #[must_use]
    pub fn from_bytes(address: &[u8], prefix_len: u32) -> Option<Self> {
        let address = match address.len() {
            4 => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(address).ok()?)),
            16 => IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(address).ok()?)),
            _ => return None,
        };
        Self::new(address, u8::try_from(prefix_len).ok()?).ok()
    }

    /// The range as the wire carries it.
    #[must_use]
    pub fn to_wire(&self) -> v2::AddressRange {
        v2::AddressRange {
            address: self.network_bytes().into(),
            prefix_len: u32::from(self.prefix_len),
        }
    }

    /// Whether `address` is in the range.
    #[must_use]
    pub fn contains(&self, address: IpAddr) -> bool {
        match (self.network, canonical_ip(address)) {
            (IpAddr::V4(network), IpAddr::V4(address)) => {
                let mask = u32::MAX
                    .checked_shl(32 - u32::from(self.prefix_len))
                    .unwrap_or(0);
                address.to_bits() & mask == network.to_bits()
            }
            (IpAddr::V6(network), IpAddr::V6(address)) => {
                let mask = u128::MAX
                    .checked_shl(128 - u32::from(self.prefix_len))
                    .unwrap_or(0);
                address.to_bits() & mask == network.to_bits()
            }
            _ => false,
        }
    }
}

impl fmt::Display for IpRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.network, self.prefix_len)
    }
}

/// A ban: a member, a range of addresses, or both
/// (`docs/rust-rewrite/04-connection-security.md` section 6.3).
///
/// A banned member is removed from the server, so the ban cannot name an
/// account that still exists. It keeps what refuses them when they come
/// back: every key their account held, and with `member_address` the
/// address they last connected from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ban {
    /// The identifier.
    pub id: BanId,
    /// The member who was banned, as their id was. `None` for a ban of an
    /// address range alone.
    pub user: Option<UserId>,
    /// The name the member had when they were banned.
    pub display_name: String,
    /// The keys of the banned account, in ascending order. A login with any
    /// of them is refused.
    pub keys: Vec<PublicKey>,
    /// The address range a moderator named.
    pub address_range: Option<IpRange>,
    /// The address the member last connected from, banned with them: the
    /// address itself for IPv4, its /64 for IPv6. Not shown to moderators.
    pub member_address: Option<IpRange>,
    /// Why, as the moderator wrote it.
    pub reason: String,
    /// Who banned; `None` for the host.
    pub actor: Option<UserId>,
    /// When the ban was made.
    pub created_at: Timestamp,
    /// When the ban ends; `None` when it does not. A ban until T has ended
    /// at T.
    pub expires_at: Option<Timestamp>,
}

impl Ban {
    /// Whether the ban is in force at `now`.
    #[must_use]
    pub fn is_active(&self, now: Timestamp) -> bool {
        self.expires_at.is_none_or(|until| now < until)
    }

    /// Whether the ban covers a login with this key from this address.
    #[must_use]
    pub fn covers(&self, key: &PublicKey, address: IpAddr) -> bool {
        self.keys.binary_search(key).is_ok() || self.covers_address(address)
    }

    /// Whether the address ranges of the ban hold `address`. Never a
    /// loopback address ([`address_can_be_banned`]).
    #[must_use]
    pub fn covers_address(&self, address: IpAddr) -> bool {
        address_can_be_banned(address) && self.ranges().any(|range| range.contains(address))
    }

    /// The address ranges of the ban.
    pub fn ranges(&self) -> impl Iterator<Item = IpRange> {
        [self.address_range, self.member_address]
            .into_iter()
            .flatten()
    }

    /// The ban as moderators see it.
    #[must_use]
    pub fn to_wire(&self) -> v2::Ban {
        v2::Ban {
            id: self.id.0,
            user_id: self.user.map_or(0, |user| user.0),
            display_name: self.display_name.clone(),
            address_range: self.address_range.map(|range| range.to_wire()),
            with_address: self.member_address.is_some(),
            actor_id: self.actor.map_or(0, |actor| actor.0),
            reason: self.reason.clone(),
            expires_at_ms: self.expires_at.map_or(0, |until| until.0),
        }
    }
}

/// The type of a stored profile picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PictureType {
    /// JPEG.
    Jpeg,
    /// PNG.
    Png,
}

impl PictureType {
    /// The number the database stores.
    #[must_use]
    pub const fn code(self) -> i64 {
        match self {
            Self::Jpeg => 1,
            Self::Png => 2,
        }
    }

    /// Reads a stored number.
    #[must_use]
    pub const fn from_code(code: i64) -> Option<Self> {
        match code {
            1 => Some(Self::Jpeg),
            2 => Some(Self::Png),
            _ => None,
        }
    }

    /// The format as the wire names it.
    #[must_use]
    pub const fn to_wire(self) -> v2::PictureFormat {
        match self {
            Self::Jpeg => v2::PictureFormat::Jpeg,
            Self::Png => v2::PictureFormat::Png,
        }
    }

    /// Reads a format from a message. `None` for the unspecified value and
    /// for one this version does not know.
    #[must_use]
    pub fn from_wire(value: i32) -> Option<Self> {
        match v2::PictureFormat::try_from(value).ok()? {
            v2::PictureFormat::Jpeg => Some(Self::Jpeg),
            v2::PictureFormat::Png => Some(Self::Png),
            v2::PictureFormat::Unspecified => None,
        }
    }
}

/// What the server knows about a picture it holds. The bytes are in the
/// database too, in the same row; they are read when a member fetches the
/// picture and are not held in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureInfo {
    /// The size of the picture in bytes.
    pub size: u32,
    /// The format of the picture.
    pub media_type: PictureType,
    /// When the picture was stored.
    pub added_at: Timestamp,
}

/// An upload that is announced or finished and that no message names yet
/// (`docs/rust-rewrite/03-protocol-v2.md` section 7). The bytes are a file
/// of the network part, named by the attachment id; this is the record the
/// world accounts with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingUpload {
    /// The attachment the upload becomes.
    pub id: AttachmentId,
    /// The channel the file was announced for.
    pub channel: ChannelId,
    /// The member who announced it.
    pub uploader: UserId,
    /// The file name, cleaned.
    pub name: String,
    /// The exact length of the file in bytes.
    pub size: u64,
    /// The media type: what the uploader claimed until the upload is
    /// complete, what the server found in the content afterwards.
    pub media_type: String,
    /// SHA-512 of the file, as announced.
    pub sha512: [u8; CONTENT_HASH_LEN],
    /// The size in pixels the uploader stated; 0 when unknown.
    pub width: u32,
    /// See `width`.
    pub height: u32,
    /// The token that opens the upload stream.
    pub token: [u8; UPLOAD_TOKEN_LEN],
    /// Every byte arrived and passed the checks of the network part.
    pub complete: bool,
    /// When the upload was announced. The daily quota counts from here.
    pub created_at: Timestamp,
    /// When a stream last carried the token, or when the upload completed:
    /// what the two lifetimes of an upload count from.
    pub touched_at: Timestamp,
}

/// The join code of a server without an owner: whoever joins with it
/// becomes the owner (`docs/rust-rewrite/07-server-management.md`
/// section 2). The host prints the code; the server keeps the hash of its
/// secret, as it does for every join code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnerCode {
    /// The stored form of the secret: the hash join codes are kept as.
    pub secret_hash: [u8; 32],
}

/// The cache key of the server: 32 random bytes it makes at its first
/// start, keeps in its database for as long as it lives, and gives to
/// every session that signs in, in the state snapshot and nowhere else
/// (`docs/rust-rewrite/06-server-design.md` section 7.1;
/// `docs/rust-rewrite/08-client-design.md` section 6.4). A client seals
/// the pictures it keeps on disk with keys derived from it and holds it
/// in memory only, so a member who is removed, and whose client does what
/// it should, cannot open them afterwards.
///
/// It is not part of [`Durable`], which is printed and compared: `Debug`
/// shows nothing of it, and it is wiped when dropped. It is never
/// changed: there is no rotation.
#[derive(Clone, PartialEq, Eq)]
pub struct PictureCacheKey(Zeroizing<[u8; PICTURE_CACHE_KEY_LEN]>);

impl PictureCacheKey {
    /// A new key from the operating system's generator. `None` when the
    /// system gave no random bytes.
    #[must_use]
    pub fn generate() -> Option<Self> {
        let mut bytes = Zeroizing::new([0_u8; PICTURE_CACHE_KEY_LEN]);
        getrandom::fill(bytes.as_mut_slice()).ok()?;
        Some(Self(bytes))
    }

    /// The key these bytes are: what the database held. `None` unless
    /// there are exactly 32.
    #[must_use]
    pub fn from_slice(bytes: &[u8]) -> Option<Self> {
        let mut key = Zeroizing::new([0_u8; PICTURE_CACHE_KEY_LEN]);
        if bytes.len() != key.len() {
            return None;
        }
        key.copy_from_slice(bytes);
        Some(Self(key))
    }

    /// The bytes of the key: for the snapshot of a session that signed
    /// in, and for the database.
    #[must_use]
    pub fn expose(&self) -> &[u8; PICTURE_CACHE_KEY_LEN] {
        &self.0
    }
}

impl fmt::Debug for PictureCacheKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PictureCacheKey(..)")
    }
}

/// Everything the server remembers across restarts, as one value. The
/// one thing it remembers that is not here is its cache key
/// ([`PictureCacheKey`]), which is a secret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Durable {
    /// The runtime settings.
    pub settings: Settings,
    /// The owner, once the owner's key has signed in or ownership was
    /// recorded before. Who the owner is comes from the host's
    /// configuration (decision D-27).
    pub owner: Option<UserId>,
    /// All roles, `@everyone` included.
    pub roles: BTreeMap<RoleId, RoleState>,
    /// All channels and categories.
    pub channels: BTreeMap<ChannelId, ChannelState>,
    /// All members.
    pub members: BTreeMap<UserId, MemberState>,
    /// All join codes the server still keeps.
    pub join_codes: BTreeMap<JoinCodeId, JoinCodeRecord>,
    /// All bans the server still keeps.
    pub bans: BTreeMap<BanId, Ban>,
    /// The pictures the server holds.
    pub pictures: BTreeMap<PictureHash, PictureInfo>,
    /// The uploads that are under way or finished and not yet named by a
    /// message.
    pub uploads: BTreeMap<AttachmentId, PendingUpload>,
    /// The join code that makes its bearer the owner, while the server has
    /// no owner and the host issued one.
    pub owner_code: Option<OwnerCode>,
}

impl Durable {
    /// The built-in role every member has: the role at position 0.
    #[must_use]
    pub fn everyone(&self) -> Option<&RoleState> {
        self.roles.values().find(|role| role.role.position == 0)
    }

    /// The channels whose parent is `parent`, lowest position first.
    #[must_use]
    pub fn children(&self, parent: Option<ChannelId>) -> Vec<&ChannelState> {
        let mut children: Vec<&ChannelState> = self
            .channels
            .values()
            .filter(|channel| channel.parent == parent)
            .collect();
        children.sort_by_key(|channel| (channel.position, channel.id));
        children
    }
}

/// The limits of a role or the caps of a channel as the JSON text the
/// database stores: an object of the limits that are not `skip`, by their
/// stable names.
#[must_use]
pub fn limits_to_json(limits: &RoleLimits, skip: u32) -> String {
    let mut object = serde_json::Map::new();
    for kind in parties_perm::LimitKind::ALL {
        let value = limits.get(kind);
        if value != skip {
            object.insert(kind.name().to_owned(), serde_json::Value::from(value));
        }
    }
    serde_json::Value::Object(object).to_string()
}

/// Reads [`limits_to_json`] back. A limit the text does not name is
/// `absent`; a name this version does not know is ignored, so a database
/// written by a newer minor version still opens.
///
/// Returns `None` when the text is not a JSON object of unsigned 32-bit
/// numbers.
#[must_use]
pub fn limits_from_json(text: &str, absent: u32) -> Option<RoleLimits> {
    let value: serde_json::Value = serde_json::from_str(text).ok()?;
    let object = value.as_object()?;
    let mut limits = RoleLimits::NONE;
    for kind in parties_perm::LimitKind::ALL {
        let value = match object.get(kind.name()) {
            Some(value) => u32::try_from(value.as_u64()?).ok()?,
            None => absent,
        };
        limits.set(kind, value);
    }
    Some(limits)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_round_trip_through_json() {
        let limits = RoleLimits::EVERYONE_DEFAULT;
        let text = limits_to_json(&limits, 0);
        assert_eq!(limits_from_json(&text, 0), Some(limits));
        assert_eq!(limits_to_json(&RoleLimits::NONE, 0), "{}");
        assert_eq!(limits_from_json("{}", 0), Some(RoleLimits::NONE));

        let caps = RoleLimits::UNLIMITED.with(parties_perm::LimitKind::MaxVideoHeight, 720);
        let text = limits_to_json(&caps, u32::MAX);
        assert_eq!(text, r#"{"max_video_height":720}"#);
        assert_eq!(limits_from_json(&text, u32::MAX), Some(caps));
    }

    #[test]
    fn a_range_is_bannable_from_the_least_prefix_on() {
        let range = |text: &str, prefix| {
            IpRange::new(text.parse().expect("address"), prefix).expect("range")
        };
        assert!(!range("0.0.0.0", 0).is_bannable());
        assert!(!range("10.0.0.0", 8).is_bannable());
        assert!(!range("10.20.0.0", 15).is_bannable());
        assert!(range("10.20.0.0", 16).is_bannable());
        assert!(range("10.20.30.40", 32).is_bannable());
        assert!(!range("::", 0).is_bannable());
        assert!(!range("2001:db8::", 31).is_bannable());
        assert!(range("2001:db8::", 32).is_bannable());
        assert!(range("2001:db8::1", 128).is_bannable());
        // An IPv4-mapped address is the IPv4 address it carries, and its
        // prefix counts as one of an IPv4 address.
        assert!(
            IpRange::new("::ffff:10.20.0.0".parse().expect("address"), 16)
                .is_ok_and(|range| range.is_bannable())
        );
    }

    #[test]
    fn a_ban_of_an_address_never_covers_a_loopback_address() {
        let key = |seed: u8| parties_identity::SigningKey::from_seed(&[seed; 32]).public_key();
        let range = |text: &str, prefix| {
            IpRange::new(text.parse().expect("address"), prefix).expect("range")
        };
        let ban = Ban {
            id: BanId(1),
            user: None,
            display_name: String::new(),
            keys: vec![key(7)],
            address_range: Some(range("127.0.0.0", 16)),
            member_address: Some(range("::1", 128)),
            reason: String::new(),
            actor: None,
            created_at: Timestamp(0),
            expires_at: None,
        };
        let address = |text: &str| text.parse::<IpAddr>().expect("address");
        for loopback in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(!ban.covers_address(address(loopback)), "{loopback}");
            assert!(!ban.covers(&key(1), address(loopback)), "{loopback}");
            // The ban of a key holds wherever the key comes from.
            assert!(ban.covers(&key(7), address(loopback)), "{loopback}");
        }
        let outside = Ban {
            address_range: Some(range("192.0.2.0", 24)),
            ..ban
        };
        assert!(outside.covers(&key(1), address("192.0.2.9")));
        assert!(!outside.covers(&key(1), address("192.0.3.9")));
    }

    #[test]
    fn limits_that_are_not_an_object_of_numbers_are_refused() {
        assert_eq!(limits_from_json("[]", 0), None);
        assert_eq!(limits_from_json("{", 0), None);
        assert_eq!(limits_from_json(r#"{"max_video_fps":-1}"#, 0), None);
        assert_eq!(limits_from_json(r#"{"max_video_fps":4294967296}"#, 0), None);
        // A name of a later version is ignored.
        assert_eq!(
            limits_from_json(r#"{"max_something_new":1}"#, 0),
            Some(RoleLimits::NONE)
        );
    }

    #[test]
    fn an_address_range_holds_the_addresses_with_its_prefix() {
        let range = IpRange::new("192.0.2.77".parse().expect("address"), 24).expect("range");
        assert_eq!(range.to_string(), "192.0.2.0/24");
        assert!(range.contains("192.0.2.1".parse().expect("address")));
        assert!(!range.contains("192.0.3.1".parse().expect("address")));
        // A dual-stack socket reports an IPv4 peer as a mapped address.
        assert!(range.contains("::ffff:192.0.2.200".parse().expect("address")));
        assert!(!range.contains("2001:db8::1".parse().expect("address")));

        let v6 = IpRange::new("2001:db8:1:2:3:4:5:6".parse().expect("address"), 64).expect("range");
        assert_eq!(v6.to_string(), "2001:db8:1:2::/64");
        assert!(v6.contains("2001:db8:1:2:ffff::1".parse().expect("address")));
        assert!(!v6.contains("2001:db8:1:3::1".parse().expect("address")));

        let all = IpRange::new("10.1.2.3".parse().expect("address"), 0).expect("range");
        assert!(all.contains("203.0.113.9".parse().expect("address")));
        assert!(IpRange::new("10.0.0.1".parse().expect("address"), 33).is_err());
        assert!(IpRange::new("::1".parse().expect("address"), 129).is_err());

        let one = IpRange::single("::ffff:198.51.100.4".parse().expect("address"));
        assert_eq!(one.to_string(), "198.51.100.4/32");
        assert_eq!(
            IpRange::of_member("198.51.100.4".parse().expect("address")),
            one
        );
        let wire = range.to_wire();
        assert_eq!(
            (wire.address.as_ref(), wire.prefix_len),
            (&[192, 0, 2, 0][..], 24)
        );
        assert_eq!(
            IpRange::from_bytes(&wire.address, wire.prefix_len),
            Some(range)
        );
        assert_eq!(IpRange::from_bytes(&[1, 2, 3], 8), None);
        assert_eq!(IpRange::from_bytes(&[1, 2, 3, 4], 33), None);
    }

    #[test]
    fn a_join_code_is_active_until_it_is_spent_expired_or_revoked() {
        let mut code = JoinCodeRecord {
            id: JoinCodeId(1),
            code_hash: [0; 32],
            label: String::new(),
            creator: UserId(1),
            max_uses: 2,
            expires_at: Timestamp(100),
            revoked_at: None,
            roles: Vec::new(),
            redeemed_by: vec![UserId(5)],
        };
        assert_eq!(code.status(Timestamp(99)), JoinCodeStatus::Active);
        assert_eq!(code.status(Timestamp(100)), JoinCodeStatus::Expired);
        code.redeemed_by.push(UserId(6));
        assert_eq!(code.status(Timestamp(99)), JoinCodeStatus::Spent);
        assert_eq!(code.status(Timestamp(100)), JoinCodeStatus::Spent);
        code.revoked_at = Some(Timestamp(50));
        assert_eq!(code.status(Timestamp(10)), JoinCodeStatus::Revoked);
    }

    #[test]
    fn a_ban_until_an_instant_has_ended_at_that_instant() {
        let mut ban = Ban {
            id: BanId(1),
            user: Some(UserId(1)),
            display_name: "Gone".to_owned(),
            keys: Vec::new(),
            address_range: None,
            member_address: Some(IpRange::of_member(
                "2001:db8:1:2:3:4:5:6".parse().expect("address"),
            )),
            reason: String::new(),
            actor: None,
            created_at: Timestamp(0),
            expires_at: Some(Timestamp(100)),
        };
        // The address of a member is banned as its /64.
        assert_eq!(
            ban.member_address.map(|range| range.to_string()),
            Some("2001:db8:1:2::/64".to_owned())
        );
        assert!(ban.to_wire().with_address);
        assert_eq!(ban.to_wire().address_range, None);
        assert!(ban.is_active(Timestamp(99)));
        assert!(!ban.is_active(Timestamp(100)));
        ban.expires_at = None;
        assert!(ban.is_active(Timestamp(u64::MAX)));
    }
}

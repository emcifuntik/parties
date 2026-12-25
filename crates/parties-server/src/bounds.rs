//! Every bound of the world that the wire schema does not already name
//! (`docs/architecture/02-target-architecture.md` section 2, principle 7).
//!
//! The bounds of the protocol are in `parties_proto::limits`: the lengths of
//! texts, the sizes of pages, how many attachments a message has, how many
//! uploads a member may have under way. The ones here bound what the server
//! holds in memory and in its database beyond that: how many roles,
//! channels, overwrites, keys, codes and bans there can be, and how long the
//! server remembers what has ended. A request that would exceed one is
//! refused with the status `LIMIT_EXCEEDED` or `INVALID`; nothing here is
//! enforced by letting a collection grow and trimming it later, except for
//! [`MAX_FORMER_MEMBERS`].

/// How many roles a server can have, `@everyone` included. All roles travel
/// in every state snapshot.
pub const MAX_ROLES: usize = 250;

/// How many channels and categories a server can have.
pub const MAX_CHANNELS: usize = 500;

/// How many overwrites one channel can carry.
pub const MAX_OVERWRITES_PER_CHANNEL: usize = 128;

/// How many members a server holds in memory at most. The runtime setting
/// `max_members` can only lower it.
pub const MAX_MEMBERS: usize = 100_000;

/// How many keys one account can hold
/// (`docs/architecture/13-profiles-access-and-hardware-keys.md` section 6.4).
pub const MAX_KEYS_PER_ACCOUNT: usize = 8;

/// How many sessions can be connected at once when the host sets no ceiling
/// (`docs/architecture/06-server-design.md` section 8, `[ceilings]`).
pub const DEFAULT_SESSION_CEILING: u32 = 2000;

/// How many sessions one member may have at once on a new server.
pub const DEFAULT_MAX_SESSIONS_PER_MEMBER: u32 = 5;

/// How many tracks one session can publish: a voice track, an auxiliary
/// audio track, and video tracks with their audio.
pub const MAX_TRACKS_PER_SESSION: usize = 8;

/// How many video tracks one session can be subscribed to. A client grants
/// the server 64 unidirectional streams; this leaves each track a few.
pub const MAX_SUBSCRIPTIONS_PER_SESSION: usize = 16;

/// How many video codecs a participant can list as decodable.
pub const MAX_DECODE_CODECS: usize = 8;

/// The largest colour of a role: `0xRRGGBB`.
pub const MAX_COLOR: u32 = 0x00FF_FFFF;

/// The longest slow mode of a channel, in seconds: six hours.
pub const MAX_SLOW_MODE_SECONDS: u32 = 6 * 60 * 60;

/// The longest new-member period, in milliseconds: thirty days.
pub const MAX_NEW_MEMBER_PERIOD_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// How many join codes a server keeps, whatever their state.
pub const MAX_JOIN_CODES: usize = 10_000;

/// How many roles one join code can grant.
pub const MAX_JOIN_CODE_ROLES: usize = 16;

/// The longest lifetime a server can allow for a join code, in seconds: one
/// year.
pub const MAX_JOIN_CODE_LIFETIME_SECONDS: u32 = 365 * 24 * 60 * 60;

/// The shortest value of the setting "longest lifetime of a join code", in
/// seconds: one minute.
pub const MIN_JOIN_CODE_LIFETIME_SECONDS: u32 = 60;

/// The longest lifetime of a join code on a new server, in seconds: thirty
/// days.
pub const DEFAULT_MAX_JOIN_CODE_LIFETIME_SECONDS: u32 = 30 * 24 * 60 * 60;

/// How many unused join codes one member may hold on a new server.
pub const DEFAULT_MAX_UNUSED_JOIN_CODES_PER_MEMBER: u32 = 10;

/// How long a join code is kept after it expired, in milliseconds, so that
/// its creator still sees how it ended: thirty days.
pub const JOIN_CODE_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;

/// How many bans a server keeps.
pub const MAX_BANS: usize = 10_000;

/// How many names of former members a server keeps. Leaving and being
/// removed are never refused, so beyond it the name of whoever has been
/// gone the longest is dropped: what they wrote stays without a name.
pub const MAX_FORMER_MEMBERS: usize = 100_000;

/// How many sessions above the cap on sessions the owner and a local
/// session may take: one seat is kept for whoever has to be able to get in
/// when the server is full (`docs/architecture/07-server-management.md`
/// section 7).
pub const RESERVED_SESSIONS: usize = 1;

/// How long a member stays "online" in the directory after their last
/// session ended, in milliseconds. A connection that drops and comes back
/// within this time causes no presence event
/// (`docs/architecture/13-profiles-access-and-hardware-keys.md` section 2).
pub const PRESENCE_OFFLINE_GRACE_MS: u64 = 5000;

/// How many speakers are forwarded at once in a large voice channel on a new
/// server (`docs/architecture/06-server-design.md` section 1).
pub const DEFAULT_SPEAKER_LIMIT: u32 = 8;

/// How many tokens a search can ask for, as the index counts them: words,
/// and the parts of a word such as `a-b`. A repeated word counts once. Each
/// token is one more list of the index to walk, and nobody types more words
/// than this into a search field.
pub const MAX_SEARCH_TOKENS: usize = 16;

/// How long a write waits for the lock of the database file when another
/// process holds it, in milliseconds. The world is the only writer of its
/// database, so only a tool run next to the server can be in the way; the
/// world waits this long for it and then fails the request, instead of
/// standing still for every session.
pub const STORAGE_BUSY_TIMEOUT_MS: u64 = 250;

/// The longest retention a setting can ask for, in days: ten years. Above
/// it a setting means "keep", which is what 0 says.
pub const MAX_RETENTION_DAYS: u32 = 3650;

/// How often the retention settings are carried out, in milliseconds: once
/// an hour. A retention counts in days, so nothing is kept noticeably
/// longer than asked.
pub const RETENTION_INTERVAL_MS: u64 = 60 * 60 * 1000;

/// How many rows one retention step removes at most. A server that turns a
/// retention on with years of history works it off over several steps
/// instead of holding the database for one long transaction.
pub const RETENTION_BATCH: usize = 5000;

/// How long after a retention step that reached its bound the next one
/// follows, in milliseconds.
pub const RETENTION_CATCH_UP_MS: u64 = 1000;

/// One day, in milliseconds.
pub const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// One mebibyte, in bytes: the unit of the upload limits and of the file
/// storage quota.
pub const MIB: u64 = 1024 * 1024;

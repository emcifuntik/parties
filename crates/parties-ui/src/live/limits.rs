//! Every bound of the live core, as a named constant.
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`EFFECT_QUEUE_CAPACITY`] | The command that would add one more effect shows the notice "Too much is going on" and its effects are dropped |
//! | [`MAX_EFFECTS_IN_FLIGHT`] | The next effect waits in the queue until one finishes |
//! | [`MAX_DEFERRED_COMMANDS`] | A command sent from inside another command's turn beyond this is dropped |
//! | [`TOAST_LIFETIME`] | The notice leaves |
//! | [`MEMBER_PAGE`], [`CODE_PAGE`], [`BAN_PAGE`], [`AUDIT_PAGE`] | One bulk request asks for no more rows than this |
//! | [`MAX_PAGE_ROWS`] | A list of the party settings keeps its newest rows up to this; "load more" stops adding |
//! | [`ROOM_PREVIEW_AVATARS`] | A room on Home shows this many people and counts the rest |
//! | [`STOP_POLL`] | How often a stopping core looks again; not a bound of anything that grows |
//! | [`MAX_SHOWN_PICTURES`] | Members beyond this many different pictures are drawn with their initials |
//! | [`PICTURE_ASK_INTERVAL`] | A picture the engine does not have yet is not asked for again sooner |
//! | [`TYPING_NOTICE_INTERVAL`] | The engine is told that the user types at most this often |
//! | [`MAX_PICTURE_FILE_BYTES`], [`MAX_PICTURE_FILE_SIDE`], [`MAX_DECODE_BYTES`] | A file beyond these is refused as the user's picture before it is read or decoded |

use core::time::Duration;

/// How many effects wait between the window and the driver.
pub const EFFECT_QUEUE_CAPACITY: usize = 64;

/// How many effects run at once: requests that wait for an answer, connects,
/// writes to the client database.
pub const MAX_EFFECTS_IN_FLIGHT: usize = 16;

/// How many commands a turn keeps for after itself when a command arrives
/// while it is still applying its state.
pub const MAX_DEFERRED_COMMANDS: usize = 32;

/// How long a short notice stays.
pub const TOAST_LIFETIME: Duration = Duration::from_secs(6);

/// How many members one page of the Members page asks for.
pub const MEMBER_PAGE: u32 = 100;

/// How many join codes one page asks for.
pub const CODE_PAGE: u32 = 100;

/// How many bans one page asks for.
pub const BAN_PAGE: u32 = 100;

/// How many audit entries one page asks for.
pub const AUDIT_PAGE: u32 = 50;

/// How many rows a list of the party settings keeps in memory.
pub const MAX_PAGE_ROWS: usize = 4096;

/// How many pictures of people a party row on Home previews per room.
pub const ROOM_PREVIEW_AVATARS: usize = 3;

/// The port a party is reached at when the user types a host without one:
/// the port a server listens on unless its host says otherwise.
pub const DEFAULT_PORT: u16 = 7800;

/// How often a stopping core looks whether the effects still queued have
/// started.
pub const STOP_POLL: Duration = Duration::from_millis(5);

/// How many different profile pictures the window holds: as many as the
/// engine caches. A picture is at most 128 KiB.
pub const MAX_SHOWN_PICTURES: usize = 1024;

/// How long the driver waits before it asks the engine again for a picture
/// that was not there. The engine says when one arrives; this is for the
/// one it could not fetch.
pub const PICTURE_ASK_INTERVAL: Duration = Duration::from_secs(5);

/// How often the engine is told that the user types. The engine tells the
/// party less often still.
pub const TYPING_NOTICE_INTERVAL: Duration = Duration::from_secs(3);

/// The longest file that is read as the user's picture.
pub const MAX_PICTURE_FILE_BYTES: u64 = 32 * 1024 * 1024;

/// The most pixels a side of that picture may have.
pub const MAX_PICTURE_FILE_SIDE: u32 = 8192;

/// The most memory decoding that picture may take: one picture of the
/// largest size, with room for the decoder's own buffers.
pub const MAX_DECODE_BYTES: u64 = 384 * 1024 * 1024;

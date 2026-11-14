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

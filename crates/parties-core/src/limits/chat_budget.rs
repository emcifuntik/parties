//! The bounds of what waits for the server's budget of chat requests
//! (`docs/architecture/03-protocol-v2.md`, "Rate classes"): messages and
//! the announcements of uploads count against the same one.

use core::time::Duration;

use parties_proto::limits::RATE_CHAT_SEND;

/// The shortest wait before a message is sent or uploads are announced
/// again after the server refused one for its rate. Two uploads are
/// announced at once ([`MAX_ACTIVE_UPLOADS`](super::MAX_ACTIVE_UPLOADS)), so
/// a server that never takes one refuses 40 in ten seconds, and one that
/// keeps to the protocol closes the connection at 50.
pub const CHAT_BUDGET_RETRY_MIN: Duration = Duration::from_millis(500);

/// The longest wait before uploads are announced again, whatever the server
/// named: twice the time in which the whole budget comes back.
pub const UPLOAD_ANNOUNCE_RETRY_MAX: Duration = Duration::from_secs(10);

/// The longest wait a message sits out: the time in which one request of
/// the budget comes back, which is what a server whose budget is empty
/// names. The slow mode of a channel is refused with the same status, and
/// only the time tells the two apart: a message that is to wait longer
/// fails, and its writer is told how long.
pub const MESSAGE_BUDGET_WAIT_MAX: Duration = RATE_CHAT_SEND.interval();

/// How often the server may refuse a message for its rate until the message
/// fails, and with it the ones that wait behind it in its channel. With
/// [`MESSAGE_BUDGET_WAIT_MAX`] that is nine seconds of waiting. The channels
/// of a session wait one after the other, the uploads behind all of them.
pub const MAX_MESSAGE_REFUSALS: u8 = 10;

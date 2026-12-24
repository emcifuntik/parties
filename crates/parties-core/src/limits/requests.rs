//! The bounds of the requests of a session.
//!
//! | Bound | What happens when it is reached |
//! |---|---|
//! | [`MAX_IN_FLIGHT_REQUESTS`] | The request fails at once with [`RequestError::Busy`](crate::RequestError::Busy) |
//! | [`VOICE_REQUEST_RESERVE`] | So many more for the user's mute, deafen and voice room; beyond that they fail with `Busy` too |
//! | [`MAX_REQUEST_OUTBOX_BYTES`] | The same: a server that does not read gets no more requests queued |
//! | [`MAX_BULK_STREAMS`] | The bulk request waits, with at most [`MAX_QUEUED_BULK_REQUESTS`] others; beyond that it fails with `Busy` |
//! | [`REQUEST_TIMEOUT`], [`BULK_TIMEOUT`] | The request fails with [`RequestError::TimedOut`](crate::RequestError::TimedOut); a late answer is ignored. A request somebody waits for that the server refuses for its rate all that time fails with `RateLimited`; one of the session itself goes on waiting |
//! | [`MAX_UNANSWERED_PER_CLASS`] | A further request of that rate class waits for an answer to one of them |
//! | [`RATE_RETRY_MIN`], [`RATE_RETRY_MAX`], [`RATE_RETRY_UNSAID`] | A request the server refused for its rate is made again after the time it named, within these bounds, or after the last one when it named none. A request that is refused again and again doubles the wait up to the longest |
//! | [`MESSAGE_RATE_WAIT_MAX`], [`MAX_MESSAGE_REFUSALS`] | A message the server refuses for its rate with a longer wait, to a member whom the slow mode of the channel binds, or this often to anybody, fails with [`ChatError::SlowMode`](crate::ChatError::SlowMode), and with it the ones behind it in its channel |
//! | [`PUBLISH_RETRY_MIN`], [`PUBLISH_RETRY_MAX`] | A microphone's track the server refused, for another reason than that the member may not speak, is asked for again after the first, then after twice as long each time up to the second, while the session is in the room |
//! | [`MAX_LEAVE_ATTEMPTS`], [`LEAVE_RETRY_MIN`] | A server that does not answer or refuses to let the user out of a voice room is asked again after the second, then after twice as long each time, and so many times in all. Nothing is sent to the room meanwhile or afterwards, and the session does not come back to it |
//! | [`UNHEARD_AFTER`] | A session in a voice room without its microphone's track says that nobody hears the user ([`VoiceIntent::unheard`](crate::VoiceIntent::unheard)) |

use core::time::Duration;

use parties_proto::limits::{MAX_BULK_STREAMS as WIRE_BULK_STREAMS, MAX_CONTROL_FRAME_LEN};

/// How many requests of a session may be asked for and not answered: sent,
/// or waiting to be.
pub const MAX_IN_FLIGHT_REQUESTS: usize = 64;

/// How many requests of the user about their own voice may be asked for
/// beyond [`MAX_IN_FLIGHT_REQUESTS`]: a mute never fails because of
/// everything else that waits.
pub const VOICE_REQUEST_RESERVE: usize = 16;

/// How many bytes of requests may be encoded and not yet taken by the
/// transport: four of the longest control frames.
pub const MAX_REQUEST_OUTBOX_BYTES: usize = 4 * MAX_CONTROL_FRAME_LEN;

/// How many bulk streams a session has open at once: the limit of the
/// protocol (`docs/architecture/03-protocol-v2.md` section 7).
pub const MAX_BULK_STREAMS: usize = WIRE_BULK_STREAMS as usize;

/// How many bulk requests wait for a free stream, or for the server's
/// rate.
pub const MAX_QUEUED_BULK_REQUESTS: usize = 16;

/// How many requests of one rate class are sent and not answered at once:
/// as many as a server reads of one session before it has answered. It is
/// also the most refusals one burst can meet, of the fifty within ten
/// seconds a server closes a connection for.
pub const MAX_UNANSWERED_PER_CLASS: usize = 8;

/// How long a request waits for its response.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// How long a bulk request may take from opening its stream to the end of
/// the result.
pub const BULK_TIMEOUT: Duration = Duration::from_secs(60);

/// The shortest wait after a refusal for the rate, whatever the server
/// named.
pub const RATE_RETRY_MIN: Duration = Duration::from_millis(100);

/// The longest wait after a refusal for the rate, whatever the server
/// named and however often it refused.
pub const RATE_RETRY_MAX: Duration = Duration::from_secs(10);

/// The wait after a refusal for the rate that names none.
pub const RATE_RETRY_UNSAID: Duration = Duration::from_secs(1);

/// The longest wait that is taken for the rate where slow mode binds the
/// member too. The server says the same for both and nothing in its answer
/// tells them apart but the time: an empty budget of the chat names what one
/// request takes to come back, which is half a second now and was one in
/// 2.0.0-beta.2.
pub const MESSAGE_RATE_WAIT_MAX: Duration = Duration::from_secs(1);

/// How often the server may refuse a message for its rate until the message
/// fails, so that nobody waits for good for a server that never takes it.
/// The wait doubles from the second refusal on: with a first one of
/// [`MESSAGE_RATE_WAIT_MAX`] that is fifteen seconds.
pub const MAX_MESSAGE_REFUSALS: u8 = 5;

/// The first wait before the microphone's track is asked for again.
pub const PUBLISH_RETRY_MIN: Duration = Duration::from_millis(500);

/// The longest wait before the microphone's track is asked for again.
pub const PUBLISH_RETRY_MAX: Duration = Duration::from_secs(10);

/// How often a server is told that the user left a voice room before the
/// session takes it that it will not say so too.
pub const MAX_LEAVE_ATTEMPTS: u32 = 5;

/// The first wait before a server is told again that the user left.
pub const LEAVE_RETRY_MIN: Duration = Duration::from_millis(500);

/// How long a session may be in a voice room without its microphone's
/// track before the user is told that nobody hears them. A join and its
/// track take two round trips.
pub const UNHEARD_AFTER: Duration = Duration::from_secs(2);

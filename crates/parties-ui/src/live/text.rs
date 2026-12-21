//! Words: the one place where an error of the engine becomes a sentence the
//! window shows, and where instants and spans become text.
//!
//! Text of a server (its `message` of a status, a reason, a name) is never
//! part of a sentence made here: a status message is for logs and
//! developers, and what a server calls itself is shown as a name by the
//! projection, never read.
//!
//! Dates are in the user's time zone once the shell has given it
//! ([`set_local_offset`]), and in UTC until then.

use core::time::Duration;
use std::sync::{Arc, PoisonError, RwLock};

use parties_core::video::{
    Backend, Codec, LimitKind, ProbedEncoder, SourceError, StreamAudioError,
};
use parties_core::{
    ChatError, ConnectError, DisconnectReason, LeaveCause, MusicEnd, PictureError, RemovalKind,
    RequestError, ShareEnd, ShareKind as VideoKind, SoundProblem, TransferError, VideoError,
};
use parties_identity::{Fingerprint, PhraseError};
use parties_proto::codes::CloseCode;
use parties_proto::text::TextError;
use parties_store::StoreError;
use parties_transport::Refusal;

use crate::model::permission_copy::copy_of;
use crate::model::{KeyKind, KeyStorage, KeyTask};

/// Milliseconds in a second, a minute, an hour and a day.
const SECOND: i64 = 1000;
const MINUTE: i64 = 60 * SECOND;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// The sentence for a request that did not succeed: what a toast shows.
pub fn request_error_text(error: &RequestError) -> String {
    match error {
        RequestError::PermissionDenied { missing, rule, .. } => {
            let named = missing
                .iter()
                .find_map(|flag| copy_of(flag).map(|copy| copy.label));
            match (named, rule) {
                (Some(label), _) => format!("You need the permission \"{label}\" for that."),
                (None, Some(_)) => "Your roles do not rank high enough for that.".to_owned(),
                (None, None) => "You are not allowed to do that.".to_owned(),
            }
        }
        RequestError::NotFound { .. } => "It is not there any more.".to_owned(),
        RequestError::RateLimited { retry_after, .. } => {
            format!("Too many requests. Try again {}.", in_span(*retry_after))
        }
        RequestError::Invalid { .. } => "The party did not accept that value.".to_owned(),
        RequestError::Conflict { .. } => {
            "It was changed in the meantime. Look again and retry.".to_owned()
        }
        RequestError::LimitExceeded { .. } => "A limit of the party would be exceeded.".to_owned(),
        RequestError::FailedPrecondition { .. } => "That is not possible right now.".to_owned(),
        RequestError::Unsupported => "This party cannot do that yet.".to_owned(),
        RequestError::Internal { .. } => "The party had a problem. Nothing was changed.".to_owned(),
        RequestError::UnknownStatus { .. } | RequestError::MalformedResponse => {
            "The party answered with something this version cannot read.".to_owned()
        }
        RequestError::NotConnected | RequestError::NoSuchSession => {
            "You are not connected to the party.".to_owned()
        }
        RequestError::Disconnected => {
            "The connection was lost before the party answered.".to_owned()
        }
        RequestError::TimedOut => "The party did not answer in time.".to_owned(),
        RequestError::Busy => "Too many requests are waiting. Try again in a moment.".to_owned(),
        RequestError::TooLarge => "That is too long to send.".to_owned(),
        RequestError::BadRequest => "That asks for more than one request may.".to_owned(),
        RequestError::Aborted { .. } => "The party stopped answering the request.".to_owned(),
    }
}

/// What the window says when a party refuses to make a join code because
/// its host configured no public address: a join code holds the address,
/// so a party that was not told its own makes none.
pub const NO_JOIN_CODES: &str = "This party cannot make join codes yet: its host has not set the public address that a join code holds (`address` under `[public]` in server.toml).";

/// "Could not create the channel. You are not allowed to do that."
pub fn refused(doing: &str, error: &RequestError) -> String {
    format!("Could not {doing}. {}", request_error_text(error))
}

/// The sentence for a sign-in a server refused.
pub fn refusal_text(refusal: Refusal) -> String {
    match refusal {
        Refusal::BadSignature => "The party did not accept your key.".to_owned(),
        Refusal::JoinRequired => "This party needs a join code.".to_owned(),
        Refusal::PendingApproval => {
            "A moderator of the party has to let you in. Try again later.".to_owned()
        }
        Refusal::Banned { expires_at_ms: 0 } => "You are banned from this party.".to_owned(),
        Refusal::Banned { expires_at_ms } => format!(
            "You are banned from this party until {}.",
            date(i64::try_from(expires_at_ms).unwrap_or(i64::MAX))
        ),
        Refusal::ServerFull => "The party is full.".to_owned(),
        Refusal::SessionLimit => {
            "You are connected to this party from too many devices.".to_owned()
        }
        Refusal::IdentityLevelTooLow => {
            "This party asks for a stronger identity than yours.".to_owned()
        }
        Refusal::UnsupportedVersion => {
            "This party runs a version this client cannot talk to.".to_owned()
        }
        Refusal::Unknown(_) => "The party refused the sign-in.".to_owned(),
    }
}

/// The sentence for a connect that failed: what the join dialog or a toast
/// shows. A changed key is not a sentence: it has its own dialog.
pub fn connect_error_text(error: &ConnectError) -> String {
    match error {
        ConnectError::UnknownParty => "This party is not in your list any more.".to_owned(),
        ConnectError::NoIdentity => "You have no identity to sign in with yet.".to_owned(),
        // The hardware key gives the key to one run of the client.
        ConnectError::Identity(StoreError::KeyLocked) => {
            "Your hardware key has not been asked since Parties started. Restart Parties and unlock it.".to_owned()
        }
        ConnectError::Identity(_) => {
            "Your key could not be read from this device's keystore.".to_owned()
        }
        ConnectError::Store(_) => "The list of your parties could not be written.".to_owned(),
        ConnectError::Address => "The address in this join code does not lead anywhere.".to_owned(),
        ConnectError::Endpoint(_) => "This device could not open a connection.".to_owned(),
        ConnectError::Unreachable(_) => "Nothing answers at the address of this party.".to_owned(),
        ConnectError::KeyChanged(_) => {
            "The party presented another key than the one you trust.".to_owned()
        }
        ConnectError::LinkContradictsPin { .. } => {
            "This join code names another key than the one you trust for the party at this address."
                .to_owned()
        }
        ConnectError::Refused { refusal, .. } => refusal_text(*refusal),
        ConnectError::Handshake(_) => "The party did not complete the sign-in.".to_owned(),
        ConnectError::PasswordParameters(_) | ConnectError::Password(_) => {
            "The party's password check could not be done.".to_owned()
        }
        ConnectError::TooManySessions => {
            "You are connected to as many parties as this client holds at once.".to_owned()
        }
        ConnectError::AlreadyConnected(_) => "You are already connected to this party.".to_owned(),
        ConnectError::ShuttingDown => "The client is closing.".to_owned(),
    }
}

/// The sentence for a session that will not come back by itself.
pub fn disconnect_text(party: &str, reason: &DisconnectReason) -> String {
    match reason {
        DisconnectReason::Local => format!("Disconnected from {party}."),
        DisconnectReason::Removed(removal) => {
            let said = match removal.kind {
                RemovalKind::Kicked => format!("You were removed from {party}."),
                RemovalKind::Banned if removal.ban_expires_at_ms == 0 => {
                    format!("You were banned from {party}.")
                }
                RemovalKind::Banned => format!(
                    "You were banned from {party} until {}.",
                    date(i64::try_from(removal.ban_expires_at_ms).unwrap_or(i64::MAX))
                ),
                RemovalKind::Left => return format!("You left {party}."),
                RemovalKind::Other => format!("{party} ended your membership."),
            };
            // The moderator's reason; the server checked that it is one
            // line of plain text.
            let reason = removal.reason.trim();
            if reason.is_empty() {
                said
            } else {
                format!("{said} Reason: {reason}")
            }
        }
        DisconnectReason::Closed(code) => match code {
            CloseCode::Kicked => format!("You were removed from {party}."),
            CloseCode::Banned => format!("You were banned from {party}."),
            CloseCode::SessionReplaced => {
                format!("{party} was opened on another device with this session.")
            }
            CloseCode::ServerShutdown => format!("{party} shut down."),
            _ => format!("{party} closed the connection."),
        },
        DisconnectReason::UnknownClose(_) => format!("{party} closed the connection."),
        DisconnectReason::Refused(refusal) => {
            format!("Could not get back to {party}. {}", refusal_text(*refusal))
        }
        DisconnectReason::KeyChanged { .. } => {
            format!("{party} presented another key than the one you trust.")
        }
        DisconnectReason::ServerFault | DisconnectReason::Incompatible => {
            format!("{party} speaks a protocol this client cannot follow.")
        }
        DisconnectReason::Flapping => {
            format!("The connection to {party} keeps dropping. Try again later.")
        }
        DisconnectReason::Identity => {
            "Your key could not be read from this device's keystore.".to_owned()
        }
        DisconnectReason::Internal => format!("The connection to {party} failed."),
    }
}

/// The sentence for a recovery phrase that is not one.
pub fn phrase_error_text(error: PhraseError) -> String {
    match error {
        PhraseError::WordCount { .. } => "A recovery phrase has 12 words.".to_owned(),
        PhraseError::UnknownWord { position } => {
            format!("Word {position} is not a word of a recovery phrase. Check its spelling.")
        }
        PhraseError::Checksum | PhraseError::EntropyLength { .. } => {
            "These words do not make a key. Check their order and spelling.".to_owned()
        }
    }
}

/// The notice for a request to a passkey or a hardware key that the user
/// ended in the dialog of the system: what was not done for it.
pub const fn key_cancelled(task: KeyTask) -> &'static str {
    match task {
        KeyTask::Create => "Cancelled. No identity was made.",
        KeyTask::Restore => "Cancelled. Nothing was restored.",
        KeyTask::Unlock => "Cancelled. Your key is still locked.",
        KeyTask::Add => "Cancelled. No key was added.",
        KeyTask::Reveal => "Cancelled. The recovery phrase was not shown.",
    }
}

/// The label a key is stored under until the user gives it another.
pub const fn key_label(kind: KeyKind) -> &'static str {
    match kind {
        KeyKind::Passkey => "Passkey",
        KeyKind::HardwareKey => "Hardware key",
    }
}

/// The sentence for a recovery phrase that cannot be shown.
pub const fn no_phrase_text(storage: KeyStorage) -> &'static str {
    match storage {
        KeyStorage::Device | KeyStorage::Passkey => {
            "There is no recovery phrase on this device for your key."
        }
        KeyStorage::HardwareKey => {
            "A key on a hardware key has no recovery phrase. Add a second key as a spare."
        }
    }
}

/// The sentence for a key of the identity that cannot be removed.
pub fn remove_key_error_text(error: &StoreError) -> String {
    match error {
        StoreError::LastKey => {
            "This is your only key: it cannot be removed. \"Use another identity\" removes the identity."
                .to_owned()
        }
        StoreError::PrimaryKey => {
            "This is the key you sign in with on this device: it cannot be removed here."
                .to_owned()
        }
        StoreError::UnknownKey => "This key is not one of your keys any more.".to_owned(),
        other => store_error_text(other),
    }
}

/// The sentence for a write to the client database that failed.
pub fn store_error_text(error: &StoreError) -> String {
    match error {
        StoreError::Text { .. } => "That text cannot be kept: it is empty, too long or has a character that is not allowed.".to_owned(),
        StoreError::Keystore(_) => "This device's keystore refused.".to_owned(),
        StoreError::KeyExists => "This key is already your identity on this device.".to_owned(),
        _ => "It could not be saved on this device.".to_owned(),
    }
}

/// The sentence for a text the protocol does not take, such as a message.
pub fn text_error_text(error: &TextError) -> String {
    match error {
        TextError::Empty => "There is nothing to send.".to_owned(),
        TextError::TooLong { chars, max } => {
            format!("That is {chars} characters; this party takes {max} at most.")
        }
        TextError::Forbidden { .. } => "It has a character that is not allowed.".to_owned(),
        TextError::NotAnEmoji => "That is not an emoji.".to_owned(),
        TextError::NotAMediaType => "The kind of the file is not one a party knows.".to_owned(),
    }
}

/// The sentence for a call of the chat that did not succeed, and for a
/// message that was not delivered. A wait says how long.
pub fn chat_error_text(error: &ChatError) -> String {
    match error {
        ChatError::Text(error) => text_error_text(error),
        ChatError::TooManyAttachments => "A message takes ten files at most.".to_owned(),
        ChatError::TooManyMentions => {
            "A message mentions fifty members and roles at most.".to_owned()
        }
        ChatError::NoSuchChannel => "This channel has no chat.".to_owned(),
        ChatError::NotOpen => "The chat is not open any more.".to_owned(),
        ChatError::NoSuchMessage => "The message is not there any more.".to_owned(),
        ChatError::NoSuchUpload => "One of its files is not there any more.".to_owned(),
        ChatError::Upload(error) => {
            format!(
                "One of its files was not uploaded. {}",
                transfer_error_text(error)
            )
        }
        ChatError::SlowMode { retry_after } => format!(
            "This channel is in slow mode. You can write again {}.",
            in_span(*retry_after)
        ),
        ChatError::TooManyUnsent => {
            "Too many of your messages here were not delivered. Send them again or delete them \
             first."
                .to_owned()
        }
        ChatError::Busy => "The chat is still loading. Try again in a moment.".to_owned(),
        ChatError::Request(error) => request_error_text(error),
    }
}

/// Why a message of the user was not delivered, for the line under it and
/// for the notice: what the party said, in the words of who wrote the
/// message. `slow_mode` says that the channel has a slow mode, and
/// `timed_out` that the user is in a timeout: a wait in a channel without
/// a slow mode is the party's limit on how fast one member writes, and a
/// missing permission during a timeout is the timeout.
pub fn not_sent_text(error: &ChatError, slow_mode: bool, timed_out: bool) -> String {
    match error {
        ChatError::SlowMode { retry_after } if !slow_mode => format!(
            "You are writing too fast. You can write again {}.",
            in_span(*retry_after)
        ),
        ChatError::Request(RequestError::PermissionDenied { .. }) if timed_out => {
            "You are in a timeout and cannot write until it ends.".to_owned()
        }
        // A refusal that names neither a permission nor a rule of rank
        // says at least what was refused; one that names a permission is
        // said with its name.
        ChatError::Request(RequestError::PermissionDenied { missing, rule, .. })
            if rule.is_none() && !missing.iter().any(|flag| copy_of(flag).is_some()) =>
        {
            "You are not allowed to write in this channel.".to_owned()
        }
        ChatError::Request(RequestError::TooLarge)
        | ChatError::Request(RequestError::Invalid { .. }) => {
            "The message is too long, or holds something the party does not accept.".to_owned()
        }
        error => chat_error_text(error),
    }
}

/// "Could not load older messages. The party did not answer in time."
pub fn chat_refused(doing: &str, error: &ChatError) -> String {
    format!("Could not {doing}. {}", chat_error_text(error))
}

/// The sentence for a file that did not get to the party, or from it.
pub fn transfer_error_text(error: &TransferError) -> String {
    match error {
        TransferError::NotOpen => "The chat is not open any more.".to_owned(),
        TransferError::NoSuchTransfer => "It is not there any more.".to_owned(),
        TransferError::TooMany => "Too many files are on their way already.".to_owned(),
        TransferError::Name(_) => "The name of the file cannot be used.".to_owned(),
        TransferError::MediaType(_) => "The kind of the file is not one a party knows.".to_owned(),
        TransferError::TooLarge { size: has, max } => format!(
            "The file has {}; you may upload {} at most here.",
            size(*has),
            size(*max)
        ),
        TransferError::Io(_) => "The file could not be read or written on this device.".to_owned(),
        TransferError::SourceChanged => "The file changed while it was uploaded.".to_owned(),
        TransferError::PathInUse => {
            "Another file is being saved to that place right now.".to_owned()
        }
        TransferError::BadAttachment => "This file cannot be downloaded.".to_owned(),
        TransferError::HashMismatch | TransferError::Overrun | TransferError::Malformed => {
            "What the party sent is not the file. Nothing was kept.".to_owned()
        }
        TransferError::Truncated | TransferError::Reset { .. } => {
            "The party ended the transfer before the file was whole.".to_owned()
        }
        TransferError::Refused(error) => request_error_text(error),
        TransferError::TimedOut => "Nothing moved for too long.".to_owned(),
        TransferError::Disconnected => "The connection to the party ended.".to_owned(),
    }
}

/// The sentence for a picture that cannot be the user's.
pub fn picture_error_text(error: &PictureError) -> String {
    match error {
        PictureError::Empty | PictureError::Format | PictureError::Dimensions { .. } => {
            "The picture could not be made into a profile picture.".to_owned()
        }
        PictureError::TooLarge { .. } => "The picture is too large to be kept.".to_owned(),
        PictureError::Store => "It could not be saved on this device.".to_owned(),
        PictureError::Request(error) => request_error_text(error),
        PictureError::Upload(error) => transfer_error_text(error),
    }
}

/// What a limit of the member's roles means for a share.
fn limit_text(limit: LimitKind) -> &'static str {
    match limit {
        // Said for a limit so low that nothing can be shared under it, and
        // for a picture that is higher than the limit and cannot be made
        // smaller: both are a picture that does not fit.
        LimitKind::MaxVideoHeight => "The picture does not fit the size your roles allow.",
        LimitKind::MaxVideoBitrate => "Your roles allow too low a bitrate to share anything.",
        LimitKind::MaxVideoFps => "Your roles allow no frame rate to share with.",
        LimitKind::MaxPublishedVideoTracks => "Your roles do not allow another stream.",
        LimitKind::MaxAuxAudioBitrate => "Your roles allow too low a bitrate for music.",
        _ => "A limit of your roles leaves nothing to share.",
    }
}

/// Why something could not be captured. What the system said about it (a
/// status code, the name of a call) is for a log, not for the user.
fn source_error_text(error: &SourceError) -> &'static str {
    match error {
        SourceError::Closed(_) => "What was shared is not there any more.",
        SourceError::DeviceLost => "The capture device was lost.",
        SourceError::Unavailable(_) => "It cannot be captured on this device.",
        SourceError::Platform { .. } => "The system did not start the capture.",
        // A reason a later version of the capture names.
        _ => "It could not be captured.",
    }
}

/// What the window says of a camera preview that ended by itself: the
/// camera did not open, or broke while it ran.
pub fn camera_preview_failed(error: &SourceError) -> &'static str {
    match error {
        SourceError::Closed(_) | SourceError::DeviceLost => {
            "The camera is not there any more. The preview has stopped."
        }
        _ => "The camera could not be opened. Another app may be using it.",
    }
}

/// The sentence for something about video that was not done: a share that
/// did not start, a stream that could not be watched.
pub fn video_error_text(error: &VideoError) -> String {
    match error {
        VideoError::NoSuchSession | VideoError::NotConnected => {
            "You are not connected to the party.".to_owned()
        }
        VideoError::NotInRoom => "Join a voice room first.".to_owned(),
        VideoError::Busy => "It is still starting or stopping. Try again in a moment.".to_owned(),
        VideoError::NotSharing => "It is not shared any more.".to_owned(),
        VideoError::Limit(limit) => limit_text(*limit).to_owned(),
        // The party counts the streams of a member; this is the one limit
        // it refuses a share or a subscription with.
        VideoError::Request(RequestError::LimitExceeded { .. }) => {
            "Your roles in this party do not allow one more.".to_owned()
        }
        VideoError::Request(error) => request_error_text(error),
        VideoError::Source(error) => source_error_text(error).to_owned(),
        VideoError::Pipeline(_) => "The video could not be started on this device.".to_owned(),
        VideoError::Stopped => "It ended before it had started.".to_owned(),
        VideoError::NoSuchStream => "The stream has ended.".to_owned(),
        VideoError::OwnStream => "That is your own stream.".to_owned(),
        VideoError::TooManyWatched => {
            "You watch as many streams as this client shows at once.".to_owned()
        }
        VideoError::Sound(problem) => sound_problem_text(problem).to_owned(),
    }
}

/// Why the sound of an application or of the computer could not be
/// shared. What the system said about it is for a log, not for the user.
const fn sound_problem_text(problem: &SoundProblem) -> &'static str {
    match problem {
        SoundProblem::NoCapture | SoundProblem::Capture(StreamAudioError::Unsupported) => {
            "This device cannot capture what it plays."
        }
        SoundProblem::Capture(_) => "The system did not start the capture of the sound.",
        SoundProblem::Refused => "The party did not take it.",
        SoundProblem::Encoder(_) => "The sound could not be encoded on this device.",
    }
}

/// "Could not share your screen. Join a voice room first."
pub fn video_refused(doing: &str, error: &VideoError) -> String {
    format!("Could not {doing}. {}", video_error_text(error))
}

/// A codec as the window names it.
pub const fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::Av1 => "AV1",
        Codec::H265 => "H.265",
        Codec::H264 => "H.264",
    }
}

/// An encoder as the Video and sharing page names it: what encodes, the
/// graphics card it runs on when that is known, and whether it is
/// hardware: "NVENC (GeForce RTX 5090), hardware", "OpenH264, software".
///
/// The name of a graphics card is text of the system. The maker's name at
/// its start is left out where the encoder says it already: NVENC is
/// NVIDIA's, AMF is AMD's.
pub fn encoder(backend: Backend, device: Option<&str>, hardware: bool) -> String {
    let name = match backend {
        Backend::MediaFoundation => "Media Foundation",
        other => other.name(),
    };
    let device = device
        .map(|device| {
            let maker = match backend {
                Backend::Nvenc => "NVIDIA ",
                Backend::Amf => "AMD ",
                _ => "",
            };
            device.strip_prefix(maker).unwrap_or(device).trim()
        })
        .filter(|device| !device.is_empty());
    let kind = if hardware { "hardware" } else { "software" };
    match device {
        Some(device) => format!("{name} ({device}), {kind}"),
        None => format!("{name}, {kind}"),
    }
}

/// The encoder a share would get, as the engine found it on this machine.
///
/// The codec is named with it when the user did not choose it: with
/// "Automatic" (`automatic`), which says what it picks ("AV1 with NVENC
/// (GeForce RTX 5090), hardware"), and when this machine has no encoder
/// of the codec that was chosen, where the share runs on another one
/// ("H.264 with OpenH264, software").
pub fn probed_encoder(automatic: bool, probed: &ProbedEncoder) -> String {
    let encoder = encoder(probed.backend, probed.device.as_deref(), probed.hardware());
    if automatic || probed.codec != probed.preferred {
        format!("{} with {encoder}", codec_name(probed.codec))
    } else {
        encoder
    }
}

/// What stands in place of the picture of a watched stream no decoder can
/// be made for on this machine. The engine has told the room by then, and
/// the one who shares switches to a codec this client decodes.
pub fn cannot_decode(codec: Codec) -> String {
    format!(
        "This device cannot decode {} right now. The stream will switch.",
        codec_name(codec)
    )
}

/// The notice for a stream that stayed without a decoder for longer than
/// a switch takes
/// ([`UNDECODABLE_NOTICE_AFTER`](super::limits::UNDECODABLE_NOTICE_AFTER)).
pub fn still_cannot_decode(codec: Codec) -> String {
    format!(
        "This device still cannot decode {}, and the stream has not switched yet. It shows \
         again when it does.",
        codec_name(codec)
    )
}

/// What ended of a share, as the first sentence of its notice.
const fn share_ended(kind: VideoKind) -> &'static str {
    match kind {
        VideoKind::Screen => "Your screen share ended.",
        VideoKind::Camera => "Your camera was turned off.",
    }
}

/// The sentences for a share that ended without the user stopping it:
/// what ended, and why. `None` for a share that ended with the room the
/// user left: the notice of the leave says that ([`left_room_text`]), and
/// after their own "Leave" a share that went with the room is no news.
pub fn share_ended_text(kind: VideoKind, reason: &ShareEnd) -> Option<String> {
    let what = share_ended(kind);
    let why = match reason {
        ShareEnd::LeftRoom(_) => return None,
        ShareEnd::Disconnected => "The connection to the party was lost.",
        ShareEnd::Unpublished => "The party ended it.",
        ShareEnd::Source(error) => source_error_text(error),
        ShareEnd::Limit(limit) => limit_text(*limit),
    };
    Some(format!("{what} {why}"))
}

/// The sentences for music that ended without the user stopping it.
/// `None` for music that ended with the room the user left: the user
/// sees where they are, and the notice of a leave they did not make says
/// what took them out ([`left_room_text`]).
pub fn music_ended_text(reason: &MusicEnd) -> Option<String> {
    let why = match reason {
        MusicEnd::LeftRoom => return None,
        MusicEnd::Disconnected => "The connection to the party was lost.",
        MusicEnd::Unpublished => "The party ended it.",
        MusicEnd::SourceEnded => "What played it was closed.",
        MusicEnd::Limit(limit) => limit_text(*limit),
    };
    Some(format!("Your music stopped. {why}"))
}

/// The notice for a leave of the user's voice room they did not make in
/// this party: who or what took them out, and the shares that ended with
/// it. `room` is the room left, `to` the room a move took them to.
/// `None` for the user's own leave, and for one into a room of another
/// party that ended no share: the user did it, and sees where they are.
pub fn left_room_text(
    cause: LeaveCause,
    room: &str,
    to: Option<&str>,
    shares: &[VideoKind],
) -> Option<String> {
    let room = if room.is_empty() { "the room" } else { room };
    let mut said = match cause {
        LeaveCause::User => return None,
        LeaveCause::OtherParty if shares.is_empty() => return None,
        LeaveCause::OtherParty => String::new(),
        LeaveCause::Moved => match to.filter(|to| !to.is_empty()) {
            Some(to) => format!("You were moved to {to}."),
            None => "You were moved to another room.".to_owned(),
        },
        LeaveCause::Removed => format!("You were taken out of {room}."),
        LeaveCause::Deleted if room == "the room" => "The room was deleted.".to_owned(),
        LeaveCause::Deleted => format!("{room} was deleted."),
    };
    for kind in shares {
        if !said.is_empty() {
            said.push(' ');
        }
        said.push_str(share_ended(*kind));
    }
    if cause == LeaveCause::OtherParty {
        said.push_str(" You joined a room in another party.");
    }
    Some(said)
}

/// A bitrate: "8.2 Mbps", "640 kbps".
pub fn bitrate(bits_per_second: f64) -> String {
    let bits = if bits_per_second.is_finite() {
        bits_per_second.max(0.0)
    } else {
        0.0
    };
    if bits >= 1_000_000.0 {
        format!("{:.1} Mbps", bits / 1_000_000.0)
    } else {
        format!("{:.0} kbps", bits / 1000.0)
    }
}

/// A short time from microseconds, in milliseconds with one digit behind
/// the point: "2.1 ms".
pub fn fine_millis(micros: i64) -> String {
    format!("{:.1} ms", micros.max(0) as f64 / 1000.0)
}

/// A time from microseconds, in whole milliseconds: "24 ms".
pub fn whole_millis(micros: i64) -> String {
    format!("{} ms", (micros.max(0) + 500) / 1000)
}

/// A share of a whole, between 0 and 1, in percent with one digit behind
/// the point: "0.4 %".
pub fn percent(share: f64) -> String {
    let share = if share.is_finite() {
        share.clamp(0.0, 1.0)
    } else {
        0.0
    };
    format!("{:.1} %", share * 100.0)
}

/// The size of a file: "812 B", "4.2 KB", "1.4 MB", "2.0 GB". A thousand
/// and twenty-four bytes to the kilobyte, one digit behind the point.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    // Tenths of the unit, rounded down: a file is never shown larger than
    // it is.
    let mut tenths = u128::from(bytes) * 10 / 1024;
    let mut unit = 0;
    while tenths >= 10_240 && unit + 1 < UNITS.len() {
        tenths /= 1024;
        unit += 1;
    }
    format!("{}.{} {}", tenths / 10, tenths % 10, UNITS[unit])
}

/// The time of day of an instant: "18:41", in the user's time zone.
pub fn clock(unix_ms: i64) -> String {
    let in_day = local(unix_ms).rem_euclid(DAY);
    format!("{:02}:{:02}", in_day / HOUR, in_day % HOUR / MINUTE)
}

/// The day an instant is in, counted from 1970-01-01, in the user's time
/// zone: a message of 00:30 belongs to the day the user's clock shows.
pub fn day_of(unix_ms: i64) -> i64 {
    local(unix_ms).div_euclid(DAY)
}

/// The name of the day of an instant, as the rule above its first message
/// says it: "Today", "Yesterday", or the date.
pub fn day_label(now_ms: i64, unix_ms: i64) -> String {
    match day_of(now_ms) - day_of(unix_ms) {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        _ => date(unix_ms),
    }
}

/// When a message was sent, as a list of the header says it: the time of
/// day for one of today, the date for an older one.
pub fn day_or_clock(now_ms: i64, unix_ms: i64) -> String {
    if day_of(now_ms) == day_of(unix_ms) {
        clock(unix_ms)
    } else {
        date(unix_ms)
    }
}

/// The short form of a fingerprint: its first eight bytes, in upper case:
/// "5E:7A:91:C2:4D:3F:08:B1".
pub fn short_fingerprint(fingerprint: &Fingerprint) -> String {
    fingerprint.as_bytes()[..8]
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

/// A day of the proleptic Gregorian calendar, from days since 1970-01-01.
fn civil(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's `civil_from_days`.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 {
        month_index + 3
    } else {
        month_index - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month as u32, day as u32)
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];

fn month_name(month: u32) -> &'static str {
    MONTHS
        .get(month.saturating_sub(1) as usize)
        .copied()
        .unwrap_or("")
}

/// How far the user's clock is ahead of UTC at an instant: from
/// milliseconds since the Unix epoch to seconds east of UTC. It is asked
/// for the instant a date is made of, so that a date of last winter is
/// shown in last winter's time.
pub type LocalOffset = Arc<dyn Fn(i64) -> i32 + Send + Sync>;

/// The time zone of the user, as the shell gave it. One for the process:
/// it is a fact about the machine, not about a window.
static LOCAL_OFFSET: RwLock<Option<LocalOffset>> = RwLock::new(None);

/// The largest offset a time zone has, with room: fourteen hours and then
/// some. An answer outside it is not an offset.
const MAX_OFFSET_SECONDS: i32 = 18 * 60 * 60;

/// Gives the dates of this module the user's time zone, or takes it away
/// again (`None`: UTC). The platform shell calls it before the window
/// opens; nothing else reads the system's time zone.
pub fn set_local_offset(offset: Option<LocalOffset>) {
    *LOCAL_OFFSET.write().unwrap_or_else(PoisonError::into_inner) = offset;
}

/// The instant moved by the user's offset: read as UTC, it is the user's
/// wall clock.
fn local(unix_ms: i64) -> i64 {
    let offset = LOCAL_OFFSET
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let seconds = offset.map_or(0, |offset| {
        offset(unix_ms).clamp(-MAX_OFFSET_SECONDS, MAX_OFFSET_SECONDS)
    });
    unix_ms.saturating_add(i64::from(seconds) * SECOND)
}

/// The year and the month of an instant, to tell two months apart.
pub fn year_month(unix_ms: i64) -> (i64, u32) {
    let (year, month, _) = civil(local(unix_ms).div_euclid(DAY));
    (year, month)
}

/// "14 Mar 2026".
pub fn date(unix_ms: i64) -> String {
    let (year, month, day) = civil(local(unix_ms).div_euclid(DAY));
    format!("{day} {} {year}", month_name(month))
}

/// "11 Nov 2026 21:40".
pub fn date_time(unix_ms: i64) -> String {
    let in_day = local(unix_ms).rem_euclid(DAY);
    format!(
        "{} {:02}:{:02}",
        date(unix_ms),
        in_day / HOUR,
        in_day % HOUR / MINUTE
    )
}

/// How long ago `then` was: "just now", "5 min ago", "3 hours ago",
/// "yesterday", "3 days ago", and a date for anything older than a month.
pub fn ago(now_ms: i64, then_ms: i64) -> String {
    let passed = now_ms.saturating_sub(then_ms);
    if passed < MINUTE {
        "just now".to_owned()
    } else if passed < HOUR {
        format!("{} min ago", passed / MINUTE)
    } else if passed < DAY {
        plural(passed / HOUR, "hour", "hours") + " ago"
    } else if passed < 2 * DAY {
        "yesterday".to_owned()
    } else if passed < 30 * DAY {
        format!("{} days ago", passed / DAY)
    } else {
        date(then_ms)
    }
}

/// "1 hour", "3 hours".
fn plural(count: i64, one: &str, many: &str) -> String {
    if count == 1 {
        format!("1 {one}")
    } else {
        format!("{count} {many}")
    }
}

/// A span in its largest whole unit: "7 days", "24 hours", "5 min", "40 s".
pub fn span(span: Duration) -> String {
    let seconds = i64::try_from(span.as_secs()).unwrap_or(i64::MAX);
    if seconds >= 2 * 86_400 {
        format!("{} days", seconds / 86_400)
    } else if seconds >= 3600 {
        plural(seconds / 3600, "hour", "hours")
    } else if seconds >= 60 {
        format!("{} min", seconds / 60)
    } else {
        format!("{seconds} s")
    }
}

/// When something comes: "now", "in 4 s", "in 2 min". A part of a second
/// counts as a whole one, so "in 0 s" is never shown.
pub fn in_span(wait: Duration) -> String {
    if wait.is_zero() {
        return "now".to_owned();
    }
    let seconds = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
    format!("in {}", span(Duration::from_secs(seconds)))
}

/// When an instant in the future comes, as a join code shows it: "in 24
/// hours", "in 5 days", and a date beyond a month. Empty for an instant
/// that is not set (0) or has passed.
pub fn until(now_ms: i64, then_ms: i64) -> String {
    if then_ms <= 0 || then_ms <= now_ms {
        return String::new();
    }
    let left = then_ms - now_ms;
    if left >= 30 * DAY {
        date(then_ms)
    } else {
        in_span(Duration::from_millis(left.unsigned_abs()))
    }
}

#[cfg(test)]
mod tests {
    use parties_perm::Permissions;

    use super::*;

    #[test]
    fn a_size_is_never_shown_larger_than_it_is() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1024), "1.0 KB");
        assert_eq!(size(4_300), "4.1 KB");
        assert_eq!(size(1024 * 1024 - 1), "1023.9 KB");
        assert_eq!(size(1024 * 1024), "1.0 MB");
        assert_eq!(size(1_468_006), "1.3 MB");
        assert_eq!(size(3 * 1024 * 1024 * 1024), "3.0 GB");
        assert_eq!(size(u64::MAX), "16777215.9 TB");
    }

    #[test]
    fn a_day_has_a_name_and_a_message_a_time() {
        // 2026-03-14 12:00:00 UTC.
        let now = 1_773_446_400_000 + 12 * HOUR;
        assert_eq!(clock(now), "12:00");
        assert_eq!(clock(now + 41 * MINUTE + 59 * SECOND), "12:41");
        assert_eq!(clock(-MINUTE), "23:59");
        assert_eq!(day_label(now, now - 11 * HOUR), "Today");
        assert_eq!(day_label(now, now - 13 * HOUR), "Yesterday");
        assert_eq!(day_label(now, now - 2 * DAY), "12 Mar 2026");
        assert_eq!(day_or_clock(now, now - HOUR), "11:00");
        assert_eq!(day_or_clock(now, now - DAY), "13 Mar 2026");
    }

    #[test]
    fn a_message_that_was_not_sent_says_why() {
        let wait = ChatError::SlowMode {
            retry_after: Duration::from_millis(3_100),
        };
        // The slow mode of the channel, and the party's own limit on how
        // fast a member writes: each by its name, with the wait.
        assert_eq!(
            not_sent_text(&wait, true, false),
            "This channel is in slow mode. You can write again in 4 s."
        );
        assert_eq!(
            not_sent_text(&wait, false, false),
            "You are writing too fast. You can write again in 4 s."
        );
        let denied = ChatError::Request(RequestError::PermissionDenied {
            missing: parties_perm::Permissions::EMPTY,
            rule: None,
            message: String::new(),
        });
        assert_eq!(
            not_sent_text(&denied, false, true),
            "You are in a timeout and cannot write until it ends."
        );
        assert_eq!(
            not_sent_text(&denied, false, false),
            "You are not allowed to write in this channel."
        );
        // A permission the party named is said by its name.
        let named = ChatError::Request(RequestError::PermissionDenied {
            missing: parties_perm::Permissions::SEND_MESSAGES,
            rule: None,
            message: String::new(),
        });
        assert_eq!(
            not_sent_text(&named, false, false),
            "You need the permission \"Send messages\" for that."
        );
        assert_eq!(
            not_sent_text(&named, false, true),
            "You are in a timeout and cannot write until it ends."
        );
        assert_eq!(
            not_sent_text(&ChatError::Request(RequestError::TooLarge), false, false),
            "The message is too long, or holds something the party does not accept."
        );
        // Everything else is said as any call of the chat says it.
        assert_eq!(
            not_sent_text(&ChatError::Request(RequestError::TimedOut), false, false),
            "The party did not answer in time."
        );
        assert_eq!(
            not_sent_text(&ChatError::TooManyAttachments, true, true),
            "A message takes ten files at most."
        );
    }

    #[test]
    fn a_wait_of_slow_mode_is_said() {
        assert_eq!(
            chat_error_text(&ChatError::SlowMode {
                retry_after: Duration::from_millis(11_200)
            }),
            "This channel is in slow mode. You can write again in 12 s."
        );
        assert_eq!(
            chat_refused(
                "load older messages",
                &ChatError::Request(RequestError::TimedOut)
            ),
            "Could not load older messages. The party did not answer in time."
        );
        // What a server wrote is never part of the sentence.
        let refused = ChatError::Request(RequestError::Invalid {
            message: "TEXT OF A SERVER".to_owned(),
        });
        assert!(!chat_error_text(&refused).contains("SERVER"));
    }

    #[test]
    fn dates_are_those_of_the_calendar() {
        assert_eq!(date(0), "1 Jan 1970");
        // 2026-03-14 00:00:00 UTC.
        assert_eq!(date(1_773_446_400_000), "14 Mar 2026");
        // A leap day, and the last millisecond of a year.
        assert_eq!(date(1_709_164_800_000), "29 Feb 2024");
        assert_eq!(date(1_767_225_599_999), "31 Dec 2025");
        assert_eq!(
            date_time(1_773_446_400_000 + 21 * HOUR + 40 * MINUTE),
            "14 Mar 2026 21:40"
        );
        assert_eq!(year_month(1_773_446_400_000), (2026, 3));
    }

    #[test]
    fn a_time_before_1970_is_still_a_date() {
        assert_eq!(date(-1), "31 Dec 1969");
    }

    #[test]
    fn how_long_ago_grows_coarser() {
        let now = 1_773_446_400_000;
        assert_eq!(ago(now, now - 20 * SECOND), "just now");
        assert_eq!(ago(now, now - 5 * MINUTE), "5 min ago");
        assert_eq!(ago(now, now - HOUR), "1 hour ago");
        assert_eq!(ago(now, now - 3 * HOUR), "3 hours ago");
        assert_eq!(ago(now, now - 30 * HOUR), "yesterday");
        assert_eq!(ago(now, now - 3 * DAY), "3 days ago");
        assert_eq!(ago(now, now - 40 * DAY), "2 Feb 2026");
        // A clock that went backwards is "just now", not a panic.
        assert_eq!(ago(now, now + HOUR), "just now");
    }

    #[test]
    fn a_wait_is_never_zero_seconds() {
        assert_eq!(in_span(Duration::ZERO), "now");
        assert_eq!(in_span(Duration::from_millis(1)), "in 1 s");
        assert_eq!(in_span(Duration::from_millis(3500)), "in 4 s");
        assert_eq!(in_span(Duration::from_secs(120)), "in 2 min");
        assert_eq!(span(Duration::from_secs(7 * 86_400)), "7 days");
        assert_eq!(span(Duration::from_secs(86_400)), "24 hours");
    }

    #[test]
    fn an_expiry_that_passed_shows_nothing() {
        let now = 1_773_446_400_000;
        assert_eq!(until(now, 0), "");
        assert_eq!(until(now, now - 1), "");
        assert_eq!(until(now, now + DAY), "in 24 hours");
        assert_eq!(until(now, now + 5 * DAY), "in 5 days");
        assert_eq!(until(now, now + 40 * DAY), "23 Apr 2026");
    }

    #[test]
    fn a_fingerprint_is_shortened_to_eight_bytes() {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&[0x5e, 0x7a, 0x91, 0xc2, 0x4d, 0x3f, 0x08, 0xb1]);
        assert_eq!(
            short_fingerprint(&Fingerprint::from_bytes(bytes)),
            "5E:7A:91:C2:4D:3F:08:B1"
        );
    }

    #[test]
    fn a_missing_permission_is_named_and_the_server_text_is_not_shown() {
        let error = RequestError::PermissionDenied {
            missing: Permissions::KICK_MEMBERS,
            rule: None,
            message: "<script>".to_owned(),
        };
        let text = refused("kick Maks", &error);
        assert!(text.starts_with("Could not kick Maks. You need the permission"));
        assert!(!text.contains("script"));

        let ranked = RequestError::PermissionDenied {
            missing: Permissions::EMPTY,
            rule: Some(parties_perm::Rule::H5),
            message: String::new(),
        };
        assert_eq!(
            request_error_text(&ranked),
            "Your roles do not rank high enough for that."
        );
    }

    #[test]
    fn a_rate_limit_says_when_to_try_again() {
        let error = RequestError::RateLimited {
            retry_after: Duration::from_millis(1500),
            class: parties_proto::limits::RateClass::Admin,
        };
        assert_eq!(
            request_error_text(&error),
            "Too many requests. Try again in 2 s."
        );
    }

    #[test]
    fn numbers_of_a_stream_are_short() {
        assert_eq!(bitrate(8_240_000.0), "8.2 Mbps");
        assert_eq!(bitrate(1_000_000.0), "1.0 Mbps");
        assert_eq!(bitrate(999_400.0), "999 kbps");
        assert_eq!(bitrate(0.0), "0 kbps");
        assert_eq!(bitrate(-5.0), "0 kbps");
        assert_eq!(bitrate(f64::NAN), "0 kbps");
        assert_eq!(bitrate(f64::INFINITY), "0 kbps");
        assert_eq!(fine_millis(2_140), "2.1 ms");
        assert_eq!(fine_millis(-7), "0.0 ms");
        assert_eq!(whole_millis(3_400), "3 ms");
        assert_eq!(whole_millis(3_500), "4 ms");
        assert_eq!(whole_millis(-1), "0 ms");
        assert_eq!(percent(0.004), "0.4 %");
        assert_eq!(percent(7.0), "100.0 %");
        assert_eq!(percent(f64::NAN), "0.0 %");
    }

    #[test]
    fn what_a_developer_wrote_about_video_is_not_shown() {
        use parties_core::video::SourceError;

        let pipeline = VideoError::Pipeline("thread 'encode' could not be spawned".to_owned());
        assert!(!video_error_text(&pipeline).contains("thread"));
        let source = VideoError::Source(SourceError::Platform {
            operation: "CreateForMonitor",
            code: 0x8007_0005,
        });
        let text = video_refused("share your screen", &source);
        assert_eq!(
            text,
            "Could not share your screen. The system did not start the capture."
        );
        assert!(!text.contains("CreateForMonitor"));
        let refused = VideoError::Request(RequestError::Invalid {
            message: "TEXT OF A SERVER".to_owned(),
        });
        assert!(!video_error_text(&refused).contains("SERVER"));
    }

    #[test]
    fn a_ban_says_until_when() {
        assert_eq!(
            refusal_text(Refusal::Banned { expires_at_ms: 0 }),
            "You are banned from this party."
        );
        assert_eq!(
            refusal_text(Refusal::Banned {
                expires_at_ms: 1_773_446_400_000
            }),
            "You are banned from this party until 14 Mar 2026."
        );
    }
}

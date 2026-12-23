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
    Backend, Codec, LimitKind, ProbedEncoder, SourceError, SourceKind, StreamAudioError,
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

use crate::l10n::{decimal, number, sentences};
use crate::model::permission_copy::copy_of;
use crate::model::{KeyKind, KeyStorage, KeyTask};
use crate::msg;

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
                .find_map(|flag| copy_of(flag).map(|copy| (copy.label)()));
            match (named, rule) {
                (Some(label), _) => msg::error_permission(label),
                (None, Some(_)) => msg::error_rank().to_owned(),
                (None, None) => msg::error_not_allowed().to_owned(),
            }
        }
        RequestError::NotFound { .. } => msg::error_gone().to_owned(),
        RequestError::RateLimited { retry_after, .. } => {
            msg::error_rate_limited(&in_span(*retry_after))
        }
        RequestError::Invalid { .. } => msg::error_value().to_owned(),
        RequestError::Conflict { .. } => msg::error_conflict().to_owned(),
        RequestError::LimitExceeded { .. } => msg::error_limit().to_owned(),
        RequestError::FailedPrecondition { .. } => msg::error_precondition().to_owned(),
        RequestError::Unsupported => msg::error_unsupported().to_owned(),
        RequestError::Internal { .. } => msg::error_internal().to_owned(),
        RequestError::UnknownStatus { .. } | RequestError::MalformedResponse => {
            msg::error_unreadable_answer().to_owned()
        }
        RequestError::NotConnected | RequestError::NoSuchSession => {
            msg::error_not_connected().to_owned()
        }
        RequestError::Disconnected => msg::error_connection_lost().to_owned(),
        RequestError::TimedOut => msg::error_timed_out().to_owned(),
        RequestError::Busy => msg::error_busy().to_owned(),
        RequestError::TooLarge => msg::error_too_long().to_owned(),
        RequestError::BadRequest => msg::error_too_much_asked().to_owned(),
        RequestError::Aborted { .. } => msg::error_aborted().to_owned(),
    }
}

/// What the window says when a party refuses to make a join code because
/// its host configured no public address: a join code holds the address,
/// so a party that was not told its own makes none.
pub fn no_join_codes() -> &'static str {
    msg::error_no_join_codes()
}

/// What failed, and why: "Could not create the channel. You are not
/// allowed to do that." `failed` is the first of the two sentences.
pub fn refused(failed: &str, error: &RequestError) -> String {
    sentences(failed, &request_error_text(error))
}

/// The sentence for a sign-in a server refused.
pub fn refusal_text(refusal: Refusal) -> String {
    match refusal {
        Refusal::BadSignature => msg::refusal_key().to_owned(),
        Refusal::JoinRequired => msg::refusal_needs_code().to_owned(),
        Refusal::PendingApproval => msg::refusal_approval().to_owned(),
        Refusal::Banned { expires_at_ms: 0 } => msg::refusal_banned().to_owned(),
        Refusal::Banned { expires_at_ms } => {
            msg::refusal_banned_until(&date(i64::try_from(expires_at_ms).unwrap_or(i64::MAX)))
        }
        Refusal::ServerFull => msg::refusal_full().to_owned(),
        Refusal::SessionLimit => msg::refusal_sessions().to_owned(),
        Refusal::IdentityLevelTooLow => msg::refusal_identity().to_owned(),
        Refusal::UnsupportedVersion => msg::refusal_version().to_owned(),
        Refusal::Unknown(_) => msg::refusal_other().to_owned(),
    }
}

/// The sentence for a connect that failed: what the join dialog or a toast
/// shows. A changed key is not a sentence: it has its own dialog.
pub fn connect_error_text(error: &ConnectError) -> String {
    match error {
        ConnectError::UnknownParty => msg::connect_unknown_party().to_owned(),
        ConnectError::NoIdentity => msg::connect_no_identity().to_owned(),
        // The hardware key gives the key to one run of the client.
        ConnectError::Identity(StoreError::KeyLocked) => msg::connect_key_locked().to_owned(),
        ConnectError::Identity(_) => msg::connect_key_unreadable().to_owned(),
        ConnectError::Store(_) => msg::connect_list_not_written().to_owned(),
        ConnectError::Address => msg::connect_address().to_owned(),
        ConnectError::Endpoint(_) => msg::connect_no_socket().to_owned(),
        ConnectError::Unreachable(_) => msg::connect_unreachable().to_owned(),
        ConnectError::KeyChanged(_) => msg::connect_key_changed().to_owned(),
        ConnectError::LinkContradictsPin { .. } => msg::connect_code_contradicts().to_owned(),
        ConnectError::Refused { refusal, .. } => refusal_text(*refusal),
        ConnectError::Handshake(_) => msg::connect_handshake().to_owned(),
        ConnectError::PasswordParameters(_) | ConnectError::Password(_) => {
            msg::connect_password_check().to_owned()
        }
        ConnectError::TooManySessions => msg::connect_too_many().to_owned(),
        ConnectError::AlreadyConnected(_) => msg::connect_already().to_owned(),
        ConnectError::ShuttingDown => msg::connect_closing().to_owned(),
    }
}

/// The sentence for a session that will not come back by itself.
pub fn disconnect_text(party: &str, reason: &DisconnectReason) -> String {
    match reason {
        DisconnectReason::Local => msg::disconnect_local(party),
        DisconnectReason::Removed(removal) => {
            let said = match removal.kind {
                RemovalKind::Kicked => msg::disconnect_kicked(party),
                RemovalKind::Banned if removal.ban_expires_at_ms == 0 => {
                    msg::disconnect_banned(party)
                }
                RemovalKind::Banned => msg::disconnect_banned_until(
                    party,
                    &date(i64::try_from(removal.ban_expires_at_ms).unwrap_or(i64::MAX)),
                ),
                RemovalKind::Left => return msg::disconnect_left(party),
                RemovalKind::Other => msg::disconnect_other(party),
            };
            // The moderator's reason; the server checked that it is one
            // line of plain text.
            let reason = removal.reason.trim();
            if reason.is_empty() {
                said
            } else {
                sentences(&said, &msg::disconnect_reason(reason))
            }
        }
        DisconnectReason::Closed(code) => match code {
            CloseCode::Kicked => msg::disconnect_kicked(party),
            CloseCode::Banned => msg::disconnect_banned(party),
            CloseCode::SessionReplaced => msg::disconnect_replaced(party),
            CloseCode::ServerShutdown => msg::disconnect_shutdown(party),
            _ => msg::disconnect_closed(party),
        },
        DisconnectReason::UnknownClose(_) => msg::disconnect_closed(party),
        DisconnectReason::Refused(refusal) => {
            sentences(&msg::disconnect_refused(party), &refusal_text(*refusal))
        }
        DisconnectReason::KeyChanged { .. } => msg::disconnect_key_changed(party),
        DisconnectReason::ServerFault | DisconnectReason::Incompatible => {
            msg::disconnect_protocol(party)
        }
        DisconnectReason::Flapping => msg::disconnect_flapping(party),
        DisconnectReason::Identity => msg::connect_key_unreadable().to_owned(),
        DisconnectReason::Internal => msg::disconnect_failed(party),
    }
}

/// The sentence for a recovery phrase that is not one.
pub fn phrase_error_text(error: PhraseError) -> String {
    match error {
        PhraseError::WordCount { .. } => msg::phrase_word_count().to_owned(),
        PhraseError::UnknownWord { position } => msg::phrase_unknown_word(position),
        PhraseError::Checksum | PhraseError::EntropyLength { .. } => {
            msg::phrase_checksum().to_owned()
        }
    }
}

/// The notice for a request to a passkey or a hardware key that the user
/// ended in the dialog of the system: what was not done for it.
pub fn key_cancelled(task: KeyTask) -> &'static str {
    match task {
        KeyTask::Create => msg::key_cancelled_create(),
        KeyTask::Restore => msg::key_cancelled_restore(),
        KeyTask::Unlock => msg::key_cancelled_unlock(),
        KeyTask::Add => msg::key_cancelled_add(),
        KeyTask::Reveal => msg::key_cancelled_reveal(),
    }
}

/// The label a key is stored under until the user gives it another.
pub fn key_label(kind: KeyKind) -> &'static str {
    match kind {
        KeyKind::Passkey => msg::key_label_passkey(),
        KeyKind::HardwareKey => msg::key_label_hardware(),
    }
}

/// The sentence for a recovery phrase that cannot be shown.
pub fn no_phrase_text(storage: KeyStorage) -> &'static str {
    match storage {
        KeyStorage::Device | KeyStorage::Passkey => msg::no_phrase_device(),
        KeyStorage::HardwareKey => msg::no_phrase_hardware(),
    }
}

/// The sentence for a key of the identity that cannot be removed.
pub fn remove_key_error_text(error: &StoreError) -> String {
    match error {
        StoreError::LastKey => msg::remove_key_last().to_owned(),
        StoreError::PrimaryKey => msg::remove_key_primary().to_owned(),
        StoreError::UnknownKey => msg::remove_key_unknown().to_owned(),
        other => store_error_text(other),
    }
}

/// The sentence for a write to the client database that failed.
pub fn store_error_text(error: &StoreError) -> String {
    match error {
        StoreError::Text { .. } => msg::store_text().to_owned(),
        StoreError::Keystore(_) => msg::store_keystore().to_owned(),
        StoreError::KeyExists => msg::store_key_exists().to_owned(),
        _ => msg::store_failed().to_owned(),
    }
}

/// The sentence for a text the protocol does not take, such as a message.
pub fn text_error_text(error: &TextError) -> String {
    match error {
        TextError::Empty => msg::text_empty().to_owned(),
        TextError::TooLong { chars, max } => msg::text_too_long(chars, max),
        TextError::Forbidden { .. } => msg::text_forbidden().to_owned(),
        TextError::NotAnEmoji => msg::text_not_an_emoji().to_owned(),
        TextError::NotAMediaType => msg::text_not_a_media_type().to_owned(),
    }
}

/// The sentence for a call of the chat that did not succeed, and for a
/// message that was not delivered. A wait says how long.
pub fn chat_error_text(error: &ChatError) -> String {
    match error {
        ChatError::Text(error) => text_error_text(error),
        ChatError::TooManyAttachments => msg::chat_error_attachments().to_owned(),
        ChatError::TooManyMentions => msg::chat_error_mentions().to_owned(),
        ChatError::NoSuchChannel => msg::chat_error_no_chat().to_owned(),
        ChatError::NotOpen => msg::chat_error_not_open().to_owned(),
        ChatError::NoSuchMessage => msg::chat_error_no_message().to_owned(),
        ChatError::NoSuchUpload => msg::chat_error_no_upload().to_owned(),
        ChatError::Upload(error) => {
            sentences(msg::chat_error_upload(), &transfer_error_text(error))
        }
        ChatError::SlowMode { retry_after } => msg::chat_error_slow_mode(&in_span(*retry_after)),
        ChatError::TooManyUnsent => msg::chat_error_unsent().to_owned(),
        ChatError::Busy => msg::chat_error_busy().to_owned(),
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
        ChatError::SlowMode { retry_after } if !slow_mode => {
            msg::chat_error_too_fast(&in_span(*retry_after))
        }
        ChatError::Request(RequestError::PermissionDenied { .. }) if timed_out => {
            msg::chat_error_timeout().to_owned()
        }
        // A refusal that names neither a permission nor a rule of rank
        // says at least what was refused; one that names a permission is
        // said with its name.
        ChatError::Request(RequestError::PermissionDenied { missing, rule, .. })
            if rule.is_none() && !missing.iter().any(|flag| copy_of(flag).is_some()) =>
        {
            msg::chat_error_channel().to_owned()
        }
        ChatError::Request(RequestError::TooLarge)
        | ChatError::Request(RequestError::Invalid { .. }) => msg::chat_error_message().to_owned(),
        error => chat_error_text(error),
    }
}

/// "Could not load older messages. The party did not answer in time."
pub fn chat_refused(failed: &str, error: &ChatError) -> String {
    sentences(failed, &chat_error_text(error))
}

/// The sentence for a file that did not get to the party, or from it.
pub fn transfer_error_text(error: &TransferError) -> String {
    match error {
        TransferError::NotOpen => msg::chat_error_not_open().to_owned(),
        TransferError::NoSuchTransfer => msg::error_gone().to_owned(),
        TransferError::TooMany => msg::transfer_too_many().to_owned(),
        TransferError::Name(_) => msg::transfer_name().to_owned(),
        TransferError::MediaType(_) => msg::text_not_a_media_type().to_owned(),
        TransferError::TooLarge { size: has, max } => {
            msg::transfer_too_large(&size(*has), &size(*max))
        }
        TransferError::Io(_) => msg::transfer_io().to_owned(),
        TransferError::SourceChanged => msg::transfer_changed().to_owned(),
        TransferError::PathInUse => msg::transfer_path_in_use().to_owned(),
        TransferError::BadAttachment => msg::transfer_bad().to_owned(),
        TransferError::HashMismatch | TransferError::Overrun | TransferError::Malformed => {
            msg::transfer_not_the_file().to_owned()
        }
        TransferError::Truncated | TransferError::Reset { .. } => {
            msg::transfer_cut_short().to_owned()
        }
        TransferError::Refused(error) => request_error_text(error),
        TransferError::TimedOut => msg::transfer_stalled().to_owned(),
        TransferError::Disconnected => msg::transfer_disconnected().to_owned(),
    }
}

/// The sentence for a picture that cannot be the user's.
pub fn picture_error_text(error: &PictureError) -> String {
    match error {
        PictureError::Empty | PictureError::Format | PictureError::Dimensions { .. } => {
            msg::picture_not_made().to_owned()
        }
        PictureError::TooLarge { .. } => msg::picture_too_large().to_owned(),
        PictureError::Store => msg::store_failed().to_owned(),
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
        LimitKind::MaxVideoHeight => msg::limit_height(),
        LimitKind::MaxVideoBitrate => msg::limit_bitrate(),
        LimitKind::MaxVideoFps => msg::limit_frame_rate(),
        LimitKind::MaxPublishedVideoTracks => msg::limit_streams(),
        LimitKind::MaxAuxAudioBitrate => msg::limit_music(),
        _ => msg::limit_other(),
    }
}

/// Why something could not be captured. What the system said about it (a
/// status code, the name of a call) is for a log, not for the user.
fn source_error_text(error: &SourceError) -> &'static str {
    match error {
        SourceError::Closed(_) => msg::capture_closed(),
        SourceError::DeviceLost => msg::capture_device_lost(),
        SourceError::Unavailable(_) => msg::capture_unavailable(),
        SourceError::Platform { .. } => msg::capture_refused(),
        // Only macOS asks its user.
        SourceError::NotAllowed(SourceKind::Camera) => msg::camera_not_allowed_mac(),
        SourceError::NotAllowed(_) => msg::capture_not_allowed_mac(),
        SourceError::Stopped => msg::capture_stopped(),
        // A reason a later version of the capture names.
        _ => msg::capture_failed(),
    }
}

/// What the window says of a camera preview that ended by itself: the
/// camera did not open, or broke while it ran.
pub fn camera_preview_failed(error: &SourceError) -> &'static str {
    match error {
        SourceError::Closed(_) | SourceError::DeviceLost => msg::camera_preview_gone(),
        SourceError::NotAllowed(_) => msg::camera_not_allowed_mac(),
        _ => msg::camera_preview_failed(),
    }
}

/// The sentence for something about video that was not done: a share that
/// did not start, a stream that could not be watched.
pub fn video_error_text(error: &VideoError) -> String {
    match error {
        VideoError::NoSuchSession | VideoError::NotConnected => {
            msg::error_not_connected().to_owned()
        }
        VideoError::NotInRoom => msg::video_error_no_room().to_owned(),
        VideoError::Busy => msg::video_error_busy().to_owned(),
        VideoError::NotSharing => msg::video_error_not_sharing().to_owned(),
        VideoError::Limit(limit) => limit_text(*limit).to_owned(),
        // The party counts the streams of a member; this is the one limit
        // it refuses a share or a subscription with.
        VideoError::Request(RequestError::LimitExceeded { .. }) => {
            msg::video_error_one_more().to_owned()
        }
        VideoError::Request(error) => request_error_text(error),
        VideoError::Source(error) => source_error_text(error).to_owned(),
        VideoError::Pipeline(_) => msg::video_error_pipeline().to_owned(),
        VideoError::Stopped => msg::video_error_stopped().to_owned(),
        VideoError::NoSuchStream => msg::video_error_stream_ended().to_owned(),
        VideoError::OwnStream => msg::video_error_own_stream().to_owned(),
        VideoError::TooManyWatched => msg::video_error_too_many().to_owned(),
        VideoError::Sound(problem) => sound_problem_text(problem).to_owned(),
    }
}

/// Why the sound of an application or of the computer could not be
/// shared. What the system said about it is for a log, not for the user.
fn sound_problem_text(problem: &SoundProblem) -> &'static str {
    match problem {
        SoundProblem::NoCapture | SoundProblem::Capture(StreamAudioError::Unsupported) => {
            msg::sound_error_no_capture()
        }
        SoundProblem::Capture(_) => msg::sound_error_capture(),
        SoundProblem::Refused => msg::sound_error_refused(),
        SoundProblem::Encoder(_) => msg::sound_error_encoder(),
    }
}

/// "Could not share your screen. Join a voice room first."
pub fn video_refused(failed: &str, error: &VideoError) -> String {
    sentences(failed, &video_error_text(error))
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
    match (device, hardware) {
        (Some(device), true) => msg::encoder_hardware_on(name, device),
        (Some(device), false) => msg::encoder_software_on(name, device),
        (None, true) => msg::encoder_hardware(name),
        (None, false) => msg::encoder_software(name),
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
        msg::encoder_of_codec(codec_name(probed.codec), &encoder)
    } else {
        encoder
    }
}

/// What stands in place of the picture of a watched stream no decoder can
/// be made for on this machine. The engine has told the room by then, and
/// the one who shares switches to a codec this client decodes.
pub fn cannot_decode(codec: Codec) -> String {
    msg::cannot_decode(codec_name(codec))
}

/// The notice for a stream that stayed without a decoder for longer than
/// a switch takes
/// ([`UNDECODABLE_NOTICE_AFTER`](super::limits::UNDECODABLE_NOTICE_AFTER)).
pub fn still_cannot_decode(codec: Codec) -> String {
    msg::still_cannot_decode(codec_name(codec))
}

/// What ended of a share, as the first sentence of its notice.
fn share_ended(kind: VideoKind) -> &'static str {
    match kind {
        VideoKind::Screen => msg::share_ended_screen(),
        VideoKind::Camera => msg::share_ended_camera(),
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
        ShareEnd::Disconnected => msg::ended_disconnected(),
        ShareEnd::Unpublished => msg::ended_by_party(),
        // It ran, so it is not that the system did not start it.
        ShareEnd::Source(SourceError::Platform { .. }) => msg::capture_broken_off(),
        ShareEnd::Source(error) => source_error_text(error),
        ShareEnd::Limit(limit) => limit_text(*limit),
    };
    Some(sentences(what, why))
}

/// The sentences for music that ended without the user stopping it.
/// `None` for music that ended with the room the user left: the user
/// sees where they are, and the notice of a leave they did not make says
/// what took them out ([`left_room_text`]).
pub fn music_ended_text(reason: &MusicEnd) -> Option<String> {
    let why = match reason {
        MusicEnd::LeftRoom => return None,
        MusicEnd::Disconnected => msg::ended_disconnected(),
        MusicEnd::Unpublished => msg::ended_by_party(),
        MusicEnd::SourceEnded => msg::ended_source_closed(),
        MusicEnd::Limit(limit) => limit_text(*limit),
    };
    Some(sentences(msg::music_ended(), why))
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
    let left = match cause {
        LeaveCause::User => return None,
        LeaveCause::OtherParty if shares.is_empty() => return None,
        LeaveCause::OtherParty => None,
        LeaveCause::Moved => match to.filter(|to| !to.is_empty()) {
            Some(to) => Some(msg::left_moved_to(to)),
            None => Some(msg::left_moved().to_owned()),
        },
        LeaveCause::Removed if room.is_empty() => Some(msg::left_removed().to_owned()),
        LeaveCause::Removed => Some(msg::left_removed_from(room)),
        LeaveCause::Deleted if room.is_empty() => Some(msg::left_deleted().to_owned()),
        LeaveCause::Deleted => Some(msg::left_deleted_room(room)),
    };
    let ended = shares.iter().map(|kind| share_ended(*kind).to_owned());
    let other = (cause == LeaveCause::OtherParty).then(|| msg::left_other_party().to_owned());
    left.into_iter()
        .chain(ended)
        .chain(other)
        .reduce(|said, next| sentences(&said, &next))
}

/// A bitrate: "8.2 Mbps", "640 kbps".
pub fn bitrate(bits_per_second: f64) -> String {
    let bits = if bits_per_second.is_finite() {
        bits_per_second.max(0.0)
    } else {
        0.0
    };
    if bits >= 1_000_000.0 {
        msg::common_mbps(decimal(bits / 1_000_000.0, 1))
    } else {
        msg::common_kbps(decimal(bits / 1000.0, 0))
    }
}

/// A short time from microseconds, in milliseconds with one digit behind
/// the point: "2.1 ms".
pub fn fine_millis(micros: i64) -> String {
    msg::common_milliseconds(decimal(micros.max(0) as f64 / 1000.0, 1))
}

/// How far one thing is from another, in whole milliseconds: "+12 ms",
/// "-40 ms", "+0 ms".
pub fn signed_millis(micros: i64) -> String {
    msg::common_milliseconds(number(&format!("{:+}", (micros as f64 / 1000.0).round())))
}

/// A time from microseconds, in whole milliseconds: "24 ms".
pub fn whole_millis(micros: i64) -> String {
    msg::common_milliseconds((micros.max(0) + 500) / 1000)
}

/// A share of a whole, between 0 and 1, in percent with one digit behind
/// the point: "0.4 %".
pub fn percent(share: f64) -> String {
    let share = if share.is_finite() {
        share.clamp(0.0, 1.0)
    } else {
        0.0
    };
    msg::common_percent_spaced(decimal(share * 100.0, 1))
}

/// The size of a file: "812 B", "4.2 KB", "1.4 MB", "2.0 GB". A thousand
/// and twenty-four bytes to the kilobyte, one digit behind the point.
pub fn size(bytes: u64) -> String {
    let units = [
        msg::common_kilobytes,
        msg::common_megabytes,
        msg::common_gigabytes,
        msg::common_terabytes,
    ];
    if bytes < 1024 {
        return msg::common_bytes(bytes);
    }
    // Tenths of the unit, rounded down: a file is never shown larger than
    // it is.
    let mut tenths = u128::from(bytes) * 10 / 1024;
    let mut unit = 0;
    while tenths >= 10_240 && unit + 1 < units.len() {
        tenths /= 1024;
        unit += 1;
    }
    units[unit](number(&format!("{}.{}", tenths / 10, tenths % 10)))
}

/// The time of day of an instant: "18:41", in the user's time zone.
pub fn clock(unix_ms: i64) -> String {
    let in_day = local(unix_ms).rem_euclid(DAY);
    msg::time_clock(
        &format!("{:02}", in_day / HOUR),
        &format!("{:02}", in_day % HOUR / MINUTE),
    )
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
        0 => msg::day_today().to_owned(),
        1 => msg::day_yesterday().to_owned(),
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
    msg::date(day, month, year)
}

/// "11 Nov 2026 21:40".
pub fn date_time(unix_ms: i64) -> String {
    msg::date_time(&date(unix_ms), &clock(unix_ms))
}

/// How long ago `then` was: "just now", "5 min ago", "3 hours ago",
/// "yesterday", "3 days ago", and a date for anything older than a month.
pub fn ago(now_ms: i64, then_ms: i64) -> String {
    let passed = now_ms.saturating_sub(then_ms);
    if passed < MINUTE {
        msg::ago_now().to_owned()
    } else if passed < HOUR {
        msg::ago_minutes(passed / MINUTE)
    } else if passed < DAY {
        msg::ago_hours(passed / HOUR)
    } else if passed < 2 * DAY {
        msg::ago_yesterday().to_owned()
    } else if passed < 30 * DAY {
        msg::ago_days(passed / DAY)
    } else {
        date(then_ms)
    }
}

/// A number of whole units of time.
#[derive(Clone, Copy)]
enum Units {
    Days(u64),
    Hours(u64),
    Minutes(u64),
    Seconds(u64),
}

/// `seconds` in the largest unit it fills.
const fn units(seconds: u64) -> Units {
    if seconds >= 2 * 86_400 {
        Units::Days(seconds / 86_400)
    } else if seconds >= 3600 {
        Units::Hours(seconds / 3600)
    } else if seconds >= 60 {
        Units::Minutes(seconds / 60)
    } else {
        Units::Seconds(seconds)
    }
}

/// A span in its largest whole unit: "7 days", "24 hours", "5 min", "40 s".
pub fn span(span: Duration) -> String {
    match units(span.as_secs()) {
        Units::Days(days) => msg::span_days(days),
        Units::Hours(hours) => msg::span_hours(hours),
        Units::Minutes(minutes) => msg::span_minutes(minutes),
        Units::Seconds(seconds) => msg::span_seconds(seconds),
    }
}

/// When something comes: "now", "in 4 s", "in 2 min". A part of a second
/// counts as a whole one, so "in 0 s" is never shown.
pub fn in_span(wait: Duration) -> String {
    if wait.is_zero() {
        return msg::in_no_time().to_owned();
    }
    match units(wait.as_secs() + u64::from(wait.subsec_nanos() > 0)) {
        Units::Days(days) => msg::in_days(days),
        Units::Hours(hours) => msg::in_hours(hours),
        Units::Minutes(minutes) => msg::in_minutes(minutes),
        Units::Seconds(seconds) => msg::in_seconds(seconds),
    }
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
    fn a_refusal_of_the_user_names_what_they_refused() {
        let screen = SourceError::NotAllowed(SourceKind::Screen);
        let camera = SourceError::NotAllowed(SourceKind::Camera);
        assert_eq!(source_error_text(&screen), msg::capture_not_allowed_mac());
        assert_eq!(source_error_text(&camera), msg::camera_not_allowed_mac());
        assert_eq!(
            camera_preview_failed(&camera),
            msg::camera_not_allowed_mac()
        );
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
                msg::failed_load_older(),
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
        let text = refused(&msg::failed_kick("Maks"), &error);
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
        let text = video_refused(msg::failed_share_screen(), &source);
        assert_eq!(
            text,
            "Could not share your screen. The system did not start the capture."
        );
        assert!(!text.contains("CreateForMonitor"));
        // The same of a share that ran.
        let VideoError::Source(error) = source else {
            unreachable!("made above");
        };
        assert_eq!(
            share_ended_text(VideoKind::Screen, &ShareEnd::Source(error)).as_deref(),
            Some("Your screen share ended. The system ended the capture.")
        );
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

//! The sentences for what a chat does not do: a text nobody takes, a call
//! that did not succeed, a message that was not delivered.

use parties_core::{ChatError, RequestError};
use parties_proto::text::TextError;

use super::{in_span, request_error_text, transfer_error_text};
use crate::l10n::sentences;
use crate::model::permission_copy::copy_of;
use crate::msg;

/// The sentence for a text the protocol does not take, such as a message.
fn text_error_text(error: &TextError) -> String {
    match error {
        TextError::Empty => msg::text_empty().to_owned(),
        TextError::TooLong { chars, max } => msg::text_too_long(chars, max),
        TextError::TooManyLines { lines, max } => msg::text_too_many_lines(lines, max),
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

#[cfg(test)]
mod tests {
    use core::time::Duration;

    use super::*;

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
}

//! What a message says of itself, in words and signs: the sign of a file,
//! how far a file is on its way and what a press on it does, why a message
//! was not sent. The message list and the composer of the desktop and those
//! of the phone say the same; how it is laid out is theirs.

use super::icon::Icon;
use crate::{
    commands::Command,
    model::{Delivery, FileKind, Message, SystemLine, SystemPart, Transfer, Upload},
    msg,
};

/// How much of a message shows while it is being sent.
pub(crate) const SENDING: f32 = 0.6;

/// The sign of a file, by what the file is. The message list and the
/// composer draw the same sign for the same file: what a file is, is said
/// in one place ([`FileKind::of`]), and which sign that gets, here.
pub(crate) const fn file_icon(kind: FileKind) -> Icon {
    match kind {
        FileKind::Image => Icon::Image,
        FileKind::Audio => Icon::FileAudio,
        FileKind::Video => Icon::FileVideo,
        FileKind::Code => Icon::FileCode,
        FileKind::Archive => Icon::FileArchive,
        FileKind::Text => Icon::FileText,
        FileKind::Other => Icon::File,
    }
}

/// What stands beside the name of a file: its size, and what became of
/// saving it to this device.
pub(crate) fn file_detail(size: &str, download: Transfer) -> String {
    let with = |more: &str| format!("{size} \u{b7} {more}");
    match download {
        Transfer::Idle => size.to_owned(),
        Transfer::Running(percent) => with(&msg::common_percent(percent)),
        Transfer::Done => with(msg::chat_file_here()),
        Transfer::Failed => with(msg::chat_file_not_saved()),
    }
}

/// How far saving a file of a message to this device got.
pub(crate) struct Saving {
    /// [`file_detail`].
    pub(crate) detail: String,
    /// What a press does. `None` once the file is here: nothing is left to
    /// press.
    pub(crate) press: Option<Command>,
    /// What the press is called.
    pub(crate) called: String,
}

impl Saving {
    pub(crate) fn of(id: u64, (name, size): (&str, &str), download: Transfer) -> Self {
        let press = match download {
            Transfer::Idle | Transfer::Failed => Some(Command::DownloadAttachment(id)),
            // A press stops it.
            Transfer::Running(_) => Some(Command::CancelDownload(id)),
            Transfer::Done => None,
        };
        let called = if matches!(download, Transfer::Running(_)) {
            msg::control_stop_download(name)
        } else {
            msg::control_download(name)
        };
        Self {
            detail: file_detail(size, download),
            press,
            called,
        }
    }
}

/// What stands beside the name of a file that is being attached: its size, or
/// how far it is.
pub(crate) fn upload_detail(upload: &Upload) -> String {
    match upload.state {
        Transfer::Idle | Transfer::Done => upload.size.clone(),
        Transfer::Running(percent) => msg::common_percent(percent),
        Transfer::Failed => msg::chat_file_not_sent().to_owned(),
    }
}

/// Why a message was not sent, where the party said so: "Not sent. This
/// channel is in slow mode. You can write again in 4 seconds." `None` for
/// one that was, or is on its way.
pub(crate) fn not_sent(entry: &Message) -> Option<String> {
    (entry.delivery == Delivery::Failed).then(|| {
        if entry.failure.is_empty() {
            msg::chat_not_sent().to_owned()
        } else {
            msg::chat_not_sent_why(&entry.failure)
        }
    })
}

/// A message that is only its files has no row for a text, and no gap for
/// one: its first file stands where the text would.
pub(crate) fn is_worded(entry: &Message) -> bool {
    !entry.text.trim().is_empty() || entry.attachments.is_empty()
}

/// A line the party wrote itself, as one sentence: its parts carry the
/// spaces between them, which are not the same in every language.
pub(crate) fn system_words(line: &SystemLine) -> String {
    let words = line.parts.iter().map(|part| match part {
        SystemPart::Name(words) | SystemPart::Text(words) => words.as_str(),
    });
    words.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_gets_the_sign_of_what_it_is() {
        // The chip of the composer and the card of a message both ask
        // here: an image has the picture sign, never the one of code.
        for name in ["shot.png", "photo.jpg", "dance.gif", "sticker.webp"] {
            assert_eq!(file_icon(FileKind::of(name, "")), Icon::Image, "{name}");
        }
        assert_eq!(file_icon(FileKind::of("main.rs", "")), Icon::FileCode);
        assert_eq!(file_icon(FileKind::of("pack.zip", "")), Icon::FileArchive);
        assert_eq!(file_icon(FileKind::of("notes.txt", "")), Icon::FileText);
        assert_eq!(file_icon(FileKind::of("voice.opus", "")), Icon::FileAudio);
        assert_eq!(file_icon(FileKind::of("clip.mp4", "")), Icon::FileVideo);
        assert_eq!(file_icon(FileKind::of("notes.bin", "")), Icon::File);
    }
}

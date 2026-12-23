//! What a file is, as far as the window tells kinds of files apart.

/// What a file is, as far as the sign beside its name tells kinds apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FileKind {
    Image,
    Audio,
    Video,
    /// Source code, and the formats programs are configured in.
    Code,
    /// Several files packed into one.
    Archive,
    /// Something to read: plain text, a document.
    Text,
    /// Anything else.
    Other,
}

impl FileKind {
    /// What a file is, from its name and from what it is taken for
    /// (`type/subtype`; empty when nobody said).
    ///
    /// A type that names pictures, sound or video decides. Any other type
    /// says that the file is none of those, whatever its name ends in: a
    /// text file called `holiday.png` is no picture. Among the rest, and
    /// for a file of no known type, the ending of the name decides.
    ///
    /// The message list and the composer draw the sign of a file by this
    /// one rule. Both texts are words of somebody else: the kind chooses a
    /// sign and nothing more.
    pub fn of(name: &str, media_type: &str) -> Self {
        let family = media_type.split('/').next().unwrap_or_default();
        match family {
            "image" => return Self::Image,
            "audio" => return Self::Audio,
            "video" => return Self::Video,
            _ => {}
        }
        let typed = !media_type.is_empty() && media_type != "application/octet-stream";
        let named = name
            .rsplit_once('.')
            .map(|(_, ending)| ending.to_ascii_lowercase())
            .map_or(Self::Other, |ending| Self::of_ending(&ending));
        match named {
            Self::Image | Self::Audio | Self::Video if typed => {}
            Self::Other => {}
            kind => return kind,
        }
        match media_type {
            "application/pdf" | "application/rtf" => Self::Text,
            "application/zip"
            | "application/gzip"
            | "application/x-tar"
            | "application/x-7z-compressed"
            | "application/vnd.rar" => Self::Archive,
            "application/json" | "application/xml" => Self::Code,
            _ if family == "text" => Self::Text,
            _ => Self::Other,
        }
    }

    /// What a name that ends in `ending` (in lower case, without the dot)
    /// says the file is.
    fn of_ending(ending: &str) -> Self {
        match ending {
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "avif" | "heic" | "tif"
            | "tiff" | "ico" => Self::Image,
            "mp3" | "wav" | "flac" | "ogg" | "opus" | "m4a" | "aac" => Self::Audio,
            "mp4" | "mkv" | "webm" | "mov" | "avi" => Self::Video,
            "rs" | "c" | "h" | "cc" | "cpp" | "hpp" | "cs" | "go" | "java" | "kt" | "swift"
            | "py" | "rb" | "php" | "lua" | "js" | "jsx" | "ts" | "tsx" | "html" | "css"
            | "sql" | "sh" | "ps1" | "bat" | "json" | "toml" | "yaml" | "yml" | "xml" => Self::Code,
            "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" => Self::Archive,
            "txt" | "md" | "log" | "csv" | "pdf" | "rtf" | "doc" | "docx" | "odt" => Self::Text,
            _ => Self::Other,
        }
    }

    /// A short name for element classes: "image".
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Code => "code",
            Self::Archive => "archive",
            Self::Text => "text",
            Self::Other => "other",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_what_its_name_ends_in_when_nobody_said_what_it_is() {
        for (name, kind) in [
            ("shot.png", FileKind::Image),
            ("photo.jpg", FileKind::Image),
            ("PHOTO.JPEG", FileKind::Image),
            ("dance.gif", FileKind::Image),
            ("sticker.webp", FileKind::Image),
            ("main.rs", FileKind::Code),
            ("capture-1440p60-av1.json", FileKind::Code),
            ("pack.zip", FileKind::Archive),
            ("logs.tar.gz", FileKind::Archive),
            ("notes.txt", FileKind::Text),
            ("callouts-dust.pdf", FileKind::Text),
            ("voice.opus", FileKind::Audio),
            ("clip-0412.mp4", FileKind::Video),
            // No ending, one nobody knows, and a dot that ends the name.
            ("Makefile", FileKind::Other),
            ("notes.bin", FileKind::Other),
            ("png", FileKind::Other),
            ("trailing.", FileKind::Other),
            ("", FileKind::Other),
        ] {
            assert_eq!(FileKind::of(name, ""), kind, "{name}");
            // A type that says nothing says nothing.
            assert_eq!(
                FileKind::of(name, "application/octet-stream"),
                kind,
                "{name}"
            );
        }
    }

    #[test]
    fn what_a_file_is_taken_for_comes_before_its_name() {
        // A picture, sound and video are what the type says they are.
        assert_eq!(FileKind::of("IMG_1234", "image/jpeg"), FileKind::Image);
        assert_eq!(FileKind::of("notes.txt", "image/png"), FileKind::Image);
        assert_eq!(FileKind::of("memo", "audio/ogg"), FileKind::Audio);
        assert_eq!(FileKind::of("memo.zip", "video/mp4"), FileKind::Video);
        // A file of another type is none of those, whatever it is called.
        assert_eq!(FileKind::of("holiday.png", "text/plain"), FileKind::Text);
        assert_eq!(
            FileKind::of("holiday.png", "application/zip"),
            FileKind::Archive
        );
        assert_eq!(
            FileKind::of("song.mp3", "application/x-unknown"),
            FileKind::Other
        );
        // Among the rest the name still tells more than the type does.
        assert_eq!(FileKind::of("main.rs", "text/plain"), FileKind::Code);
        assert_eq!(FileKind::of("pack.zip", "text/plain"), FileKind::Archive);
        assert_eq!(FileKind::of("readme", "text/markdown"), FileKind::Text);
        assert_eq!(FileKind::of("paper", "application/pdf"), FileKind::Text);
        assert_eq!(FileKind::of("data", "application/json"), FileKind::Code);
        // Each kind has a class of its own.
        let mut slugs: Vec<_> = [
            FileKind::Image,
            FileKind::Audio,
            FileKind::Video,
            FileKind::Code,
            FileKind::Archive,
            FileKind::Text,
            FileKind::Other,
        ]
        .map(FileKind::slug)
        .to_vec();
        slugs.sort_unstable();
        slugs.dedup();
        assert_eq!(slugs.len(), 7);
    }
}

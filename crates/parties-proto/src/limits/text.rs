//! The bounds of texts (03 section 9, "Text"; 04 section 7). `crate::text`
//! applies them.

/// The longest chat message in characters, unless the server's settings say
/// otherwise (03 section 9).
pub const DEFAULT_MAX_MESSAGE_CHARS: u32 = 4000;

/// The highest value the server setting for the longest chat message may
/// take, in characters (03 section 9). At four bytes a character such a
/// message still fits a frame with its attachments and reactions.
pub const MAX_MESSAGE_CHARS_CEILING: u32 = 8000;

/// The shortest display name or nickname, in characters after
/// normalisation (03 section 9; 04 section 7).
pub const MIN_DISPLAY_NAME_CHARS: usize = 1;

/// The longest display name or nickname, in characters after normalisation
/// (03 section 9; 04 section 7).
pub const MAX_DISPLAY_NAME_CHARS: usize = 32;

/// The shortest channel, role or server name, in characters (04 section 7).
pub const MIN_NAME_CHARS: usize = 1;

/// The longest channel, role or server name, in characters (04 section 7).
pub const MAX_NAME_CHARS: usize = 64;

/// The longest channel topic, in characters (03 section 9, "Text").
pub const MAX_TOPIC_CHARS: usize = 1024;

/// The longest server description, in characters (03 section 9,
/// "Text").
pub const MAX_DESCRIPTION_CHARS: usize = 1024;

/// The most lines a server description may have (03 section 9, "Text").
pub const MAX_DESCRIPTION_LINES: usize = 32;

/// The longest reason of an administrative request, in characters (03
/// section 9, "Text").
pub const MAX_REASON_CHARS: usize = 512;

/// The longest label of a join code or of an account key, in characters
/// (03 section 9, "Text").
pub const MAX_LABEL_CHARS: usize = 64;

/// The longest search query, in characters (03 section 9, "Text").
pub const MAX_SEARCH_QUERY_CHARS: usize = 256;

/// The longest file name of an attachment, in characters (03 section 9,
/// "Text").
pub const MAX_FILE_NAME_CHARS: usize = 255;

/// The longest media type, in bytes (03 section 9, "Text").
pub const MAX_MEDIA_TYPE_LEN: usize = 127;

/// The longest emoji of a reaction, in bytes (03 section 9, "Text").
pub const MAX_REACTION_EMOJI_LEN: usize = 32;

/// How much of a message a reply shows of the message it answers, in
/// characters (03 section 5.6).
pub const MAX_REPLY_EXCERPT_CHARS: usize = 100;

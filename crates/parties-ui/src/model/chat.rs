//! The chat panel's data: messages, attachments, reactions, system lines.

use super::{Avatar, ChannelId, MessageId, Picture, RoleId, UserId};

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub channel: ChannelId,
    pub name: String,
    pub topic: String,
    pub items: Vec<ChatItem>,
    /// There are messages before the first one listed.
    pub has_older: bool,
    /// The message the composer answers, if any.
    pub replying: Option<ReplyDraft>,
    /// The message the composer edits, if any. Its text is the draft.
    pub editing: Option<MessageId>,
    /// Who is typing in the channel right now, the user aside.
    pub typing: Vec<String>,
    /// The user may pin messages here and delete those of others.
    pub can_moderate: bool,
    /// The message whose menu is open. Never together with another menu.
    pub menu: Option<MessageId>,
    /// The files attached to the message being written.
    pub uploads: Vec<Upload>,
    /// The list that hangs from the header, if one is open: the pinned
    /// messages, or the search.
    pub drawer: Option<ChatDrawer>,
    /// The message a list of the header led to. It is lit in the chat.
    pub highlighted: Option<MessageId>,
}

impl Chat {
    /// A chat as it opens: nothing answered, nothing edited, nobody
    /// typing.
    pub fn new(channel: ChannelId, name: &str, topic: &str, items: Vec<ChatItem>) -> Self {
        Self {
            channel,
            name: name.to_owned(),
            topic: topic.to_owned(),
            items,
            has_older: false,
            replying: None,
            editing: None,
            typing: Vec::new(),
            can_moderate: false,
            menu: None,
            uploads: Vec::new(),
            drawer: None,
            highlighted: None,
        }
    }

    /// The most files one message takes.
    pub const MAX_UPLOADS: usize = 10;

    /// Whether what the composer holds can go out: every attached file
    /// has arrived at the party.
    pub fn uploads_ready(&self) -> bool {
        self.uploads
            .iter()
            .all(|upload| upload.state == Transfer::Done)
    }

    pub fn message(&self, id: MessageId) -> Option<&Message> {
        self.items.iter().find_map(|item| match item {
            ChatItem::Message(entry) if entry.id == id => Some(&**entry),
            _ => None,
        })
    }

    pub fn message_mut(&mut self, id: MessageId) -> Option<&mut Message> {
        self.items.iter_mut().find_map(|item| match item {
            ChatItem::Message(entry) if entry.id == id => Some(&mut **entry),
            _ => None,
        })
    }

    /// Who is typing, as the line under the messages says it. `None` when
    /// nobody is.
    pub fn typing_line(&self) -> Option<String> {
        match self.typing.as_slice() {
            [] => None,
            [one] => Some(format!("{one} is typing\u{2026}")),
            [one, other] => Some(format!("{one} and {other} are typing\u{2026}")),
            _ => Some("Several people are typing\u{2026}".to_owned()),
        }
    }

    /// Whether the user may delete the message `id`: their own, or any
    /// where they moderate.
    pub fn can_delete(&self, id: MessageId) -> bool {
        self.message(id)
            .is_some_and(|message| message.mine || self.can_moderate)
    }
}

/// A list that hangs from the header of a chat.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatDrawer {
    /// The pinned messages of the channel, newest first.
    Pinned(Vec<MessageSummary>),
    Search(ChatSearch),
}

/// The search of a channel: what was asked, and what was found.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ChatSearch {
    /// The text in the search field.
    pub query: String,
    /// What the last search found, newest first. `None` before the first
    /// search.
    pub results: Option<Vec<MessageSummary>>,
}

/// A message as a list of the header shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct MessageSummary {
    pub message: MessageId,
    pub author: String,
    pub avatar: Avatar,
    pub time: String,
    /// The start of its text.
    pub excerpt: String,
}

impl MessageSummary {
    pub fn of(message: &Message) -> Self {
        Self {
            message: message.id,
            author: message.author.clone(),
            avatar: message.avatar.clone(),
            time: message.time.clone(),
            excerpt: message.text.chars().take(ReplyDraft::EXCERPT_MAX).collect(),
        }
    }
}

/// The message the composer answers, as the bar above the composer shows
/// it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyDraft {
    pub message: MessageId,
    pub author: String,
    /// The start of its text.
    pub excerpt: String,
}

impl ReplyDraft {
    /// The most characters of a message the bar quotes.
    pub const EXCERPT_MAX: usize = 120;

    pub fn of(message: &Message) -> Self {
        Self {
            message: message.id,
            author: message.author.clone(),
            excerpt: message.text.chars().take(Self::EXCERPT_MAX).collect(),
        }
    }
}

/// How far a message of the user got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delivery {
    /// The party has it.
    #[default]
    Sent,
    /// On its way.
    Sending,
    /// The party did not take it; the user can try again.
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatItem {
    /// A rule with the day's name.
    DayDivider(String),
    /// Boxed: a message is several times the size of the other rows.
    Message(Box<Message>),
    System(SystemLine),
    /// The rule above the first unread message.
    NewMessages,
}

impl From<Message> for ChatItem {
    fn from(message: Message) -> Self {
        Self::Message(Box::new(message))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub id: MessageId,
    pub author: String,
    pub avatar: Avatar,
    pub time: String,
    pub text: String,
    pub reply_to: Option<ReplyReference>,
    /// The files that came with it, in the order they were attached.
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    /// The user wrote it.
    pub mine: bool,
    /// Its text was changed after it was sent.
    pub edited: bool,
    pub pinned: bool,
    pub delivery: Delivery,
    /// Why the party did not take it, in a sentence, while it is
    /// [`Delivery::Failed`]: "You are sending too fast. Try again in 3
    /// seconds." Empty otherwise.
    pub failure: String,
    /// It mentions the user: by name, through a role, or as everyone. The
    /// list marks such a message.
    pub mentions_me: bool,
}

/// The message a reply answers, shown as one line above it.
#[derive(Clone, Debug, PartialEq)]
pub struct ReplyReference {
    pub author: String,
    pub avatar: Avatar,
    pub excerpt: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Attachment {
    /// A file that is a picture, shown as one where its message is.
    Image {
        /// What a download of it is asked for by.
        id: u64,
        name: String,
        size: String,
        /// The picture, once it is there: a small copy made for the
        /// message, never the file itself. Until then the frame is empty.
        picture: Option<Picture>,
        /// How far saving the file to this device got.
        download: Transfer,
    },
    File {
        /// What a download of it is asked for by.
        id: u64,
        name: String,
        size: String,
        /// How far saving it to this device got.
        download: Transfer,
        /// What the file is, for the sign beside its name.
        kind: FileKind,
        /// It is an image the window shows where its message is once the
        /// user asks for it ([`Command::ShowImage`](crate::Command)): the
        /// card has the action that does. Images are not shown by
        /// themselves then.
        can_show: bool,
    },
}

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

/// How far a file got on its way to the party, or from it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Transfer {
    /// Not asked for.
    #[default]
    Idle,
    /// On its way, this far in percent.
    Running(u8),
    /// All of it arrived.
    Done,
    /// It broke off; it can be asked for again.
    Failed,
}

/// A file attached to the message being written.
#[derive(Clone, Debug, PartialEq)]
pub struct Upload {
    pub id: u64,
    pub name: String,
    /// "1.2 MB".
    pub size: String,
    /// How far the party has it. A message goes out once all of its files
    /// are there.
    pub state: Transfer,
    /// What the file is, for the sign beside its name.
    pub kind: FileKind,
    /// An image: a small copy of it, once one was made of the file on this
    /// device. It stands in the place of the sign.
    pub picture: Option<Picture>,
}

impl Upload {
    /// A file of that name, with the sign its name gives it and no
    /// picture.
    pub fn named(id: u64, name: &str, size: &str, state: Transfer) -> Self {
        Self {
            id,
            name: name.to_owned(),
            size: size.to_owned(),
            state,
            kind: FileKind::of(name, ""),
            picture: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reaction {
    /// The emoji it is: any one emoji.
    pub emoji: String,
    pub count: u32,
    /// The user reacted with it.
    pub mine: bool,
}

impl Reaction {
    /// The two reactions the menu of a message offers without the picker.
    pub const THUMBS_UP: &'static str = "\u{1f44d}";
    pub const FIRE: &'static str = "\u{1f525}";
}

/// A line the party wrote itself, such as "Nadia joined with a join code
/// from Sara".
#[derive(Clone, Debug, PartialEq)]
pub struct SystemLine {
    pub parts: Vec<SystemPart>,
    pub time: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SystemPart {
    /// A name, drawn stronger.
    Name(String),
    Text(String),
}

/// Whether `name` is found by what was typed into a search for people:
/// the name holds the text, whatever the case of either. Letters with a
/// mark are not folded: "e" does not find "é". `typed` is in lower case
/// already ([`str::to_lowercase`]); an empty text finds everybody.
///
/// The member list and the mention picker of the composer search with the
/// same rule.
pub fn name_matches(name: &str, typed: &str) -> bool {
    typed.is_empty() || name.to_lowercase().contains(typed)
}

/// The mention the composer is writing: an `@` and what follows it up to
/// the caret.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionQuery {
    /// Where the `@` is in the text of the composer, in bytes.
    pub start: usize,
    /// What was typed behind it, up to the caret.
    pub text: String,
}

impl MentionQuery {
    /// The most characters behind the `@` that are still a mention being
    /// written: as many as the longest name has.
    pub const MAX_CHARS: usize = 32;

    /// The mention that is being written at `caret` (a place in `text`, in
    /// bytes), if the text there is one: the nearest `@` before the caret
    /// that stands at the start of the text or behind white space, with at
    /// most [`Self::MAX_CHARS`] characters between it and the caret, none
    /// of them a line break, and no white space right behind the `@`.
    pub fn at(text: &str, caret: usize) -> Option<Self> {
        let before = text.get(..caret)?;
        let start = before.rfind('@')?;
        let typed = &before[start + 1..];
        let opens = before[..start]
            .chars()
            .next_back()
            .is_none_or(char::is_whitespace);
        let written = !typed.starts_with(char::is_whitespace)
            && !typed.contains(['\n', '\r'])
            && typed.chars().count() <= Self::MAX_CHARS;
        (opens && written).then(|| Self {
            start,
            text: typed.to_owned(),
        })
    }

    /// Where the query ends in the text of the composer, in bytes.
    pub fn end(&self) -> usize {
        self.start + 1 + self.text.len()
    }

    /// What the composer reads at a mention of `name` that was just put
    /// into its text with [`Self::complete`], which left the caret at
    /// `caret`: the name and the space behind it. A list that holds this
    /// as its query and finds nobody for it is what "this mention is
    /// written" looks like: the composer then asks nothing as the user
    /// types on behind the name.
    pub fn written(name: &str, caret: usize) -> Self {
        let text = format!("{name} ");
        Self {
            start: caret.saturating_sub(text.len() + 1),
            text,
        }
    }

    /// Puts the mention of `name` where the query stands in `draft`:
    /// `@name` and a space take the place of the `@` and what was typed
    /// behind it. Returns the new text and where the caret belongs in it.
    ///
    /// A draft that no longer reads as it did when the query was made
    /// (the user typed on) has the mention put where the same text is
    /// found last, or at its end.
    pub fn complete(&self, draft: &str, name: &str) -> (String, usize) {
        let typed = format!("@{}", self.text);
        let found = draft
            .get(self.start..self.end())
            .filter(|there| *there == typed)
            .map(|_| self.start)
            .or_else(|| draft.rfind(&typed));
        let mention = format!("@{name} ");
        match found {
            Some(start) => {
                // What follows keeps the space it starts with: one space
                // stands between the name and it either way.
                let rest = &draft[start + typed.len()..];
                let rest = rest.strip_prefix(' ').unwrap_or(rest);
                let mut text = String::with_capacity(draft.len() + mention.len());
                text.push_str(&draft[..start]);
                text.push_str(&mention);
                let caret = text.len();
                text.push_str(rest);
                (text, caret)
            }
            None => {
                let mut text = draft.to_owned();
                if !text.is_empty() && !text.ends_with(char::is_whitespace) {
                    text.push(' ');
                }
                text.push_str(&mention);
                let caret = text.len();
                (text, caret)
            }
        }
    }
}

/// Who a mention names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum MentionTarget {
    Member(UserId),
    Role(RoleId),
    /// Everyone who can read the channel.
    Everyone,
}

/// One row of the mention picker.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionRow {
    pub target: MentionTarget,
    /// What the mention reads in the text, without the `@`.
    pub name: String,
    /// The line beside the name: the name a member gave themself when
    /// they go by another one here, "Role", "Everyone in this channel".
    pub detail: String,
    /// The picture of a member; a role and everyone have none.
    pub avatar: Option<Avatar>,
}

/// The list the composer shows while a mention is being written.
#[derive(Clone, Debug, PartialEq)]
pub struct MentionPicker {
    pub query: MentionQuery,
    /// Who the text finds, best first: at most [`Self::MAX_ROWS`]. Empty
    /// when it finds nobody; the list is then not shown.
    pub rows: Vec<MentionRow>,
    /// The row Enter and Tab take, by its place.
    pub selected: usize,
}

impl MentionPicker {
    /// The most rows the list shows.
    pub const MAX_ROWS: usize = 8;

    /// The row Enter and Tab take.
    pub fn chosen(&self) -> Option<&MentionRow> {
        self.rows.get(self.selected)
    }

    /// The place a step up (a negative `by`) or down leads to: past the
    /// last row is the first again, and before the first the last.
    pub fn stepped(&self, by: i32) -> usize {
        let rows = i32::try_from(self.rows.len()).unwrap_or(i32::MAX);
        if rows == 0 {
            return 0;
        }
        let place = i32::try_from(self.selected).unwrap_or(0).min(rows - 1);
        usize::try_from((place + by.signum()).rem_euclid(rows)).unwrap_or(0)
    }
}

/// Puts the best matches of a mention first: names that start with what
/// was typed before names that only hold it, then by name. `typed` is in
/// lower case.
pub fn mention_order(name: &str, typed: &str) -> (bool, String) {
    let lower = name.to_lowercase();
    (!lower.starts_with(typed), lower)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(start: usize, text: &str) -> Option<MentionQuery> {
        Some(MentionQuery {
            start,
            text: text.to_owned(),
        })
    }

    #[test]
    fn a_mention_starts_at_an_at_sign_behind_white_space() {
        assert_eq!(MentionQuery::at("@", 1), query(0, ""));
        assert_eq!(MentionQuery::at("@sa", 3), query(0, "sa"));
        assert_eq!(MentionQuery::at("hi @sa", 6), query(3, "sa"));
        // The caret is what counts, not the end of the text.
        assert_eq!(MentionQuery::at("hi @sara there", 5), query(3, "s"));
        // A name may hold a space.
        assert_eq!(MentionQuery::at("@Mila K", 7), query(0, "Mila K"));
        // The nearest one.
        assert_eq!(MentionQuery::at("@a @b", 5), query(3, "b"));
    }

    #[test]
    fn what_is_no_mention_is_none() {
        assert_eq!(MentionQuery::at("", 0), None);
        assert_eq!(MentionQuery::at("hello", 5), None);
        // An address is not a mention.
        assert_eq!(MentionQuery::at("mail me@home", 12), None);
        // Before the sign, and right behind a space after it.
        assert_eq!(MentionQuery::at("hi @sa", 3), None);
        assert_eq!(MentionQuery::at("@ sa", 4), None);
        // A line break ends it, and so does a text that is too long.
        assert_eq!(MentionQuery::at("@sa\nra", 6), None);
        let long = format!("@{}", "a".repeat(MentionQuery::MAX_CHARS));
        assert!(MentionQuery::at(&long, long.len()).is_some());
        let longer = format!("{long}a");
        assert_eq!(MentionQuery::at(&longer, longer.len()), None);
        // A caret that is nowhere in the text, or inside a character.
        assert_eq!(MentionQuery::at("@sa", 9), None);
        assert_eq!(MentionQuery::at("@é", 2), None);
    }

    #[test]
    fn a_chosen_name_takes_the_place_of_what_was_typed() {
        let typed = MentionQuery::at("hi @sa how", 6).expect("a mention");
        assert_eq!(
            typed.complete("hi @sa how", "Sara"),
            ("hi @Sara how".to_owned(), 9)
        );
        let alone = MentionQuery::at("@", 1).expect("a mention");
        assert_eq!(alone.complete("@", "Nadia K"), ("@Nadia K ".to_owned(), 9));
        // The user typed on meanwhile: the same text is found again.
        assert_eq!(alone.complete("so @", "Sara"), ("so @Sara ".to_owned(), 9));
        // What stands there afterwards is the name, up to the caret.
        assert_eq!(
            MentionQuery::written("Sara", 9),
            MentionQuery::at("so @Sara ", 9).expect("the name")
        );
        // Nothing of it is left: the mention goes to the end.
        assert_eq!(
            typed.complete("other text", "Sara"),
            ("other text @Sara ".to_owned(), 17)
        );
        assert_eq!(typed.complete("", "Sara"), ("@Sara ".to_owned(), 6));
    }

    #[test]
    fn names_are_found_whatever_their_case() {
        assert!(name_matches("Sara", ""));
        assert!(name_matches("Sara", "sa"));
        assert!(name_matches("SARA", "ar"));
        assert!(!name_matches("Sara", "sb"));
        // A mark on a letter is part of the letter.
        assert!(name_matches("Zoé", "zoé"));
        assert!(!name_matches("Zoé", "zoe"));
    }

    #[test]
    fn the_choice_goes_round() {
        let row = |name: &str| MentionRow {
            target: MentionTarget::Everyone,
            name: name.to_owned(),
            detail: String::new(),
            avatar: None,
        };
        let mut picker = MentionPicker {
            query: MentionQuery {
                start: 0,
                text: String::new(),
            },
            rows: vec![row("a"), row("b"), row("c")],
            selected: 0,
        };
        assert_eq!(picker.stepped(1), 1);
        assert_eq!(picker.stepped(-1), 2);
        picker.selected = 2;
        assert_eq!(picker.stepped(1), 0);
        assert_eq!(picker.chosen().map(|row| row.name.as_str()), Some("c"));
        picker.rows.clear();
        assert_eq!(picker.stepped(1), 0);
        assert_eq!(picker.chosen(), None);
    }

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

    #[test]
    fn a_name_that_starts_with_the_text_comes_first() {
        let mut names = vec!["Lisa", "Sara", "sam", "Isak"];
        names.sort_by_key(|name| mention_order(name, "sa"));
        assert_eq!(names, ["sam", "Sara", "Isak", "Lisa"]);
    }
}

//! Headless tests of long file names: in the file card of a message, in
//! the line under a picture and in the chip of the composer a name that
//! does not fit is cut in its middle and keeps its ending, and nothing
//! runs out of its box.

mod common;

use common::Harness;
use parties_ui::model::{
    Attachment, ChatItem, FileKind, Message, MessageId, ShellState, Transfer, Upload,
};

/// What stands where a name was cut.
const ELLIPSIS: char = '\u{2026}';

/// The characters each place has room for.
const CARD_ROOM: usize = 26;
const CHIP_ROOM: usize = 24;
/// The line under a picture is shared with the size of the file: the name
/// gets what the size leaves of this many characters, four characters of
/// the size taking the room of three of the name.
const CAPTION_ROOM: usize = 30;

/// A name of `length` characters that ends in `ending`. Its stem is made
/// of `alphabet`, over and over.
fn named(length: usize, alphabet: &str, ending: &str) -> String {
    let stem = length - ending.chars().count();
    let mut name: String = alphabet.chars().cycle().take(stem).collect();
    name.push_str(ending);
    assert_eq!(name.chars().count(), length);
    name
}

/// The names the three places are tried with: 20, 60 and 200 characters,
/// with and without an extension, in one-byte and in multi-byte characters.
fn names() -> Vec<String> {
    let mut names = Vec::new();
    for length in [20, 60, 200] {
        for ending in [".png", ".tar.gz", ""] {
            // Latin, one byte a character.
            names.push(named(length, "report-final-draft_", ending));
            // Cyrillic, two bytes a character.
            names.push(named(
                length,
                "\u{437}\u{432}\u{456}\u{442}-\u{437}\u{430}-\u{440}\u{456}\u{43a}_",
                ending,
            ));
            // Latin with marks of their own, and a combining one.
            names.push(named(length, "\u{e9}t\u{e9}-\u{fc}ber-a\u{308}_", ending));
        }
    }
    names
}

/// Wide names: East Asian characters (three bytes, two places each) and
/// emoji (four bytes, two places each).
fn wide_names() -> Vec<String> {
    let mut names = Vec::new();
    for length in [20, 60, 200] {
        for ending in [".png", ""] {
            names.push(named(
                length,
                "\u{5199}\u{771f}\u{306e}\u{30d5}\u{30a1}\u{30a4}\u{30eb}",
                ending,
            ));
            names.push(named(length, "\u{1F389}\u{1F4F7}", ending));
        }
    }
    names
}

/// The room a text takes, in characters of ordinary width: the wide ones
/// of East Asian scripts and emoji take two, a combining mark none.
fn room_of(said: &str) -> usize {
    said.chars()
        .map(|character| match character as u32 {
            0x0300..=0x036F => 0,
            0x2E80..=0xA4CF | 0x1F300..=0x1FAFF => 2,
            _ => 1,
        })
        .sum()
}

/// The chat of the fixture with one message, which carries `files`, and
/// with `uploads` in the composer.
fn with_files(shell: &Harness, files: Vec<Attachment>, uploads: Vec<Upload>) -> ShellState {
    let mut state = shell.model.snapshot();
    // The first message of the fixture, or the one an earlier call made
    // of it.
    let mut message: Message = state
        .chat
        .message(MessageId(1))
        .or_else(|| state.chat.message(MessageId(60)))
        .expect("the fixture has a first message")
        .clone();
    message.id = MessageId(60);
    message.attachments = files;
    state.chat.items = vec![ChatItem::from(message)];
    state.chat.uploads = uploads;
    state
}

fn card(id: u64, name: &str) -> Attachment {
    Attachment::File {
        id,
        name: name.to_owned(),
        size: "2.1 KB".to_owned(),
        download: Transfer::Idle,
        kind: FileKind::of(name, ""),
        can_show: false,
    }
}

fn image(id: u64, name: &str, download: Transfer) -> Attachment {
    Attachment::Image {
        id,
        name: name.to_owned(),
        size: "12.4 MB".to_owned(),
        picture: None,
        download,
    }
}

/// Asserts that `shown`, what a place shows of `name`, is the name whole
/// when it fits `room`, and else its beginning and its ending around one
/// ellipsis, in no more than `room` characters, with the extension whole.
fn assert_cut(shown: &str, name: &str, room: usize, place: &str) {
    if room_of(name) <= room {
        assert_eq!(shown, name, "{place}: a name that fits is whole");
        return;
    }
    assert!(
        room_of(shown) <= room,
        "{place}: {shown} takes {} of {room}",
        room_of(shown)
    );
    let parts: Vec<&str> = shown.split(ELLIPSIS).collect();
    let [beginning, ending] = parts[..] else {
        panic!("{place}: one ellipsis in {shown}");
    };
    // Both are whole characters of the name: a cut inside a character
    // would not be text at all, and one that left other characters would
    // not be the name.
    assert!(name.starts_with(beginning), "{place}: {shown} of {name}");
    assert!(name.ends_with(ending), "{place}: {shown} of {name}");
    assert!(!beginning.is_empty(), "{place}: {shown} keeps a beginning");
    // The ending is there, and the extension with it.
    let extension = name
        .rfind('.')
        .map(|dot| &name[dot..])
        .filter(|ending| ending.len() <= 5);
    match extension {
        Some(extension) => assert!(shown.ends_with(extension), "{place}: {shown}"),
        None => assert!(!ending.is_empty(), "{place}: {shown} keeps an ending"),
    }
    // A mark stays with the character it changes.
    assert!(!ending.starts_with('\u{308}'), "{place}: {shown}");
}

/// Asserts that the box of `inner` lies inside the box of `outer`.
fn assert_inside(shell: &mut Harness, inner: &str, outer: &str) {
    let (inner_box, outer_box) = (shell.bounds(inner), shell.bounds(outer));
    assert!(
        inner_box.0 >= outer_box.0 - 0.01
            && inner_box.0 + inner_box.2 <= outer_box.0 + outer_box.2 + 0.01,
        "{inner} {inner_box:?} runs out of {outer} {outer_box:?}"
    );
    assert!(
        inner_box.1 >= outer_box.1 - 0.01
            && inner_box.1 + inner_box.3 <= outer_box.1 + outer_box.3 + 0.01,
        "{inner} {inner_box:?} runs out of {outer} {outer_box:?}"
    );
}

#[test]
fn a_long_name_is_cut_in_the_middle_of_its_file_card() {
    let mut shell = Harness::new();
    for name in names().into_iter().chain(wide_names()) {
        let state = with_files(&shell, vec![card(601, &name)], Vec::new());
        shell.model.apply(state);
        shell.pass();
        let shown = shell.text("attachment-601-name");
        assert_cut(&shown, &name, CARD_ROOM, "the card");
        // The card is as wide as ever, and its name, its sign and its
        // button are inside it.
        assert_eq!(shell.bounds("attachment-601").2, 340.0, "{name}");
        assert_inside(&mut shell, "attachment-601-name", "attachment-601");
        assert_inside(&mut shell, "attachment-601-download", "attachment-601");
        let (text, button) = (
            shell.bounds("attachment-601-name"),
            shell.bounds("attachment-601-download"),
        );
        assert!(
            text.0 + text.2 <= button.0,
            "{shown}: the name ends before the button"
        );
    }
}

#[test]
fn a_cut_name_of_ordinary_letters_is_not_cut_a_second_time() {
    // The room of each place is counted in characters, and the toolkit
    // keeps the text inside its box whatever it measures: a name it has to
    // hold back is as wide as the room it has. For names of ordinary
    // letters the count is right: the text is narrower than its room, so
    // nothing but the middle is cut and the ending shows. The widths are
    // those of the system's sans-serif, which the window draws with until
    // its own fonts are bundled: the test holds the rooms to that font.
    let mut shell = Harness::new();
    let ordinary = [
        named(200, "report-final-draft_", ".png"),
        named(60, "Screenshot 2026-11-16 at 14.23.55 ", ".jpeg"),
        named(60, "IMG_20261116_142355_", ".JPG"),
        named(200, "QUARTERLY-REPORT-", ""),
        named(60, "0123456789", ".tar.gz"),
    ];
    for name in ordinary {
        for download in [
            Transfer::Idle,
            Transfer::Running(45),
            Transfer::Done,
            Transfer::Failed,
        ] {
            let state = with_files(&shell, vec![image(602, &name, download)], Vec::new());
            shell.model.apply(state);
            shell.pass();
            // The line under the picture: the size follows the name and
            // ends before the line does, so the name was not held back.
            let (caption, detail) = (
                shell.bounds("attachment-602-caption"),
                shell.bounds("attachment-602-detail"),
            );
            assert!(
                detail.0 + detail.2 < caption.0 + caption.2,
                "{name}, {download:?}: the size ends inside the line"
            );
        }
        let state = with_files(
            &shell,
            vec![card(601, &name)],
            vec![Upload::named(1, &name, "1.0 KB", Transfer::Done)],
        );
        shell.model.apply(state);
        shell.pass();

        // The card: the line of the name ends 10 px before the button,
        // and the name ends before its line does.
        let (text, button) = (
            shell.bounds("attachment-601-name"),
            shell.bounds("attachment-601-download"),
        );
        assert!(
            text.0 + text.2 < button.0 - 10.0,
            "{name}: {} px of name in the card",
            text.2
        );

        // The chip: narrower than the widest a chip gets.
        assert!(shell.bounds("upload-1").2 < 320.0, "{name}");
    }
}

#[test]
fn a_long_name_is_cut_in_the_line_under_a_picture() {
    let mut shell = Harness::new();
    for (download, detail) in [
        (Transfer::Idle, "12.4 MB"),
        (Transfer::Running(45), "12.4 MB \u{b7} 45%"),
        (Transfer::Done, "12.4 MB \u{b7} on this device"),
        (Transfer::Failed, "12.4 MB \u{b7} not saved"),
    ] {
        // What the size beside the name leaves, and never less than ten.
        let room = CAPTION_ROOM
            .saturating_sub(detail.chars().count() * 3 / 4)
            .max(10);
        for name in names().into_iter().chain(wide_names()) {
            let state = with_files(&shell, vec![image(602, &name, download)], Vec::new());
            shell.model.apply(state);
            shell.pass();
            let shown = shell.text("attachment-602-name");
            assert_cut(&shown, &name, room, "the line under a picture");
            assert_eq!(shell.text("attachment-602-detail"), detail);
            // The line is as wide as the picture, and what stands on it is
            // inside it.
            let (frame, caption) = (
                shell.bounds("attachment-602"),
                shell.bounds("attachment-602-caption"),
            );
            assert_eq!((caption.0, caption.2), (frame.0, frame.2), "{name}");
            assert_inside(&mut shell, "attachment-602-name", "attachment-602-caption");
            assert_inside(
                &mut shell,
                "attachment-602-detail",
                "attachment-602-caption",
            );
            // The size stands behind the name, not under it or over it.
            let (text, size) = (
                shell.bounds("attachment-602-name"),
                shell.bounds("attachment-602-detail"),
            );
            assert!(text.0 + text.2 <= size.0, "{shown} and its size");
        }
    }
}

#[test]
fn a_long_name_is_cut_in_the_chip_of_the_composer() {
    let mut shell = Harness::new();
    let short = Upload::named(1, "a.png", "1.0 KB", Transfer::Done);
    let state = with_files(&shell, Vec::new(), vec![short]);
    shell.model.apply(state);
    shell.pass();
    let small = shell.bounds("upload-1");

    for name in names().into_iter().chain(wide_names()) {
        for transfer in [Transfer::Done, Transfer::Running(45), Transfer::Failed] {
            let upload = Upload::named(1, &name, "12.4 MB", transfer);
            let state = with_files(&shell, Vec::new(), vec![upload]);
            shell.model.apply(state);
            shell.pass();
            let shown = shell.text("upload-1-name");
            assert_cut(&shown, &name, CHIP_ROOM, "the chip");
            // The chip is as high as ever, starts where it started, and
            // gets no wider than 320 px whatever its name is made of.
            let chip = shell.bounds("upload-1");
            assert_eq!((chip.0, chip.1, chip.3), (small.0, small.1, small.3));
            assert!(chip.2 <= 320.0, "{shown}: a chip of {} px", chip.2);
            // Its name, what became of the file and the cross are inside
            // it, in that order.
            for part in ["upload-1-name", "upload-1-detail", "upload-1-remove"] {
                assert_inside(&mut shell, part, "upload-1");
            }
            let (text, detail, cross) = (
                shell.bounds("upload-1-name"),
                shell.bounds("upload-1-detail"),
                shell.bounds("upload-1-remove"),
            );
            assert!(text.0 + text.2 <= detail.0 && detail.0 + detail.2 <= cross.0);
            // The chip is inside the composer's width.
            assert_inside(&mut shell, "upload-1", "composer-uploads");
        }
    }
}

#[test]
fn a_short_name_stands_as_it_did() {
    // The files of the fixture, and names of 20 characters: nothing is
    // cut, and the chip is as wide as its name makes it.
    let mut shell = Harness::new();
    let name = named(20, "report-final-draft_", ".png");
    let state = with_files(
        &shell,
        vec![card(601, &name), image(602, &name, Transfer::Idle)],
        vec![Upload::named(1, &name, "1.0 KB", Transfer::Done)],
    );
    shell.model.apply(state);
    shell.pass();
    for place in [
        "attachment-601-name",
        "attachment-602-name",
        "upload-1-name",
    ] {
        assert_eq!(shell.text(place), name, "{place}");
    }
    let wide = shell.bounds("upload-1").2;

    let state = with_files(
        &shell,
        Vec::new(),
        vec![Upload::named(1, "a.png", "1.0 KB", Transfer::Done)],
    );
    shell.model.apply(state);
    shell.pass();
    assert!(shell.bounds("upload-1").2 < wide - 50.0);
}

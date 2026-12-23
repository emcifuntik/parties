//! Headless tests of long file names: in the file card of a message, in
//! the line under a picture and in the chip of the composer a name that
//! does not fit is cut in its middle and keeps its ending, nothing runs
//! out of its box, and a pointer that rests on a cut name is told all of it.

mod common;

use std::time::{Duration, Instant};

use common::{HEIGHT, Harness, WIDTH};
use lurq::layout::quad::QuadContent;
use parties_ui::model::{
    Attachment, ChatItem, FileKind, Message, MessageId, ShellState, Transfer, Upload,
};

/// What stands where a name was cut.
const ELLIPSIS: char = '\u{2026}';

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

/// What the window draws of the text `id`: the letters on the screen,
/// which are fewer than the text has where it was cut.
fn drawn(shell: &mut Harness, id: &str) -> String {
    let (x, y, _, _) = shell.bounds(id);
    shell
        .quads()
        .iter()
        .find_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } if (quad.x, quad.y) == (x, y) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("nothing is drawn of {id}"))
        .to_string()
}

/// Asserts that `shown`, what a place shows of `name`, is the name whole or
/// its beginning and its ending around one ellipsis; a name of 60
/// characters or more fits nowhere. The letters of the extension are there
/// whatever the name is made of, and its dot unless the letters are of the
/// widest.
fn assert_cut(shown: &str, name: &str, place: &str) {
    if shown == name {
        assert!(name.chars().count() < 60, "{place}: {name} is not cut");
        return;
    }
    let parts: Vec<&str> = shown.split(ELLIPSIS).collect();
    let [beginning, ending] = parts[..] else {
        panic!("{place}: one ellipsis in {shown}");
    };
    assert!(name.starts_with(beginning), "{place}: {shown} of {name}");
    assert!(name.ends_with(ending), "{place}: {shown} of {name}");
    assert!(!beginning.is_empty(), "{place}: {shown} keeps a beginning");
    let widest = name
        .chars()
        .any(|letter| !letter.is_ascii() || letter == 'W');
    let extension = name
        .rfind('.')
        .map(|dot| &name[dot + usize::from(widest)..])
        .filter(|extension| extension.len() <= 5);
    match extension {
        Some(extension) => assert!(ending.ends_with(extension), "{place}: {shown}"),
        None => assert!(!ending.is_empty(), "{place}: {shown} keeps an ending"),
    }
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
        let shown = drawn(&mut shell, "attachment-601-name");
        assert_cut(&shown, &name, "the card");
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
fn the_extension_shows_beside_the_longest_that_stands_there() {
    // The toolkit cuts a name in half and knows nothing of its extension:
    // each place leaves the name the room for one, also beside the most
    // that is said of a file, in the widest digits and capitals.
    let mut shell = Harness::new();
    for name in [
        named(60, "Screenshot 2026-11-16 at 14.23.55 ", ".jpeg"),
        named(60, "WWMMWWMM", ".JPEG"),
        named(200, "QUARTERLY-REPORT-", ".WEBP"),
        named(60, "0123456789", ".docx"),
    ] {
        for download in [Transfer::Running(100), Transfer::Done, Transfer::Failed] {
            let mut picture = image(602, &name, download);
            if let Attachment::Image { size, .. } = &mut picture {
                *size = "1000.4 MB".to_owned();
            }
            let upload = Upload::named(1, &name, "1000.4 MB", Transfer::Done);
            let state = with_files(&shell, vec![card(601, &name), picture], vec![upload]);
            shell.model.apply(state);
            shell.pass();
            for place in [
                "attachment-601-name",
                "attachment-602-name",
                "upload-1-name",
            ] {
                assert_cut(&drawn(&mut shell, place), &name, place);
            }
        }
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
        for name in names().into_iter().chain(wide_names()) {
            let state = with_files(&shell, vec![image(602, &name, download)], Vec::new());
            shell.model.apply(state);
            shell.pass();
            let shown = drawn(&mut shell, "attachment-602-name");
            assert_cut(&shown, &name, "the line under a picture");
            assert_eq!(drawn(&mut shell, "attachment-602-detail"), detail);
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
            // The size stands behind the name. What became of the file may
            // leave a name of wide letters no room there: it stands under it.
            let (text, size) = (
                shell.bounds("attachment-602-name"),
                shell.bounds("attachment-602-detail"),
            );
            let behind = text.0 + text.2 <= size.0;
            let under = text.0 == size.0 && text.1 + text.3 <= size.1;
            assert!(
                behind || (under && download != Transfer::Idle),
                "{shown} {text:?} and its size {size:?}"
            );
        }
    }
}

#[test]
fn a_detail_that_leaves_the_name_no_room_goes_under_it() {
    let mut shell = Harness::new();
    let long = named(60, "Screenshot 2026-11-16 at 14.23.55 ", ".jpeg");
    let mut caption = |name: &str, size: &str| {
        let mut picture = image(602, name, Transfer::Done);
        if let Attachment::Image { size: shown, .. } = &mut picture {
            *shown = size.to_owned();
        }
        let state = with_files(&shell, vec![picture], Vec::new());
        shell.model.apply(state);
        shell.pass();
        assert_cut(
            &drawn(&mut shell, "attachment-602-name"),
            name,
            "the caption",
        );
        for part in ["attachment-602-name", "attachment-602-detail"] {
            assert_inside(&mut shell, part, "attachment-602-caption");
        }
        let line = shell.bounds("attachment-602-caption");
        assert_eq!(line.2, shell.bounds("attachment-602").2);
        (
            shell.bounds("attachment-602-name"),
            shell.bounds("attachment-602-detail"),
        )
    };
    // With room for both they stand on one line, a long name cut.
    let (text, detail) = caption(&long, "1 KB");
    assert!(text.0 + text.2 <= detail.0);
    assert!(detail.1 < text.1 + text.3 && text.1 < detail.1 + detail.3);
    // Beside the most that is said of a file the extension has no room: the
    // detail starts under the start of the name, which has the line alone.
    let beside = text.2;
    let (text, detail) = caption(&long, "1000.4 MB");
    assert_eq!(text.0, detail.0);
    assert!(text.1 + text.3 <= detail.1, "{text:?} above {detail:?}");
    assert!(text.2 > beside, "{} px, not {beside}", text.2);
    // A name that is short enough stays beside the same detail.
    let (text, detail) = caption("a.png", "1000.4 MB");
    assert!(text.0 + text.2 <= detail.0);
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
            let shown = drawn(&mut shell, "upload-1-name");
            assert_cut(&shown, &name, "the chip");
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
    // Names of 12 characters: nothing is cut, and the chip is as wide as
    // its name makes it.
    let mut shell = Harness::new();
    let name = named(12, "report-final-draft_", ".png");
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
        assert_eq!(drawn(&mut shell, place), name, "{place}");
    }
    let wide = shell.bounds("upload-1").2;

    let state = with_files(
        &shell,
        Vec::new(),
        vec![Upload::named(1, "a.png", "1.0 KB", Transfer::Done)],
    );
    shell.model.apply(state);
    shell.pass();
    assert!(shell.bounds("upload-1").2 < wide - 30.0);
}

/// The pointer comes to rest on the middle of `id` for a second.
fn rest_on(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    shell.tree.mouse_move(1.0, 1.0);
    shell.pass();
    shell.tree.mouse_move(x + width / 2.0, y + height / 2.0);
    shell.pass();
    shell
        .tree
        .tick_timers_at(Instant::now() + Duration::from_secs(1));
    shell.pass();
    shell.pass();
}

#[test]
fn a_pointer_that_rests_on_a_cut_name_is_told_all_of_it() {
    let mut shell = Harness::new();
    let places = [
        "attachment-601-name",
        "attachment-602-name",
        "upload-1-name",
    ];
    let files = |shell: &Harness, name: &str| {
        with_files(
            shell,
            vec![card(601, name), image(602, name, Transfer::Idle)],
            vec![Upload::named(1, name, "1.0 KB", Transfer::Done)],
        )
    };
    for name in [
        named(60, "Screenshot 2026-11-16 at 14.23.55 ", ".jpeg"),
        // Not one place to wrap at.
        named(200, "0123456789", ".png"),
    ] {
        let state = files(&shell, &name);
        shell.model.apply(state);
        shell.pass();
        for place in places {
            let whole = format!("{place}-whole");
            assert!(!shell.exists(&whole), "{place}: nobody asked");
            rest_on(&mut shell, place);
            let (x, y, width, height) = shell.bounds(&whole);
            assert!(
                x >= 0.0 && y >= 0.0 && x + width <= WIDTH as f32 && y + height <= HEIGHT as f32,
                "{place}: all of it is in the window"
            );
            // Every letter is on the screen, in as many lines as it takes.
            let said: String = shell
                .quads()
                .iter()
                .filter(|quad| quad.x >= x && quad.x < x + width)
                .filter(|quad| quad.y >= y && quad.y < y + height)
                .filter_map(|quad| match &quad.content {
                    QuadContent::Text { text, .. } => Some(text.to_string()),
                    _ => None,
                })
                .collect();
            assert!(said.contains(&name), "{place}: {said}");
            // It goes with the pointer.
            shell.tree.mouse_move(1.0, 1.0);
            shell.pass();
            shell
                .tree
                .tick_timers_at(Instant::now() + Duration::from_secs(2));
            shell.pass();
            assert!(!shell.exists(&whole), "{place}");
        }
    }

    // A name that is whole already says no more.
    let state = files(&shell, "a.png");
    shell.model.apply(state);
    shell.pass();
    for place in places {
        rest_on(&mut shell, place);
        assert!(!shell.exists(&format!("{place}-whole")), "{place}");
    }
}

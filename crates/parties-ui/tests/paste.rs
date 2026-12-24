//! Headless tests of pasting into the chat: with the keys a person uses and
//! a clipboard of the test's own. The clipboard of the computer is never
//! read: every window here is given another one.

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::Harness;
use lurq::app::ClipboardReader;
use lurq::app::events::{ClipboardContent, ClipboardImage};
use lurq::app::synthetic_input::{SyntheticInput, SyntheticModifiers, apply};
use parties_ui::{
    Command,
    fixtures::ATTACHMENT_SCOREBOARD,
    model::{MessageId, ShellState},
};

/// What the test put on the clipboard, and how often somebody read it.
struct Clipboard {
    holds: ClipboardContent,
    reads: AtomicUsize,
}

impl ClipboardReader for Clipboard {
    fn read_text(&self) -> Option<String> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.holds.text_content().map(str::to_owned)
    }

    fn read(&self) -> Option<ClipboardContent> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        Some(self.holds.clone())
    }
}

/// The window on the chat with an empty draft and no file attached, beside
/// a clipboard that holds `holds`.
fn window(holds: ClipboardContent) -> (Harness, Arc<Clipboard>) {
    let mut shell = Harness::new();
    let uploads = state(&shell).chat.uploads;
    for upload in uploads {
        shell.model.dispatch(Command::RemoveUpload(upload.id));
    }
    shell.model.draft_signal().set(String::new());
    let clipboard = Arc::new(Clipboard {
        holds,
        reads: AtomicUsize::new(0),
    });
    let reader: Arc<dyn ClipboardReader> = Arc::clone(&clipboard) as _;
    shell.tree.set_clipboard_reader(Some(reader));
    shell.pass();
    (shell, clipboard)
}

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

fn attached(shell: &Harness) -> Vec<String> {
    let uploads = state(shell).chat.uploads;
    uploads.into_iter().map(|upload| upload.name).collect()
}

/// Ctrl+V, or Cmd+V where that is the key.
fn paste(shell: &mut Harness) {
    let apple = cfg!(target_os = "macos");
    let (key, code) = ("v".to_owned(), "KeyV".to_owned());
    shell
        .tree
        .key_down_with_meta(key.clone(), code.clone(), false, !apple, false, apple);
    shell
        .tree
        .key_up_with_meta(key, code, false, !apple, false, apple);
    shell.pass();
}

fn files() -> ClipboardContent {
    let files: Vec<PathBuf> = vec!["one.txt".into(), "two.png".into()];
    ClipboardContent::files(files)
}

fn picture() -> ClipboardContent {
    let pixels = vec![200; 4 * 3 * 2];
    ClipboardContent::image(ClipboardImage::from_rgba(3, 2, pixels).expect("a picture"))
}

/// Takes the keyboard from the field, as a press on the name of the channel
/// does.
fn leave_the_field(shell: &mut Harness) {
    shell.click("chat-title");
    assert_eq!(shell.focused(), None);
}

#[test]
fn files_and_a_picture_are_attached_and_the_text_is_left_as_it_is() {
    let (mut shell, _) = window(files().with_text("one.txt two.png"));
    shell.model.draft_signal().set("so far".to_owned());
    paste(&mut shell);
    assert_eq!(attached(&shell), ["one.txt", "two.png"]);
    assert_eq!(state(&shell).draft, "so far");
    // It is not sent by itself, and the sentence goes on.
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));

    for holds in [picture(), picture().with_text("https://example.org/a.png")] {
        let (mut shell, _) = window(holds);
        paste(&mut shell);
        assert_eq!(attached(&shell).len(), 1);
        assert_eq!(state(&shell).draft, "");
    }
}

#[test]
fn a_text_with_a_picture_of_itself_is_pasted_as_a_text() {
    let (mut shell, _) = window(picture().with_text("a\tb"));
    paste(&mut shell);
    assert_eq!(state(&shell).draft, "a\tb");
    assert!(attached(&shell).is_empty());
}

#[test]
fn a_paste_with_no_field_in_use_goes_to_the_composer() {
    let (mut shell, clipboard) = window(picture());
    leave_the_field(&mut shell);
    paste(&mut shell);
    assert_eq!(attached(&shell).len(), 1);
    assert_eq!(shell.focused().as_deref(), Some("composer-input"));
    assert_eq!(clipboard.reads.load(Ordering::Relaxed), 1);

    // A text too, and it is pasted once.
    let (mut shell, _) = window(ClipboardContent::text("hello"));
    leave_the_field(&mut shell);
    paste(&mut shell);
    assert_eq!(state(&shell).draft, "hello");

    // Also while a button has the keyboard, which no paste is for.
    let (mut shell, _) = window(files());
    shell.key("Tab");
    assert_ne!(shell.focused().as_deref(), Some("composer-input"));
    assert!(shell.focused().is_some());
    paste(&mut shell);
    assert_eq!(attached(&shell), ["one.txt", "two.png"]);
}

#[test]
fn another_field_keeps_its_paste() {
    let (mut shell, _) = window(files().with_text("one.txt"));
    shell.model.dispatch(Command::ToggleSearch);
    shell.pass();
    shell.click("chat-search-input");
    paste(&mut shell);
    assert_eq!(shell.model.chat_search_signal().get(), "one.txt");
    assert!(attached(&shell).is_empty());
}

/// What lies over the chat, and how it comes there.
type Cover = (&'static str, fn(&mut Harness));

#[test]
fn nothing_is_pasted_under_what_covers_the_chat() {
    let covers: [Cover; 4] = [
        ("a dialog", |shell| {
            shell
                .model
                .dispatch(Command::AskCreateChannel { voice: false });
        }),
        ("the viewer", |shell| {
            shell
                .model
                .dispatch(Command::OpenPicture(ATTACHMENT_SCOREBOARD));
        }),
        ("a menu", |shell| {
            let message = first_message(shell);
            shell.model.dispatch(Command::OpenMessageMenu(message));
        }),
        ("another view", |shell| {
            let settings = parties_ui::model::View::Settings;
            shell.model.dispatch(Command::ShowView(settings));
        }),
    ];
    for (what, cover) in covers {
        let (mut shell, clipboard) = window(picture());
        leave_the_field(&mut shell);
        cover(&mut shell);
        shell.pass();
        shell.pass();
        // A dialog may have a field of its own, whose paste is its own.
        let reads = usize::from(what == "a dialog");
        paste(&mut shell);
        assert!(attached(&shell).is_empty(), "{what}");
        assert_eq!(clipboard.reads.load(Ordering::Relaxed), reads, "{what}");
    }
}

fn first_message(shell: &Harness) -> MessageId {
    let items = state(shell).chat.items;
    items
        .iter()
        .find_map(|item| match item {
            parties_ui::model::ChatItem::Message(message) => Some(message.id),
            _ => None,
        })
        .expect("a message")
}

#[test]
fn a_driven_window_is_given_its_paste_and_reads_no_clipboard() {
    // What the toolkit's MCP interface does with `paste`.
    let (mut shell, clipboard) = window(picture());
    apply(&mut shell.tree, &SyntheticInput::paste(files()));
    shell.pass();
    assert_eq!(attached(&shell), ["one.txt", "two.png"]);

    // And with the keys: they read nothing, with the caret in the field
    // and without.
    let apple = cfg!(target_os = "macos");
    let keys = SyntheticInput::key_down("v").with_modifiers(SyntheticModifiers {
        ctrl: !apple,
        meta: apple,
        ..SyntheticModifiers::default()
    });
    apply(&mut shell.tree, &keys);
    leave_the_field(&mut shell);
    apply(&mut shell.tree, &keys);
    shell.pass();
    assert_eq!(attached(&shell).len(), 2);
    assert_eq!(clipboard.reads.load(Ordering::Relaxed), 0);
}

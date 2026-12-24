//! The clipboard a host gives the window: what the fields copy goes to it,
//! and it is read when the user pastes and at no other time.

#![cfg(feature = "window")]

use std::sync::{Arc, Mutex};

use lurq::app::{App, Tree};
use parties_ui::{
    ShellModel,
    fixtures::{self, Pictures},
    window::{self, Clipboard, EditCommand, Host, StartOptions, shortcut},
};

#[derive(Default)]
struct OfPhone {
    text: Mutex<Option<String>>,
    reads: Mutex<u32>,
}

impl Clipboard for OfPhone {
    fn write(&self, text: &str) -> bool {
        *self.text.lock().unwrap() = Some(text.to_owned());
        true
    }

    fn read(&self) -> Option<String> {
        *self.reads.lock().unwrap() += 1;
        self.text.lock().unwrap().clone()
    }
}

impl OfPhone {
    fn reads(&self) -> u32 {
        *self.reads.lock().unwrap()
    }
}

/// The join dialog, whose field has the caret as it opens.
fn window(clipboard: &Arc<OfPhone>) -> (App, Tree, ShellModel, Host) {
    let model = ShellModel::new(fixtures::glass_join(&Pictures::none()));
    model.join_code_dialog_signal().set("first".to_owned());
    let options = StartOptions {
        clipboard: Some(Arc::clone(clipboard) as Arc<dyn Clipboard>),
        ..StartOptions::default()
    };
    let (mut app, mut tree, host) = window::mounted(&model, &options);
    tree.pass_headless(&mut app);
    (app, tree, model, host.expect("the window has a host"))
}

#[test]
fn the_fields_cut_and_paste_with_the_clipboard_of_the_host() {
    let clipboard = Arc::new(OfPhone::default());
    let (mut app, mut tree, model, _host) = window(&clipboard);
    assert!(tree.keyboard_edit(EditCommand::SelectAll));
    assert!(tree.keyboard_edit(EditCommand::Cut));
    tree.pass_headless(&mut app);
    assert_eq!(clipboard.text.lock().unwrap().as_deref(), Some("first"));
    assert_eq!(model.join_code_dialog_signal().get(), "");
    assert_eq!(clipboard.reads(), 0, "nothing was pasted yet");

    clipboard.write("second");
    assert!(tree.keyboard_edit(EditCommand::Paste));
    tree.pass_headless(&mut app);
    assert_eq!(model.join_code_dialog_signal().get(), "second");
    assert_eq!(clipboard.reads(), 1, "once for a paste");
}

#[test]
fn a_clipboard_without_a_text_pastes_nothing() {
    let clipboard = Arc::new(OfPhone::default());
    let (mut app, mut tree, model, _host) = window(&clipboard);
    tree.keyboard_edit(EditCommand::Paste);
    tree.pass_headless(&mut app);
    assert_eq!(model.join_code_dialog_signal().get(), "first");
    assert_eq!(clipboard.reads(), 1);
}

/// On Android the keys of the commands never reach the toolkit as such: the
/// host runs them, from another thread.
#[test]
fn the_host_edits_the_field_that_has_the_focus() {
    let clipboard = Arc::new(OfPhone::default());
    let (mut app, mut tree, model, host) = window(&clipboard);
    let mut runs = |commands: &[EditCommand]| {
        let (commands, host) = (commands.to_vec(), host.clone());
        let another = std::thread::spawn(move || {
            for command in commands {
                host.edit(command);
            }
        });
        another.join().expect("it asks and does not wait");
        tree.pass_headless(&mut app);
        model.join_code_dialog_signal().get()
    };
    assert_eq!(runs(&[EditCommand::SelectAll, EditCommand::Cut]), "");
    assert_eq!(clipboard.text.lock().unwrap().as_deref(), Some("first"));
    clipboard.write("second");
    assert_eq!(runs(&[EditCommand::Paste]), "second");
    assert_eq!(runs(&[EditCommand::Undo]), "");
}

#[test]
fn a_key_is_the_command_of_its_letter_in_every_layout() {
    let is = |says: char, place: char| shortcut(Some(says), Some(place), false);
    assert_eq!(is('v', 'V'), Some(EditCommand::Paste));
    // The letter says it where it is a Latin one, and the place elsewhere.
    assert_eq!(is('z', 'Y'), Some(EditCommand::Undo));
    assert_eq!(is('\u{44f}', 'Z'), Some(EditCommand::Undo));
    assert_eq!(shortcut(None, Some('C'), false), Some(EditCommand::Copy));
    assert_eq!(is('b', 'B'), None);
    assert_eq!(shortcut(Some('1'), None, false), None);
}

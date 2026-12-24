//! Headless tests of the files of a chat: a message that is only its
//! files, the sign of a file in the composer and in a message, and the
//! switch that keeps images from being shown by themselves.

mod common;

use common::{Harness, close};
use parties_ui::{
    Command,
    fixtures::{self, ATTACHMENT_CAPTURE, ATTACHMENT_SCOREBOARD},
    model::{
        Attachment, ChatItem, FileKind, Message, MessageId, ReplyReference, SettingsPage, Transfer,
        Upload,
    },
};

/// The picture of an image, not there yet: its frame.
fn image(id: u64) -> Attachment {
    Attachment::Image {
        id,
        name: "shot.png".to_owned(),
        size: "1.4 MB".to_owned(),
        picture: None,
        download: Transfer::Idle,
    }
}

/// The card of a file called `name`.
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

/// How far under the top of its message an element stands.
fn top_in(shell: &mut Harness, element: &str, message: u64) -> f32 {
    shell.bounds(element).1 - shell.bounds(&format!("message-{message}")).1
}

#[test]
fn a_message_that_is_only_its_files_has_no_row_for_a_text() {
    let mut shell = Harness::new();
    let mut state = shell.model.snapshot();
    let template = state
        .chat
        .message(MessageId(1))
        .expect("the fixture has a first message")
        .clone();
    let plain = |id: u64, text: &str, attachments: Vec<Attachment>| Message {
        id: MessageId(id),
        text: text.to_owned(),
        attachments,
        reply_to: None,
        pinned: false,
        ..template.clone()
    };
    let answered = Some(ReplyReference {
        message: Some(MessageId(40)),
        author: "Sara".to_owned(),
        avatar: template.avatar.clone(),
        excerpt: "Earlier.".to_owned(),
    });
    state.chat.has_older = false;
    state.chat.items = vec![
        ChatItem::from(plain(50, "With words.", vec![image(500)])),
        ChatItem::from(plain(51, "", vec![image(501)])),
        ChatItem::from(Message {
            reply_to: answered.clone(),
            ..plain(52, "An answer.", vec![image(502)])
        }),
        ChatItem::from(Message {
            reply_to: answered,
            ..plain(53, "", vec![image(503)])
        }),
        ChatItem::from(plain(54, " \n", vec![card(504, "notes.txt"), image(505)])),
        ChatItem::from(plain(55, "", Vec::new())),
        ChatItem::from(plain(
            56,
            "Words.",
            vec![card(506, "notes.txt"), image(507)],
        )),
    ];
    shell.model.apply(state);
    shell.pass();

    // A message with words is as it was: its text, and its picture under
    // it, behind the space of the column and the gap of a file.
    let text = shell.bounds("message-text-50");
    assert!(text.3 > 0.0);
    let picture = shell.bounds("attachment-500");
    assert!(close(picture.1, text.1 + text.3 + 3.0 + 5.0));
    let text_top = top_in(&mut shell, "message-text-50", 50);

    // Only a picture: no node for a text, and the top of the picture is
    // where the top of the text would have been.
    assert!(!shell.exists("message-text-51"));
    assert!(close(top_in(&mut shell, "attachment-501", 51), text_top));
    // The message is shorter by the row of the text and the two spaces
    // around it, and by nothing else.
    let (worded, bare) = (shell.bounds("message-50"), shell.bounds("message-51"));
    assert!(
        close(worded.3 - bare.3, text.3 + 3.0 + 5.0),
        "{worded:?} and {bare:?}, a text of {text:?}"
    );

    // The same under the line of an answer.
    assert!(shell.exists("message-text-52"));
    assert!(!shell.exists("message-text-53"));
    let answer_top = top_in(&mut shell, "message-text-52", 52);
    assert!(answer_top > text_top, "the line of the answer is above");
    assert!(close(top_in(&mut shell, "attachment-503", 53), answer_top));

    // A text of nothing but white space is no text, and the first of
    // several files is the one without a gap: the second keeps its own,
    // as in a message with words.
    assert!(!shell.exists("message-text-54"));
    assert!(close(top_in(&mut shell, "attachment-504", 54), text_top));
    let gap = |shell: &mut Harness, first: &str, second: &str| {
        let (first, second) = (shell.bounds(first), shell.bounds(second));
        second.1 - (first.1 + first.3)
    };
    let between = gap(&mut shell, "attachment-506", "attachment-507");
    assert!(close(between, 3.0 + 5.0));
    assert!(close(
        gap(&mut shell, "attachment-504", "attachment-505"),
        between
    ));

    // A message with nothing at all keeps its row: nothing else is there
    // to press on.
    assert!(shell.exists("message-text-55"));
}

#[test]
fn the_chip_of_an_attached_file_has_the_sign_of_what_the_file_is() {
    let mut shell = Harness::new();
    let files = [
        (1, "shot.png", "image"),
        (2, "photo.jpg", "image"),
        (3, "dance.gif", "image"),
        (4, "sticker.webp", "image"),
        (5, "main.rs", "code"),
        (6, "pack.zip", "archive"),
    ];
    let mut state = shell.model.snapshot();
    state.chat.uploads = files
        .iter()
        .map(|(id, name, _)| Upload::named(*id, name, "1.0 KB", Transfer::Done))
        .collect();
    // The same files in a message, as cards.
    let mut with_files = state
        .chat
        .message(MessageId(1))
        .expect("the fixture has a first message")
        .clone();
    with_files.id = MessageId(60);
    with_files.attachments = files
        .iter()
        .map(|(id, name, _)| card(600 + id, name))
        .collect();
    state.chat.items = vec![ChatItem::from(with_files)];
    shell.model.apply(state);
    shell.pass();

    for (id, name, sign) in files {
        for (place, element) in [
            ("the chip", format!("upload-{id}-icon")),
            ("the card", format!("attachment-{}-icon", 600 + id)),
        ] {
            for class in ["image", "code", "archive", "text", "other"] {
                assert_eq!(
                    shell.has_class(&element, class),
                    class == sign,
                    "{place} of {name} and the sign {class}"
                );
            }
        }
    }
    // The sign of a chip is 14 px, and nothing is a picture yet.
    let sign = shell.bounds("upload-1-icon");
    assert_eq!((sign.2, sign.3), (14.0, 14.0));
    assert!(!shell.has_class("upload-1-icon", "picture"));
    let chip = shell.bounds("upload-1");
    assert_eq!(chip.3, 32.0);

    // The small copy of the image is there: it stands in the place of the
    // sign, 22 px square, in a chip of the same height.
    let mut state = shell.model.snapshot();
    state.chat.uploads[0].picture = Some(fixtures::sample_picture());
    shell.model.apply(state);
    shell.pass();
    assert!(shell.has_class("upload-1-icon", "picture"));
    assert!(shell.has_class("upload-1-icon", "image"));
    let picture = shell.bounds("upload-1-icon");
    assert_eq!((picture.2, picture.3), (22.0, 22.0));
    let with_picture = shell.bounds("upload-1");
    assert_eq!((with_picture.0, with_picture.3), (chip.0, 32.0));
    // The file beside it has its sign as before.
    assert!(!shell.has_class("upload-5-icon", "picture"));
}

#[test]
fn with_images_off_an_image_is_a_file_card_that_offers_to_show_it() {
    let mut shell = Harness::new();
    let frame = format!("attachment-{ATTACHMENT_SCOREBOARD}");
    let show = format!("{frame}-show");
    let other_show = format!("attachment-{ATTACHMENT_CAPTURE}-show");
    let picture = |shell: &Harness| {
        shell
            .model
            .snapshot()
            .chat
            .message(MessageId(1))
            .expect("the first message")
            .attachments[0]
            .clone()
    };
    // On, as the fixture starts: a picture, and nothing to ask for.
    assert!(shell.model.snapshot().show_chat_images);
    assert!(shell.has_class(&frame, "image-attachment"));
    assert!(!shell.exists(&show));

    // Off: at once a file card like the one of any file, with the sign of
    // a picture and the action beside its size.
    shell.model.dispatch(Command::SetShowChatImages(false));
    shell.pass();
    assert!(matches!(
        picture(&shell),
        Attachment::File {
            kind: FileKind::Image,
            can_show: true,
            ..
        }
    ));
    assert!(shell.has_class(&frame, "file-attachment"));
    assert_eq!(shell.bounds(&frame).2, 340.0);
    assert!(shell.has_class(&format!("{frame}-icon"), "image"));
    assert_eq!(shell.text(&format!("{frame}-detail")), "1.4 MB");
    assert_eq!(shell.text(&show), "Show image");
    // It can be saved like any file, and a file that is no image offers
    // no picture.
    assert!(shell.exists(&format!("{frame}-download")));
    assert!(!shell.exists(&other_show));

    // A press shows that one picture where the card was.
    shell.click(&show);
    assert!(matches!(picture(&shell), Attachment::Image { .. }));
    assert!(shell.has_class(&frame, "image-attachment"));
    assert_eq!(shell.bounds(&frame).2, 248.0);
    assert!(!shell.exists(&show));

    // Off once more takes it away again, and on brings every picture
    // back.
    shell.model.dispatch(Command::SetShowChatImages(true));
    shell.model.dispatch(Command::SetShowChatImages(false));
    shell.pass();
    assert!(shell.has_class(&frame, "file-attachment"));
    shell.model.dispatch(Command::SetShowChatImages(true));
    shell.pass();
    assert!(shell.has_class(&frame, "image-attachment"));
    assert!(!shell.exists(&show));
}

#[test]
fn the_switch_of_the_images_stands_on_the_appearance_page() {
    let mut shell = Harness::settings(SettingsPage::Appearance);
    // A card of its own, "Chat", beside "Glass" and "Motion" under the
    // lights: three of one size, with the gap of the cards between them,
    // from the left edge of the page's cards to their right edge.
    let (lights, glass, motion, chat) = (
        shell.bounds("settings-lights"),
        shell.bounds("settings-glass"),
        shell.bounds("settings-motion"),
        shell.bounds("settings-chat"),
    );
    assert!(close(glass.1, lights.1 + lights.3 + 12.0));
    assert_eq!((glass.1, glass.3), (motion.1, motion.3));
    assert_eq!((glass.1, glass.3), (chat.1, chat.3));
    assert!(close(glass.2, motion.2) && close(motion.2, chat.2));
    assert_eq!(glass.0, lights.0);
    assert!(close(motion.0, glass.0 + glass.2 + 12.0));
    assert!(close(chat.0, motion.0 + motion.2 + 12.0));
    assert!(close(chat.0 + chat.2, lights.0 + lights.2));
    // The page still fits the window of the design: nothing scrolls.
    let page = shell.bounds("settings-page");
    assert!(page.1 + page.3 <= common::HEIGHT as f32, "{page:?}");

    // In a window too narrow for the three side by side they stand under
    // each other, each as wide as the page's cards.
    let mut narrow = Harness::settings(SettingsPage::Appearance);
    narrow.tree.resize(1100, common::HEIGHT);
    narrow.pass();
    let (wide, one, two, three) = (
        narrow.bounds("settings-lights"),
        narrow.bounds("settings-glass"),
        narrow.bounds("settings-motion"),
        narrow.bounds("settings-chat"),
    );
    assert_eq!((one.0, one.2), (wide.0, wide.2));
    assert_eq!((two.0, two.2, two.3), (one.0, one.2, one.3));
    assert_eq!((three.0, three.2, three.3), (one.0, one.2, one.3));
    assert!(close(two.1, one.1 + one.3 + 12.0));
    assert!(close(three.1, two.1 + two.3 + 12.0));

    // On unless the user turned it off; a press on the row turns it.
    let row = "settings-show-chat-images";
    let bounds = shell.bounds(row);
    assert!(bounds.1 > chat.1 && bounds.1 + bounds.3 < chat.1 + chat.3);
    assert!(shell.model.snapshot().show_chat_images);
    assert!(shell.has_class(row, "on"));
    shell.click(row);
    assert!(!shell.model.snapshot().show_chat_images);
    assert!(!shell.has_class(row, "on"));
    shell.click(row);
    assert!(shell.model.snapshot().show_chat_images);
    assert!(shell.has_class(row, "on"));
    // The switch of the glass is its own.
    assert!(shell.model.snapshot().backdrop_blur);
}

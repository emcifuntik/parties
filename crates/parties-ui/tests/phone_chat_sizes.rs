//! Every page, line and sheet of the chat in windows of several sizes, with
//! ordinary and with long names and with wider texts; and that none of it
//! asks for a redraw while nobody touches it.

mod common;

use common::{
    looks::{self, SIZES, ids, restless, safe_area},
    phone::Phone,
    phone_chat::{
        FAILED, FILES, MARKED, REACTED, built, chat_of, keyboard, kinds, message, messages, open_at,
    },
    room::lose,
};
use parties_ui::{
    Command,
    fixtures::{self, sample_picture},
    model::{
        Attachment, ChatItem, MessageId, ReplyDraft, ShellState, SystemPart, Transfer, Upload,
    },
};

/// A word no line of a phone holds.
const WORD: &str = "Rindfleischetikettierungs\u{fc}berwachungsaufgaben\u{fc}bertragungsgesetz";

fn long() -> ShellState {
    let mut state = fixtures::with_long_names(kinds());
    state.chat.channel = state.selected_channel;
    for item in &mut state.chat.items {
        match item {
            ChatItem::Message(entry) => {
                entry.text = format!("{WORD}{WORD} {}", entry.text);
                entry.time = "10/24/2026 11:59 PM".to_owned();
                if let Some(reply) = &mut entry.reply_to {
                    reply.author = WORD.to_owned();
                    reply.excerpt = format!("{WORD} {WORD}");
                }
                for reaction in &mut entry.reactions {
                    reaction.count = 12_345;
                }
                if let Some(first) = entry.reactions.first().cloned() {
                    entry.reactions = vec![first; 12];
                }
                for file in &mut entry.attachments {
                    let (Attachment::Image { name, .. } | Attachment::File { name, .. }) = file;
                    *name = format!("{WORD}.{name}");
                }
                if !entry.failure.is_empty() {
                    entry.failure = format!("{WORD} {}", entry.failure);
                }
            }
            ChatItem::System(line) => {
                line.parts[0] = SystemPart::Name(WORD.repeat(2));
            }
            _ => {}
        }
    }
    state
}

/// Scrolls through all of the chat, from its end up, and hands each view to
/// `look`.
fn through(phone: &mut Phone, what: &str, look: &impl Fn(&mut Phone, &str)) {
    let (x, y, width, height) = phone.bounds("phone-messages");
    let middle = (x + width / 2.0, y + height / 2.0);
    for part in 0..200 {
        look(phone, &format!("{what}, view {part} from the end"));
        // What scrolls may be anywhere down it, and is never wider.
        for id in ids(phone, "message-")
            .iter()
            .chain(&ids(phone, "attachment-"))
        {
            let (left, _, wide, _) = phone.bounds(id);
            assert!(
                left >= x && left + wide <= x + width,
                "{what}: {id} is {wide} wide"
            );
        }
        if phone.exists("phone-load-older") {
            let top = phone.bounds("phone-load-older").1;
            if top >= y {
                return;
            }
        }
        phone.scroll(middle, -height * 0.8);
    }
    panic!("{what}: no end");
}

fn uploads(state: &mut ShellState) {
    state.chat.uploads = [Transfer::Done, Transfer::Running(40), Transfer::Failed]
        .into_iter()
        .zip(1..)
        .map(|(state, id)| Upload::named(id, &format!("clip-{id}.mp4"), "48 MB", state))
        .collect();
    state.chat.uploads[0].picture = Some(sample_picture());
    state.chat.typing = vec!["Sara".to_owned(), "Maks".to_owned()];
    let first = state.chat.message(MessageId(MARKED)).map(ReplyDraft::of);
    state.chat.replying = first;
}

/// Goes through the whole chat, and hands each part of it to `look`.
fn walk(
    state: impl Fn() -> ShellState,
    size: (u32, u32),
    prepare: impl Fn(&mut Phone),
    look: impl Fn(&mut Phone, &str),
) {
    let open = || {
        let mut phone = open_at(state(), size);
        prepare(&mut phone);
        phone
    };
    let mut phone = open();
    through(&mut phone, "a chat", &look);
    phone.press("phone-back");
    look(&mut phone, "the channels");

    let mut phone = open();
    phone.change(uploads);
    look(&mut phone, "a message with files");
    phone
        .window
        .model
        .draft_signal()
        .set("One\nTwo\nThree\nFour\nFive\nSix\nSeven\nEight".into());
    phone.safe_area(keyboard(size));
    look(&mut phone, "a long message being written");
    phone.window.model.draft_signal().set(String::new());
    phone.settle();
    phone.press("phone-composer-input");
    phone.window.key("@");
    phone.settle();
    assert!(phone.exists("phone-mentions"));
    look(&mut phone, "a name being written");
    phone.change(|state| state.chat.may_write = false);
    look(&mut phone, "a channel to read");

    for (message, name) in [(FILES, "files"), (FAILED, "not sent")] {
        let mut phone = open();
        phone
            .window
            .model
            .dispatch(Command::OpenMessageMenu(MessageId(message)));
        phone.settle();
        assert!(phone.exists("phone-message-sheet"));
        look(&mut phone, &format!("the sheet of a message, {name}"));
    }
    let mut phone = open();
    phone.window.model.open_reaction_picker(MessageId(REACTED));
    phone.settle();
    assert!(phone.exists("phone-emoji-sheet"));
    look(&mut phone, "every emoji");
    phone.safe_area(keyboard(size));
    look(&mut phone, "every emoji over the keyboard");

    let mut phone = open();
    lose(&mut phone);
    look(&mut phone, "a lost chat");
    phone.change(|state| {
        state.reconnecting = None;
        (state.chat.items, state.chat.has_older) = (Vec::new(), false);
    });
    look(&mut phone, "an empty chat");
    phone.change(|state| state.chat.loading = true);
    phone.settle();
    assert!(phone.exists("phone-chat-loading"));
    look(&mut phone, "a chat on its way");
}

#[test]
fn every_part_of_the_chat_fits_its_window() {
    for size in SIZES {
        walk(
            kinds,
            size,
            |_| {},
            |phone, what| looks::look(phone, &format!("{what} at {size:?}"), false),
        );
    }
}

#[test]
fn long_names_and_words_end_in_an_ellipsis_or_wrap() {
    for size in SIZES {
        walk(
            long,
            size,
            |_| {},
            |phone, what| {
                let what = format!("{what} at {size:?}");
                looks::look(phone, &what, true);
                for text in looks::cut(phone) {
                    assert!(text.chars().count() > 30, "{what}: {text:?} is cut");
                }
            },
        );
    }
}

#[test]
fn wider_texts_have_room_in_the_chat() {
    walk(kinds, (360, 640), Phone::wider_texts, |phone, what| {
        looks::look(phone, what, false);
    });
}

#[test]
fn a_chat_nobody_touches_rests() {
    for size in [SIZES[1], SIZES[4]] {
        // Images that did not come, a file on its way in both directions,
        // and one message still being sent are in it.
        walk(
            kinds,
            size,
            |_| {},
            |phone, what| assert_eq!(restless(phone), 0, "{what} at {size:?}"),
        );
    }
    let mut phone = open_at(messages(1, 5000), SIZES[1]);
    assert_eq!(restless(&mut phone), 0, "at the end of a long chat");
    phone.safe_area(keyboard(SIZES[1]));
    assert_eq!(restless(&mut phone), 0, "over the keyboard");
    phone.safe_area(safe_area(SIZES[1]));
    phone.scroll((195.0, 400.0), -30_000.0);
    assert_eq!(restless(&mut phone), 0, "in the middle of a long chat");
    assert!(!built(&phone).contains(&5000));
    let mut phone = open_at(chat_of(vec![message(1).into()]), SIZES[1]);
    assert_eq!(restless(&mut phone), 0, "with one message");
}

//! Writing a message on the phone: the field and its height, the keys, the
//! two buttons, and the lines that stand over the composer.

mod common;

use common::{
    close,
    looks::{SIZES, cut, has_icon, ids, ink, is_filled, is_surface, painted_in, safe_area, texts},
    phone::{Phone, SIZE},
    phone_chat::{
        ANSWER, MARKED, SENDING, in_view, keyboard, kinds, messages, open, open_at, over_the_end,
    },
    room::lose,
};
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{CHANNEL_CLIPS, CHANNEL_GENERAL, sample_picture},
    model::{Chat, ChatItem, MessageId, ReplyDraft, ShellState, Transfer, Upload},
    theme::{
        Surface, Tokens,
        tokens::{RADIUS_CONTROL, RADIUS_MENU},
    },
};

const FIELD: &str = "phone-composer-input";

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

fn draft(phone: &Phone) -> String {
    phone.window.model.draft_signal().get_untracked()
}

/// Puts `text` into the composer, as if it was written there.
fn write(phone: &mut Phone, text: &str) {
    phone.window.model.draft_signal().set(text.to_owned());
    phone.settle();
}

/// The same key by key, in the field.
fn enter_text(phone: &mut Phone, text: &str) {
    if phone.window.focused().as_deref() != Some(FIELD) {
        phone.press(FIELD);
    }
    for letter in text.chars() {
        phone.window.key(&letter.to_string());
    }
    phone.settle();
}

fn file(id: u64, state: Transfer) -> Upload {
    Upload::named(id, &format!("clip-{id}.mp4"), "48 MB", state)
}

fn with_files(files: impl IntoIterator<Item = Upload>) -> ShellState {
    let mut state = messages(1, 30);
    state.chat.uploads = files.into_iter().collect();
    state
}

fn is_focused(phone: &Phone) -> bool {
    phone.window.focused().as_deref() == Some(FIELD)
}

// --- The field ---

#[test]
fn the_field_grows_with_its_lines_and_then_scrolls() {
    for (size, lines) in SIZES.into_iter().zip([4.0, 6.0, 6.0, 2.0, 2.0]) {
        let mut phone = open_at(messages(1, 30), size);
        phone.safe_area(keyboard(size));
        let is_low = size.0 > size.1;
        let one = phone.bounds("phone-composer").3;
        assert_eq!(one, if is_low { 44.0 } else { 52.0 }, "{size:?}");
        let (_, _, _, field) = phone.bounds(FIELD);
        write(&mut phone, "One\nTwo");
        let line = phone.bounds(FIELD).3 - field;
        assert!((20.0..24.0).contains(&line), "a line of {line}");
        write(&mut phone, &"A line\n".repeat(20));
        let most = field + (lines - 1.0) * line;
        assert!(close(phone.bounds(FIELD).3, most), "{size:?}");
        assert!(close(phone.bounds("phone-composer").3, one + most - field));
        // The buttons stay at the lower edge.
        let (_, y, _, height) = phone.bounds("phone-composer");
        let send = phone.bounds("phone-send");
        let under = if is_low { 0.0 } else { 4.0 };
        assert!(close(send.1 + send.3, y + height - under));
        write(&mut phone, "");
        assert_eq!(phone.bounds("phone-composer").3, one);
    }
}

#[test]
fn the_end_of_the_messages_stays_in_view_as_the_composer_grows() {
    let mut phone = open(messages(1, 50));
    let over = over_the_end(&mut phone, 50);
    for text in ["One\nTwo\nThree\nFour", "One", ""] {
        write(&mut phone, text);
        let now = over_the_end(&mut phone, 50);
        assert!((over - now).abs() < 1.0, "{text:?}: {over} {now}");
    }
}

#[test]
fn the_composer_looks_like_a_field_and_says_where_it_writes() {
    let mut phone = open(kinds());
    let tokens = tokens(&phone);
    let place = |border| Surface {
        border,
        radius: RADIUS_MENU,
        ..tokens.composer
    };
    let at_rest = place(tokens.composer.border);
    assert!(is_surface(
        &mut phone,
        "phone-composer",
        at_rest,
        RADIUS_MENU
    ));
    let placeholder = |phone: &mut Phone, words: &str| {
        let painted = painted_in(phone, FIELD);
        painted.iter().any(
            |quad| matches!(&quad.content, QuadContent::Text { text, .. } if text.contains(words)),
        )
    };
    assert!(placeholder(&mut phone, "Message clips-and-links"));
    phone.press(FIELD);
    let in_it = place(tokens.accent_line);
    assert!(is_surface(&mut phone, "phone-composer", in_it, RADIUS_MENU));
    assert_ne!(tokens.accent_line, tokens.composer.border);
    let (x, y, width, height) = phone.bounds("phone-composer");
    let attach = phone.bounds("phone-attach");
    let send = phone.bounds("phone-send");
    assert_eq!((attach.0, attach.2, attach.3), (x + 4.0, 44.0, 44.0));
    assert_eq!(
        (send.0 + 44.0, send.2, send.3),
        (x + width - 4.0, 44.0, 44.0)
    );
    // In the panel, 8 from its edges.
    let panel = phone.bounds("phone-chat-panel");
    assert_eq!(x, panel.0 + 8.0);
    assert!(close(y + height, panel.1 + panel.3 - 8.0));
}

// --- The keys ---

#[test]
fn return_of_the_device_starts_a_line_and_enter_of_a_keyboard_sends() {
    let mut phone = open(kinds());
    phone.press(FIELD);
    phone.safe_area(keyboard(SIZE));
    enter_text(&mut phone, "Hi");
    phone.window.key("Enter");
    assert_eq!(draft(&phone), "Hi\n");
    assert!(!phone.sent().contains(&Command::SendDraft));
    // A connected one: the device's own is not up.
    phone.safe_area(safe_area(SIZE));
    assert!(is_focused(&phone));
    phone.window.keys("Enter", true);
    assert_eq!(draft(&phone), "Hi\n\n", "with Shift a line");
    phone.window.key("Enter");
    assert!(phone.sent().contains(&Command::SendDraft));
    phone.settle();
    assert_eq!(draft(&phone), "");
}

#[test]
fn enter_in_no_field_sends_nothing() {
    let mut phone = open(kinds());
    write(&mut phone, "Half a thought");
    assert!(!is_focused(&phone));
    phone.window.key("Enter");
    assert_eq!(phone.sent(), []);
}

// --- The buttons ---

#[test]
fn only_something_to_send_can_be_sent() {
    let mut phone = open(kinds());
    let tokens = tokens(&phone);
    let send = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.send
    };
    assert!(phone.window.has_class("phone-send", "inert"));
    phone.press("phone-send");
    write(&mut phone, " \n ");
    assert!(phone.window.has_class("phone-send", "inert"), "only spaces");
    phone.press("phone-send");
    assert_eq!(phone.sent(), []);
    phone.press(FIELD);
    phone.safe_area(keyboard(SIZE));
    write(&mut phone, "Hello there");
    assert!(!phone.window.has_class("phone-send", "inert"));
    assert!(is_surface(&mut phone, "phone-send", send, RADIUS_CONTROL));
    assert!(has_icon(
        &mut phone,
        "phone-send",
        Icon::Send,
        tokens.on_accent
    ));
    phone.sent();
    phone.press("phone-send");
    assert_eq!(phone.sent(), [Command::SendDraft]);
    assert!(is_focused(&phone), "the keyboard stays up");
    assert_eq!(draft(&phone), "");
    // It is at the end of the chat, and in view.
    let last = phone.window.model.chat().items.pop();
    let Some(ChatItem::Message(entry)) = last else {
        panic!("no message")
    };
    assert_eq!(entry.text, "Hello there");
    assert!(in_view(&mut phone).contains(&entry.id.0));
}

#[test]
fn files_are_sent_when_all_of_them_are_there() {
    let mut phone = open(with_files([
        file(1, Transfer::Done),
        file(2, Transfer::Running(40)),
    ]));
    write(&mut phone, "Look");
    assert!(
        phone.window.has_class("phone-send", "inert"),
        "one is on its way"
    );
    phone.change(|state| state.chat.uploads[1].state = Transfer::Failed);
    assert!(
        phone.window.has_class("phone-send", "inert"),
        "one did not go"
    );
    phone.change(|state| state.chat.uploads[1].state = Transfer::Done);
    assert!(!phone.window.has_class("phone-send", "inert"));
    // They need no words.
    write(&mut phone, "");
    assert!(!phone.window.has_class("phone-send", "inert"));
    phone.press("phone-send");
    assert_eq!(phone.sent(), [Command::SendDraft]);
    assert!(!phone.exists("phone-uploads"));
}

#[test]
fn a_file_with_room_for_its_words_shows_them_whole() {
    // By their fractions of a pixel these cut a text that had its room.
    for size in ["22.9 MB", "48 MB", "1.4 KB", "731 KB"] {
        for name in ["v.mp4", "document.txt", "holiday-24.mp4"] {
            let files = (1..=4).map(|id| Upload::named(id, name, size, Transfer::Done));
            let phone = open(with_files(files));
            assert_eq!(cut(&phone), Vec::<String>::new(), "{name}, {size}");
        }
    }
}

#[test]
fn ten_files_are_all_a_message_takes() {
    let files = |count| (1..=count).map(|id| file(id, Transfer::Done));
    let most = Chat::MAX_UPLOADS as u64;
    let mut phone = open(with_files(files(most - 1)));
    let tokens = tokens(&phone);
    assert!(has_icon(
        &mut phone,
        "phone-attach",
        Icon::Attach,
        tokens.text_secondary
    ));
    phone.slow_core();
    phone.press("phone-attach");
    assert_eq!(phone.sent(), [Command::AttachFile]);
    let mut phone = open(with_files(files(most)));
    phone.press("phone-attach");
    assert_eq!(phone.sent(), []);
    assert!(phone.window.has_class("phone-attach", "dim"));
}

// --- What is written stays ---

#[test]
fn what_is_begun_is_there_after_another_tab_a_turn_and_another_channel() {
    let mut phone = open(kinds());
    enter_text(&mut phone, "Half a thought");
    phone.press("phone-tab-room");
    phone.press("phone-tab-chat");
    assert_eq!(draft(&phone), "Half a thought");
    phone.window.tree.resize(844, 390);
    phone.safe_area(safe_area((844, 390)));
    assert_eq!(draft(&phone), "Half a thought");
    phone.window.tree.resize(SIZE.0, SIZE.1);
    phone.safe_area(safe_area(SIZE));

    // The core keeps the draft of each channel; the field shows what it has.
    phone.slow_core();
    phone.press("phone-back");
    let mut other = |channel: parties_ui::model::ChannelId, words: &str| {
        phone.change(|state| {
            state.selected_channel = channel;
            state.chat.channel = channel;
            state.draft = words.to_owned();
        });
        phone.press(&format!("phone-chat-{}", channel.0));
        let quads = painted_in(&mut phone, FIELD);
        let shown = quads.iter().find_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } => Some(text.to_string()),
            _ => None,
        });
        assert_eq!(shown.as_deref(), Some(words));
        phone.press("phone-back");
    };
    other(CHANNEL_GENERAL, "To all of you");
    other(CHANNEL_CLIPS, "Half a thought");
}

// --- The lines over the composer ---

#[test]
fn who_is_typing_is_said_right_over_the_composer() {
    let mut phone = open(kinds());
    assert!(!phone.exists("phone-typing"));
    let panel = phone.bounds("phone-messages");
    phone.change(|state| state.chat.typing = vec!["Sara".to_owned()]);
    assert_eq!(phone.window.text("phone-typing"), "Sara is typing\u{2026}");
    let muted = tokens(&phone).text_muted;
    assert_eq!(ink(&mut phone, "phone-typing"), [muted]);
    let now = phone.bounds("phone-messages");
    assert_eq!(now.3, panel.3 - 20.0, "it takes 20 of the messages");
    assert!(phone.bounds("phone-typing").1 < phone.bounds("phone-composer").1);
    phone.change(|state| state.chat.typing.clear());
    assert_eq!(phone.bounds("phone-messages"), panel);
}

#[test]
fn an_answer_and_an_edit_are_said_and_can_be_given_up() {
    let mut phone = open(kinds());
    let tokens = tokens(&phone);
    phone
        .window
        .model
        .dispatch(Command::ReplyTo(MessageId(ANSWER)));
    phone.settle();
    assert_eq!(texts(&phone, "phone-reply"), ["Replying to IceTroll"]);
    assert!(has_icon(
        &mut phone,
        "phone-reply",
        Icon::Reply,
        tokens.accent
    ));
    assert_eq!(ink(&mut phone, "phone-reply"), [tokens.text_secondary]);
    assert!(is_focused(&phone), "the user writes the answer");
    assert_eq!(phone.bounds("phone-reply").3, 44.0);
    phone.safe_area(keyboard(SIZE));
    phone.sent();
    phone.press("phone-reply-cancel");
    assert_eq!(phone.sent(), [Command::CancelReply]);
    assert!(!phone.exists("phone-reply"));
    assert!(is_focused(&phone), "the keyboard stays up");
    phone.safe_area(safe_area(SIZE));

    phone
        .window
        .model
        .dispatch(Command::EditMessage(MessageId(SENDING)));
    phone.settle();
    assert_eq!(texts(&phone, "phone-reply"), ["Editing your message"]);
    assert!(has_icon(
        &mut phone,
        "phone-reply",
        Icon::Edit,
        tokens.accent
    ));
    assert_eq!(draft(&phone), format!("This is message {SENDING}."));
    assert!(is_focused(&phone));
    phone.sent();
    phone.press("phone-reply-cancel");
    assert_eq!(phone.sent(), [Command::CancelEdit]);
    assert_eq!(draft(&phone), "");
}

#[test]
fn an_answer_to_a_message_that_is_deleted_ends() {
    let mut phone = open(kinds());
    phone.change(|state| {
        let first = state.chat.message(MessageId(MARKED)).map(ReplyDraft::of);
        state.chat.replying = first;
    });
    assert!(phone.exists("phone-reply"));
    phone.change(|state| state.chat.replying = None);
    assert!(!phone.exists("phone-reply"));
}

#[test]
fn a_file_that_goes_along_says_how_far_it_is() {
    let mut phone = open(with_files([
        Upload {
            picture: Some(sample_picture()),
            ..file(1, Transfer::Done)
        },
        file(2, Transfer::Running(40)),
        file(3, Transfer::Failed),
    ]));
    let tokens = tokens(&phone);
    let card = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    assert_eq!(phone.bounds("phone-uploads").3, 56.0);
    for (id, detail, color) in [
        (1, "48 MB", tokens.text_muted),
        (2, "40%", tokens.text_muted),
        (3, "not sent", tokens.danger_label),
    ] {
        let place = format!("phone-upload-{id}");
        if id == 3 {
            // The row of them scrolls to the side.
            let (x, y, width, height) = phone.bounds("phone-uploads");
            phone.swipe(
                (x + width - 40.0, y + height / 2.0),
                (x + 40.0, y + height / 2.0),
            );
            assert!(phone.bounds("phone-upload-1").0 < x);
        }
        assert_eq!(phone.window.text(&format!("{place}-detail")), detail);
        assert_eq!(ink(&mut phone, &format!("{place}-detail")), [color]);
        let (_, _, width, height) = phone.bounds(&place);
        assert!(height == 44.0 && width <= 220.0);
        assert_eq!(phone.exists(&format!("{place}-progress")), id == 2);
    }
    let (x, y, width, height) = phone.bounds("phone-uploads");
    phone.swipe(
        (x + 40.0, y + height / 2.0),
        (x + width - 40.0, y + height / 2.0),
    );
    assert!(is_surface(
        &mut phone,
        "phone-upload-1",
        card,
        RADIUS_CONTROL
    ));
    let (_, _, width, _) = phone.bounds("phone-upload-2");
    let done = phone.bounds("phone-upload-2-progress");
    assert!((done.2 - width * 0.4).abs() < 1.0 && done.3 == 2.0);
    assert!(is_filled(
        &mut phone,
        "phone-upload-2-progress",
        tokens.accent
    ));
    // The image has its picture, the others the sign of their kind.
    assert!(!has_icon(
        &mut phone,
        "phone-upload-1",
        Icon::FileVideo,
        tokens.text_secondary
    ));
    assert!(has_icon(
        &mut phone,
        "phone-upload-2",
        Icon::FileVideo,
        tokens.text_secondary
    ));
    phone.press("phone-upload-1-remove");
    assert_eq!(phone.sent(), [Command::RemoveUpload(1)]);
    assert!(!phone.exists("phone-upload-1") && phone.exists("phone-upload-2"));
}

#[test]
fn the_lines_over_the_composer_are_deaf_while_the_party_is_lost() {
    let mut state = with_files([file(1, Transfer::Done)]);
    state.chat.replying = state.chat.message(MessageId(30)).map(ReplyDraft::of);
    let mut phone = open(state);
    lose(&mut phone);
    phone.sent();
    phone.press("phone-upload-1-remove");
    phone.press("phone-reply-cancel");
    assert_eq!(phone.sent(), []);
    assert!(phone.exists("phone-upload-1") && phone.exists("phone-reply"));
}

#[test]
fn files_wait_while_a_message_is_edited() {
    let mut state = with_files([file(1, Transfer::Running(40))]);
    state.chat.message_mut(MessageId(30)).unwrap().mine = true;
    let mut phone = open(state);
    phone
        .window
        .model
        .dispatch(Command::EditMessage(MessageId(30)));
    phone.settle();
    write(&mut phone, "Changed");
    // The edit goes out without them.
    assert!(!phone.window.has_class("phone-send", "inert"));
    write(&mut phone, "");
    assert!(phone.window.has_class("phone-send", "inert"));
}

// --- Mentions ---

#[test]
fn a_name_is_offered_over_the_messages_and_taken_by_a_tap() {
    let mut phone = open(kinds());
    phone.press(FIELD);
    phone.safe_area(keyboard(SIZE));
    enter_text(&mut phone, "hi @");
    let (tokens, picker) = (tokens(&phone), phone.window.model.mention().unwrap());
    assert!(picker.rows.len() > 4);
    // Four of them are seen, right over the composer, and the rest scrolls.
    let (x, y, width, height) = phone.bounds("phone-mentions");
    assert_eq!(height, 4.0 * 44.0 + 8.0);
    let panel = phone.bounds("phone-messages");
    assert_eq!((x, width), (panel.0 + 8.0, panel.2 - 16.0));
    assert!(close(y + height, panel.1 + panel.3));
    let rows = ids(&phone, "phone-mention-");
    assert_eq!(rows.len(), picker.rows.len());
    assert!(is_filled(
        &mut phone,
        "phone-mention-0",
        tokens.row_selected.fill
    ));
    assert!(!is_filled(
        &mut phone,
        "phone-mention-1",
        tokens.row_selected.fill
    ));
    assert_eq!(phone.bounds("phone-mention-1").3, 44.0);
    let name = &picker.rows[1].name;
    assert!(texts(&phone, "phone-mention-1").contains(name));
    assert!(ink(&mut phone, "phone-mention-1").contains(&tokens.text));
    phone.sent();
    phone.press("phone-mention-1");
    assert_eq!(phone.sent(), [Command::PickMention(Some(1))]);
    assert_eq!(draft(&phone), format!("hi @{name} "));
    assert!(!phone.exists("phone-mentions"));
    assert!(is_focused(&phone), "the user goes on");
    phone.window.key("x");
    assert_eq!(draft(&phone), format!("hi @{name} x"));
}

#[test]
fn a_connected_keyboard_goes_through_the_names() {
    let mut phone = open(kinds());
    enter_text(&mut phone, "@");
    let second = phone.window.model.mention().unwrap().rows[1].name.clone();
    phone.window.key("ArrowDown");
    phone.settle();
    let chosen = tokens(&phone).row_selected.fill;
    assert!(is_filled(&mut phone, "phone-mention-1", chosen));
    phone.window.key("ArrowUp");
    phone.window.key("ArrowDown");
    phone.window.key("Enter");
    phone.settle();
    assert_eq!(draft(&phone), format!("@{second} "));
    assert!(!phone.sent().contains(&Command::SendDraft));
}

#[test]
fn the_names_go_with_the_field_and_a_low_window_has_two() {
    let size = (844, 390);
    let mut phone = open_at(kinds(), size);
    phone.press(FIELD);
    phone.safe_area(keyboard(size));
    enter_text(&mut phone, "@");
    assert_eq!(phone.bounds("phone-mentions").3, 2.0 * 44.0 + 8.0);
    assert!(phone.back());
    phone.settle();
    assert!(!phone.exists("phone-mentions"));
    assert_eq!(draft(&phone), "@");
    // A tap in the field asks again. It is not where the first was: two of
    // those take the word.
    let (x, y, width, height) = phone.bounds(FIELD);
    phone.tap((x + width * 0.8, y + height / 2.0));
    assert!(phone.exists("phone-mentions"));
}

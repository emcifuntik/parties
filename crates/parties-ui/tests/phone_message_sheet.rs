//! What a finger that rests on a message brings up: the emoji to react with,
//! what can be done with the message, and every emoji there is.

mod common;

use common::{
    close,
    looks::{SIZES, has_icon, ids, ink, is_surface, look, restless, safe_area, texts},
    phone::Phone,
    phone_chat::{
        ANSWER, FAILED, FILES, IMAGES, MARKED, REACTED, SENDING, kinds, message, open, open_at,
    },
    room::lose,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{ChatItem, EmojiGroup, MessageId, Prompt, Reaction, ShellState},
    theme::{Tokens, tokens::RADIUS_CONTROL},
    view_model::Abilities,
};

const SHEET: &str = "phone-message-sheet";
const MENU: &str = "phone-message-menu-";

/// The chat with only the message `id` of the kinds, and its sheet up, on a
/// phone whose shell has a clipboard.
fn sheet_of(id: u64, change: impl FnOnce(&mut ShellState)) -> Phone {
    sheet_where(id, true, change)
}

fn sheet_where(id: u64, copies: bool, change: impl FnOnce(&mut ShellState)) -> Phone {
    let mut state = kinds();
    state.chat.has_older = false;
    state
        .chat
        .items
        .retain(|item| matches!(item, ChatItem::Message(entry) if entry.id == MessageId(id)));
    change(&mut state);
    let mut phone = open(state);
    phone.window.model.set_abilities(Abilities {
        copies_texts: copies,
        ..Abilities::ALL
    });
    phone.long_press(&format!("message-{id}"));
    assert!(phone.exists(SHEET));
    phone.sent();
    phone
}

/// The rows of the sheet, by the ends of their ids.
fn rows(phone: &Phone) -> Vec<String> {
    let rows = ids(phone, MENU);
    rows.iter().map(|id| id[MENU.len()..].to_owned()).collect()
}

fn tap_row(phone: &mut Phone, row: &str) {
    phone.tap_in_sheet(&format!("{MENU}{row}"));
}

#[test]
fn a_message_offers_what_the_user_may_do_with_it() {
    let nobody = |state: &mut ShellState| state.chat.can_moderate = false;
    let mine = |state: &mut ShellState| {
        for item in &mut state.chat.items {
            if let ChatItem::Message(entry) = item {
                entry.mine = true;
            }
        }
    };
    let phone = sheet_of(REACTED, nobody);
    assert_eq!(rows(&phone), ["reply", "copy"], "of another");
    let phone = sheet_of(REACTED, |_| {});
    assert_eq!(
        rows(&phone),
        ["reply", "copy", "pin", "delete"],
        "a moderator"
    );
    let phone = sheet_of(REACTED, |state| {
        nobody(state);
        mine(state);
    });
    assert_eq!(rows(&phone), ["reply", "copy", "edit", "delete"], "the own");
    let phone = sheet_of(REACTED, |state| {
        mine(state);
        state.chat.may_write = false;
    });
    assert_eq!(rows(&phone), ["copy", "pin", "delete"], "who may not write");
    let phone = sheet_where(REACTED, false, |_| {});
    assert_eq!(rows(&phone), ["reply", "pin", "delete"], "no clipboard");
}

#[test]
fn how_far_a_message_got_says_what_it_offers() {
    let phone = sheet_of(FAILED, |_| {});
    assert_eq!(rows(&phone), ["retry", "copy", "delete"]);
    let mut phone = sheet_of(SENDING, |_| {});
    assert_eq!(rows(&phone), ["copy", "delete"]);
    // Nothing of the party to react to.
    assert!(!phone.exists("phone-message-emoji"));
    // A message of nothing but images has no text to copy.
    let phone = sheet_of(IMAGES, |_| {});
    assert_eq!(
        rows(&phone),
        ["reply", "pin", "download-71", "download-72", "delete"]
    );
    // Files on their way or here already have nothing to be taken.
    let phone = sheet_of(FILES, |state| state.chat.can_moderate = false);
    let downloads: Vec<String> = rows(&phone)
        .into_iter()
        .filter(|row| row.starts_with("download-"))
        .collect();
    assert_eq!(
        downloads,
        ["download-81", "download-82", "download-84", "download-85"]
    );
}

#[test]
fn each_row_does_what_it_says_and_the_sheet_goes() {
    for (id, row, command) in [
        (REACTED, "reply", Command::ReplyTo(MessageId(REACTED))),
        (REACTED, "copy", Command::CopyMessage(MessageId(REACTED))),
        (REACTED, "pin", Command::TogglePin(MessageId(REACTED))),
        (FAILED, "retry", Command::RetryMessage(MessageId(FAILED))),
        (IMAGES, "download-72", Command::DownloadAttachment(72)),
    ] {
        let mut phone = sheet_of(id, |_| {});
        tap_row(&mut phone, row);
        assert_eq!(phone.sent(), [Command::CloseMenus, command], "{row}");
        assert!(!phone.exists(SHEET), "{row}");
    }
    let mut phone = sheet_of(SENDING, |state| {
        *state.chat.message_mut(MessageId(SENDING)).unwrap() = parties_ui::model::Message {
            mine: true,
            ..message(SENDING)
        };
    });
    tap_row(&mut phone, "edit");
    assert_eq!(
        phone.sent().pop(),
        Some(Command::EditMessage(MessageId(SENDING)))
    );
    assert!(phone.exists("phone-reply"));
    assert_eq!(
        phone.window.focused().as_deref(),
        Some("phone-composer-input")
    );
}

#[test]
fn a_message_is_deleted_only_after_a_question() {
    let mut phone = sheet_of(REACTED, |_| {});
    let danger = Tokens::for_light(phone.window.model.light()).danger_label;
    let delete = format!("{MENU}delete");
    assert_eq!(ink(&mut phone, &delete), [danger]);
    assert!(has_icon(&mut phone, &delete, Icon::Trash, danger));
    tap_row(&mut phone, "delete");
    assert_eq!(
        phone.sent().pop(),
        Some(Command::AskDeleteMessage(MessageId(REACTED)))
    );
    assert!(!phone.exists(SHEET));
    assert!(matches!(
        phone.window.model.snapshot().prompt,
        Some(Prompt::Confirm(_))
    ));
    assert!(
        phone.exists(&format!("message-{REACTED}")),
        "it is still there"
    );
    phone.tap_in_sheet("phone-question-accept");
    assert!(!phone.exists(&format!("message-{REACTED}")));
}

#[test]
fn the_sheet_shows_which_message_it_is() {
    let long = "a sentence that is long enough to wrap ".repeat(12);
    let mut phone = sheet_of(REACTED, |state| {
        state.chat.message_mut(MessageId(REACTED)).unwrap().text = long.clone();
    });
    let tokens = Tokens::for_light(phone.window.model.light());
    assert!(texts(&phone, SHEET).contains(&"IceTroll".to_owned()));
    let about = phone.bounds("phone-message-about");
    assert!((32.0..42.0).contains(&about.3), "two lines: {about:?}");
    assert_eq!(ink(&mut phone, "phone-message-about"), [tokens.text_muted]);
    // One of nothing but files is known by the first.
    let mut phone = sheet_of(IMAGES, |_| {});
    assert_eq!(phone.window.text("phone-message-about"), "shot-71.png");
}

#[test]
fn six_emoji_react_at_once_and_are_the_ones_used_last() {
    let mut phone = sheet_of(ANSWER, |state| {
        state.recent_emoji = vec!["\u{1f600}".to_owned(), Reaction::FIRE.to_owned()];
    });
    let row = ids(&phone, "phone-message-emoji-");
    assert_eq!(row.len(), 7, "{row:?}");
    let written = texts(&phone, "phone-message-emoji");
    assert_eq!(
        written[..3],
        ["\u{1f600}", Reaction::FIRE, Reaction::THUMBS_UP]
    );
    for id in &row {
        let (_, _, width, height) = phone.bounds(id);
        assert_eq!((width, height), (44.0, 44.0));
    }
    let muted = Tokens::for_light(phone.window.model.light()).text_secondary;
    assert!(has_icon(
        &mut phone,
        "phone-message-emoji-all",
        Icon::Emoji,
        muted
    ));
    phone.tap_in_sheet(&row[0]);
    let react = Command::React {
        message: MessageId(ANSWER),
        emoji: "\u{1f600}".to_owned(),
    };
    assert_eq!(
        phone.sent(),
        [
            Command::CloseMenus,
            react,
            Command::EmojiUsed("\u{1f600}".to_owned())
        ]
    );
    assert!(!phone.exists(SHEET));
    assert_eq!(
        texts(&phone, &format!("message-{ANSWER}-reaction-0")),
        ["\u{1f600}", "1"]
    );
}

#[test]
fn every_emoji_is_in_a_second_sheet() {
    let mut phone = sheet_of(ANSWER, |_| {});
    phone.tap_in_sheet("phone-message-emoji-all");
    assert!(!phone.exists(SHEET));
    assert!(phone.exists("phone-emoji-sheet"));
    let tokens = Tokens::for_light(phone.window.model.light());
    let group = |group: EmojiGroup| format!("phone-emoji-group-{}", group.slug());
    assert_eq!(
        ids(&phone, "phone-emoji-group-").len(),
        EmojiGroup::ALL.len()
    );
    let (first, last) = (EmojiGroup::ALL[1], EmojiGroup::ALL[2]);
    phone.tap_in_sheet(&group(last));
    assert_eq!(phone.window.text("phone-emoji-title"), last.label());
    assert!(is_surface(
        &mut phone,
        &group(last),
        tokens.row_selected,
        RADIUS_CONTROL
    ));
    phone.tap_in_sheet(&group(first));
    assert_eq!(phone.window.text("phone-emoji-title"), first.label());
    assert!(!is_surface(
        &mut phone,
        &group(last),
        tokens.row_selected,
        RADIUS_CONTROL
    ));
    assert_eq!(restless(&mut phone), 0);

    // A name narrows them, and Enter takes the first.
    phone.tap_in_sheet("phone-emoji-search");
    for letter in "fire".chars() {
        phone.window.key(&letter.to_string());
    }
    phone.settle();
    let sheet = texts(&phone, "phone-emoji-sheet");
    assert!(sheet.contains(&Reaction::FIRE.to_owned()));
    for letter in "zzz".chars() {
        phone.window.key(&letter.to_string());
    }
    phone.settle();
    assert_eq!(texts(&phone, "phone-emoji-empty"), ["Try another name."]);
    for _ in 0..3 {
        phone.window.key("Backspace");
    }
    phone.settle();
    phone.sent();
    phone.window.key("Enter");
    phone.settle();
    let sent = phone.sent();
    assert!(
        matches!(&sent[0], Command::React { message, .. } if *message == MessageId(ANSWER)),
        "{sent:?}"
    );
    assert!(!phone.exists("phone-emoji-sheet"));
    assert!(phone.exists(&format!("message-{ANSWER}-reaction-0")));
}

#[test]
fn an_emoji_of_the_second_sheet_is_taken_by_a_tap() {
    let mut phone = sheet_of(ANSWER, |_| {});
    phone.tap_in_sheet("phone-message-emoji-all");
    phone.tap_in_sheet(&format!("phone-emoji-group-{}", EmojiGroup::ALL[1].slug()));
    let cell = ids(&phone, "phone-emoji-")
        .into_iter()
        .find(|id| id["phone-emoji-".len()..].starts_with("1f"))
        .expect("an emoji");
    let (_, _, width, height) = phone.bounds(&cell);
    assert_eq!((width, height), (44.0, 44.0));
    phone.sent();
    phone.tap_in_sheet(&cell);
    assert!(matches!(phone.sent()[0], Command::React { .. }));
    assert!(!phone.exists("phone-emoji-sheet"));
}

#[test]
fn both_sheets_fit_every_window() {
    for size in SIZES {
        let mut state = kinds();
        let entry = state.chat.message_mut(MessageId(FAILED)).unwrap();
        *entry = parties_ui::model::Message {
            mine: true,
            // Two rows more than a message without files has.
            attachments: vec![common::phone_chat::image(91), common::phone_chat::image(92)],
            text: "Look".to_owned(),
            ..message(FAILED)
        };
        let mut phone = open_at(state, size);
        phone.window.model.set_abilities(Abilities::ALL);
        let text = format!("message-{FAILED}-text");
        let (_, top, _, height) = phone.bounds("phone-messages");
        let hidden = top + height / 2.0 - phone.bounds(&text).1;
        phone.scroll((size.0 as f32 / 2.0, top + 20.0), -hidden.max(0.0));
        phone.long_press(&text);
        assert!(phone.exists(SHEET), "{size:?}");
        look(&mut phone, "the sheet of a message", false);
        let (x, _, width, _) = phone.bounds("phone-message-emoji");
        let sheet = phone.bounds("sheet");
        assert!(x >= sheet.0 && x + width <= sheet.0 + sheet.2);
        phone.tap_in_sheet("phone-message-emoji-all");
        look(&mut phone, "every emoji", false);
        let (_, y, _, height) = phone.in_sheet("phone-emoji-sheet");
        // The emoji reach down to where a finger still gets at them.
        let bottom = size.1 as f32 - safe_area(size).bottom;
        assert!(
            y >= 0.0 && close(y + height, bottom),
            "{y} + {height}, {bottom}"
        );
    }
}

#[test]
fn of_a_lost_party_only_the_text_can_be_had() {
    let mut phone = sheet_of(MARKED, |_| {});
    lose(&mut phone);
    assert!(phone.exists(SHEET));
    for row in ["reply", "pin", "delete"] {
        tap_row(&mut phone, row);
        assert_eq!(phone.sent(), [], "{row}");
        assert!(phone.window.has_class(&format!("{MENU}{row}"), "dim"));
    }
    tap_row(&mut phone, "copy");
    assert_eq!(
        phone.sent().pop(),
        Some(Command::CopyMessage(MessageId(MARKED)))
    );
}

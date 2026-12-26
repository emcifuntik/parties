//! What a message looks like in the chat of the phone, and what a tap on each
//! part of it does.

mod common;

use common::{
    close,
    looks::{fills, has_icon, ink, is_filled, is_surface, painted_in, texts},
    phone::Phone,
    phone_chat::{
        ANSWER, ANSWER_TO_NONE, FAILED, FILES, IMAGES, MARKED, NAMES_ME, REACTED, SENDING, kinds,
        open,
    },
    room::lose,
};
use lurq::{
    app::events::TouchPhase,
    layout::quad::{Quad, QuadContent},
    node::color::Color,
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::sample_picture,
    model::{Attachment, MessageId, Transfer, UserId},
    theme::{
        Surface, Tokens,
        tokens::{RADIUS_CHIP, RADIUS_CONTROL},
    },
};

/// The phone with the message `id` in view.
fn at(id: u64) -> (Phone, Tokens, String) {
    let mut phone = open(kinds());
    let row = format!("message-{id}");
    for _ in 0..20 {
        if phone.exists(&row) && phone.bounds(&row).1 > 130.0 {
            let tokens = Tokens::for_light(phone.window.model.light());
            phone.sent();
            return (phone, tokens, row);
        }
        phone.scroll((195.0, 400.0), -150.0);
    }
    panic!("{row} is not there");
}

/// The areas painted over the element `id` from side to side, whatever they
/// are.
fn grounds(phone: &mut Phone, id: &str) -> Vec<Color> {
    let (_, _, width, height) = phone.bounds(id);
    fills(phone, id, (width, height))
}

#[test]
fn a_message_says_who_wrote_it_when_and_what() {
    let (mut phone, tokens, row) = at(MARKED);
    assert_eq!(
        texts(&phone, &row),
        ["I", "IceTroll", "18:41", "edited", "This is message 1."]
    );
    assert_eq!(ink(&mut phone, &format!("{row}-text")), [tokens.text_body]);
    assert_eq!(ink(&mut phone, &format!("{row}-author")), [tokens.text]);
    assert_eq!(
        ink(&mut phone, &format!("{row}-edited")),
        [tokens.text_muted]
    );
    let pin = format!("{row}-pinned");
    assert!(has_icon(&mut phone, &pin, Icon::Pin, tokens.text_muted));
    assert_eq!((phone.bounds(&pin).2, phone.bounds(&pin).3), (14.0, 14.0));
    // The picture is 36 wide in a target of 44, the words 12 after it.
    let (x, ..) = phone.bounds(&row);
    let picture = phone.bounds(&format!("{row}-picture"));
    assert_eq!((picture.0, picture.2, picture.3), (x, 44.0, 44.0));
    assert_eq!(
        phone.bounds(&format!("{row}-text")).0,
        x + 4.0 + 36.0 + 12.0
    );
    assert_eq!(grounds(&mut phone, &row), [], "nothing is behind it");

    let (mut phone, _, row) = at(REACTED);
    assert!(!phone.exists(&format!("{row}-edited")));
    assert!(!phone.exists(&format!("{row}-pinned")));
    assert!(!phone.window.has_class(&row, "sending"));
}

#[test]
fn the_picture_and_the_name_lead_to_who_wrote_it() {
    let (mut phone, _, row) = at(MARKED);
    for part in ["picture", "author"] {
        phone.press(&format!("{row}-{part}"));
        assert_eq!(
            phone.sent(),
            [Command::ToggleProfileCard(UserId(2))],
            "{part}"
        );
        assert!(phone.exists("phone-member"), "{part}");
        assert!(phone.back());
        phone.sent();
    }
    // A tap on what is written does nothing.
    phone.press(&format!("{row}-text"));
    assert_eq!(phone.sent(), []);
}

#[test]
fn an_answer_quotes_the_message_and_leads_to_it() {
    let (mut phone, tokens, row) = at(ANSWER);
    let id = format!("{row}-answers");
    assert_eq!(
        texts(&phone, &id),
        ["Sara", "Pinned both so they do not get buried."]
    );
    assert_eq!(fills(&mut phone, &id, (2.0, 24.0)), [tokens.accent_line]);
    assert_eq!(
        ink(&mut phone, &id),
        [tokens.text_secondary, tokens.text_muted]
    );
    phone.press(&id);
    assert_eq!(phone.sent(), [Command::JumpToMessage(MessageId(MARKED))]);
    let lit = format!("message-{MARKED}");
    assert!(is_filled(&mut phone, &lit, tokens.row_selected.fill));

    // One that was deleted leads nowhere.
    let (mut phone, _, row) = at(ANSWER_TO_NONE);
    assert_eq!(phone.bounds(&format!("{row}-answers")).3, 24.0);
    phone.press(&format!("{row}-answers"));
    assert_eq!(phone.sent(), []);
}

#[test]
fn a_message_that_names_the_user_has_a_ground_of_its_own() {
    let (mut phone, tokens, row) = at(NAMES_ME);
    assert!(is_filled(&mut phone, &row, tokens.chip_mine.fill));
    let bounds = phone.bounds(&row);
    let painted = phone.window.tree.painted_quads();
    let ground = painted.iter().find(|quad| {
        (quad.x, quad.y, quad.width, quad.height) == bounds
            && matches!(quad.content, QuadContent::Rect { color, .. } if color == tokens.chip_mine.fill)
    });
    let corner = ground.and_then(|quad| quad.border_radius);
    assert_eq!(corner.expect("round corners").top_left, RADIUS_CONTROL);
}

#[test]
fn a_finger_that_rests_on_a_message_is_answered_behind_it() {
    let (mut phone, tokens, row) = at(REACTED);
    let (x, y, width, height) = phone.bounds(&format!("{row}-text"));
    let finger = (x + width / 2.0, y + height / 2.0);
    let tree = &mut phone.window.tree;
    tree.finger(1, TouchPhase::Start, finger.0, finger.1, None);
    phone.advance(50);
    let now = phone.now();
    phone.window.tree.finger_tick(now);
    phone.window.pass();
    assert_eq!(grounds(&mut phone, &row), [], "too early");
    // Long enough for the fill to be there, and not for a long press.
    for _ in 0..4 {
        phone.advance(100);
        let now = phone.now();
        phone.window.tree.finger_tick(now);
        phone.window.pass();
    }
    assert!(is_filled(&mut phone, &row, tokens.row_hover.fill));
    let tree = &mut phone.window.tree;
    tree.finger(1, TouchPhase::End, finger.0, finger.1, None);
    phone.settle();
    assert_eq!(grounds(&mut phone, &row), []);
}

#[test]
fn the_lines_between_messages_say_what_they_are() {
    let (mut phone, tokens, _) = at(ANSWER_TO_NONE);
    let panel = phone.bounds("phone-messages");
    let written = |phone: &mut Phone, words: &str| -> (Quad, Color) {
        let quads = painted_in(phone, "phone-messages");
        let found = quads.into_iter().find_map(|quad| match &quad.content {
            QuadContent::Text { text, style, .. } if text.contains(words) => {
                let color = style.color;
                Some((quad, color))
            }
            _ => None,
        });
        found.unwrap_or_else(|| panic!("{words:?} is not painted"))
    };
    // The party made one sentence of it, spaces and all.
    let sentence = "Nadia joined with a join code from Sara";
    let (line, color) = written(&mut phone, sentence);
    assert_eq!(color, tokens.text_muted);
    // Under the words of the messages.
    assert_eq!(line.x, panel.0 + 8.0 + 4.0 + 36.0 + 12.0);

    let rules = |phone: &mut Phone, y: f32| -> Vec<Color> {
        let quads = painted_in(phone, "phone-messages");
        let near = quads
            .iter()
            .filter(|quad| quad.height == 1.0 && quad.width > 60.0 && (quad.y - y).abs() < 14.0);
        near.filter_map(|quad| match quad.content {
            QuadContent::Rect { color, .. } => Some(color),
            _ => None,
        })
        .collect()
    };
    let (new, color) = written(&mut phone, "New messages");
    assert_eq!(color, tokens.accent);
    assert_eq!(
        rules(&mut phone, new.y + new.height / 2.0),
        [tokens.accent_line; 2]
    );
    assert_eq!(phone.bounds("phone-new-messages").3, 24.0);

    let (mut phone, ..) = at(MARKED);
    phone.scroll((195.0, 400.0), -2000.0);
    let (day, color) = written(&mut phone, "Today");
    assert_eq!(color, tokens.text_muted);
    assert_eq!(
        rules(&mut phone, day.y + day.height / 2.0),
        [tokens.hairline; 2]
    );
    assert!(close(day.x + day.width / 2.0, panel.0 + panel.2 / 2.0));
}

#[test]
fn the_reactions_are_counted_and_the_own_one_is_lit() {
    let (mut phone, tokens, row) = at(REACTED);
    let chip = |index: u32| format!("{row}-reaction-{index}");
    assert_eq!(texts(&phone, &chip(0)), ["\u{1f44d}", "4"]);
    assert_eq!(texts(&phone, &chip(1)), ["\u{1f525}", "2"]);
    for (index, surface, color) in [
        (0, tokens.chip_mine, tokens.text),
        (1, tokens.chip, tokens.text_secondary),
    ] {
        let id = chip(index);
        let (x, y, width, height) = phone.bounds(&id);
        assert_eq!((height, width >= 44.0), (44.0, true));
        // The chip is painted 32 high in the middle of its target.
        let painted = painted_in(&mut phone, &id);
        let ground = painted.iter().find(|quad| {
            (quad.x, quad.y, quad.width, quad.height) == (x, y + 6.0, width, 32.0)
                && matches!(quad.content, QuadContent::Rect { color, .. } if color == surface.fill)
        });
        let ground = ground.unwrap_or_else(|| panic!("no chip of {index}"));
        assert_eq!(ground.border_radius.unwrap().top_left, RADIUS_CHIP);
        assert_eq!(ink(&mut phone, &id)[1], color);
    }
    let (first, second) = (phone.bounds(&chip(0)), phone.bounds(&chip(1)));
    assert_eq!(second.0, first.0 + first.2 + 6.0);
    phone.press(&chip(1));
    let toggle = Command::ToggleReaction {
        message: MessageId(REACTED),
        index: 1,
    };
    assert_eq!(phone.sent(), [toggle]);
}

#[test]
fn an_image_keeps_its_frame_when_its_picture_comes() {
    let (mut phone, tokens, _) = at(IMAGES);
    let well = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.well
    };
    let empty = phone.bounds("attachment-71");
    assert_eq!((empty.2, empty.3), (248.0, 140.0));
    assert!(is_surface(
        &mut phone,
        "attachment-71",
        well,
        RADIUS_CONTROL
    ));
    // Only its files are there: the first stands where the text would.
    let row = format!("message-{IMAGES}");
    assert!(!phone.exists(&format!("{row}-text")));
    // It is looked at before its small copy is here, and is where it was after.
    phone.press("attachment-71");
    assert!(phone.exists("phone-viewer"));
    assert!(phone.back());
    phone.change(|state| {
        let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
        let Attachment::Image { picture, .. } = &mut entry.attachments[0] else {
            unreachable!()
        };
        *picture = Some(sample_picture());
    });
    assert_eq!(phone.bounds("attachment-71"), empty);
    assert!(is_surface(
        &mut phone,
        "attachment-71",
        well,
        RADIUS_CONTROL
    ));
    phone.press("attachment-71");
    assert!(phone.exists("phone-viewer"));
}

#[test]
fn a_file_says_how_far_it_is_and_offers_the_next_step() {
    let (mut phone, tokens, _) = at(FILES);
    let card = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    // Only the one on its way has a ring around its cross.
    let rings = |phone: &mut Phone, id: u64| {
        let mut quads = painted_in(phone, &format!("attachment-{id}-download"));
        quads.retain(|quad| {
            (quad.width, quad.height) == (30.0, 30.0)
                && matches!(quad.content, QuadContent::Svg { .. })
        });
        quads.len()
    };
    assert_eq!(
        [81, 82, 83, 84].map(|id| rings(&mut phone, id)),
        [0, 1, 0, 0]
    );
    for (id, detail, icon, color, press) in [
        (
            81,
            "4.2 KB",
            Icon::Download,
            tokens.text_secondary,
            Some(Command::DownloadAttachment(81)),
        ),
        (
            82,
            "4.2 KB \u{b7} 40%",
            Icon::Close,
            tokens.text_secondary,
            Some(Command::CancelDownload(82)),
        ),
        (
            83,
            "4.2 KB \u{b7} on this device",
            Icon::Check,
            tokens.accent,
            None,
        ),
        (
            84,
            "4.2 KB \u{b7} not saved",
            Icon::Retry,
            tokens.danger_icon,
            Some(Command::DownloadAttachment(84)),
        ),
    ] {
        let place = format!("attachment-{id}");
        assert!(is_surface(&mut phone, &place, card, RADIUS_CONTROL), "{id}");
        assert_eq!(phone.bounds(&place).3, 56.0);
        assert_eq!(texts(&phone, &format!("{place}-detail")), [detail]);
        let button = format!("{place}-download");
        assert!(has_icon(&mut phone, &button, icon, color), "{id}");
        assert_eq!(
            (phone.bounds(&button).2, phone.bounds(&button).3),
            (44.0, 44.0)
        );
        phone.press(&button);
        assert_eq!(phone.sent(), press.into_iter().collect::<Vec<_>>(), "{id}");
    }
    assert!(has_icon(
        &mut phone,
        "attachment-81",
        Icon::FileCode,
        tokens.text_secondary
    ));
}

#[test]
fn the_ring_of_a_file_closes_as_it_comes() {
    let (mut phone, ..) = at(FILES);
    let mut ring = |percent| {
        phone.change(|state| {
            let entry = state.chat.message_mut(MessageId(FILES)).unwrap();
            let Attachment::File { download, .. } = &mut entry.attachments[1] else {
                unreachable!()
            };
            *download = Transfer::Running(percent);
        });
        let quads = painted_in(&mut phone, "attachment-82-download");
        let ring = quads.into_iter().find_map(|quad| match quad.content {
            QuadContent::Svg { data } if quad.width == 30.0 => Some(data.id()),
            _ => None,
        });
        ring.expect("a ring")
    };
    assert_ne!(ring(10), ring(60));
    assert_eq!(ring(60), ring(60));
}

#[test]
fn an_image_that_is_not_shown_by_itself_is_a_file_that_offers_to() {
    let (mut phone, tokens, _) = at(FILES);
    assert!(texts(&phone, "attachment-85").contains(&"Show image".to_owned()));
    assert!(ink(&mut phone, "attachment-85").contains(&tokens.accent_text));
    assert!(has_icon(
        &mut phone,
        "attachment-85",
        Icon::Image,
        tokens.text_secondary
    ));
    phone.press("attachment-85-show");
    assert_eq!(phone.sent(), [Command::ShowImage(85)]);
}

#[test]
fn a_message_on_its_way_is_fainter_and_one_that_failed_says_why() {
    let (mut phone, tokens, _) = at(FAILED);
    // How much of a layer shows the toolkit does not tell.
    let sending = format!("message-{SENDING}");
    assert!(phone.window.has_class(&sending, "sending"));
    let row = format!("message-{FAILED}");
    assert!(!phone.window.has_class(&row, "sending"));
    let why = format!("{row}-failure");
    assert_eq!(
        phone.window.text(&why),
        "Not sent. This channel is in slow mode."
    );
    assert_eq!(ink(&mut phone, &why), [tokens.danger_label]);
    assert!(has_icon(
        &mut phone,
        &row,
        Icon::Warning,
        tokens.danger_icon
    ));
    let retry = format!("{row}-retry");
    assert_eq!(texts(&phone, &retry), ["Try again"]);
    assert_eq!(phone.bounds(&retry).3, 44.0);
    phone.press(&retry);
    assert_eq!(phone.sent(), [Command::RetryMessage(MessageId(FAILED))]);
    assert!(!phone.exists(&why), "the core sent it");
}

#[test]
fn nothing_of_a_message_is_pressed_while_the_party_is_lost() {
    let (mut phone, ..) = at(REACTED);
    lose(&mut phone);
    let row = format!("message-{REACTED}");
    phone.sent();
    for part in ["picture", "reaction-0"] {
        phone.press(&format!("{row}-{part}"));
    }
    phone.long_press(&format!("{row}-text"));
    assert_eq!(phone.sent(), []);
    assert!(!phone.exists("phone-message-sheet"));
}

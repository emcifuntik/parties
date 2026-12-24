//! An image of a message that fills the phone: what is over it, how it is
//! brought closer, and every way it goes.

mod common;

use common::{
    chat::{IMAGES, kinds, open_at},
    close,
    looks::{SIZES, has_icon, ink, is_filled, painted_in, restless, texts},
    phone::{Phone, SIZE},
    room::{lose, tap},
};
use lurq::{app::events::TouchPhase, layout::quad::QuadContent};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::{CHANNEL_GENERAL, sample_picture},
    model::{Attachment, ChatItem, MessageId, ShellState, Transfer},
    theme::Tokens,
};

const PARTS: [&str; 3] = [
    "phone-image-close",
    "phone-image-author",
    "phone-image-download",
];

/// The chat whose two images came.
fn came() -> ShellState {
    let mut state = kinds();
    let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
    for file in &mut entry.attachments {
        if let Attachment::Image { picture, .. } = file {
            *picture = Some(sample_picture());
        }
    }
    state
}

/// A phone the first image fills.
fn filled(size: (u32, u32)) -> Phone {
    let mut phone = open_at(came(), size);
    let (x, y, width, height) = phone.bounds("phone-messages");
    let middle = (x + width / 2.0, y + height / 2.0);
    for _ in 0..40 {
        if phone.exists("attachment-71") {
            let (_, at, _, high) = phone.bounds("attachment-71");
            let centre = at + high / 2.0;
            if centre > y && centre < y + height {
                break;
            }
        }
        phone.scroll(middle, -height * 0.5);
    }
    quick(&mut phone, "attachment-71");
    assert!(phone.exists("phone-image"), "{size:?}");
    phone.sent();
    phone
}

/// Presses `id`, and waits less than what lies over the image stays.
fn quick(phone: &mut Phone, id: &str) {
    phone.window.click(id);
    phone.advance(600);
    phone.advance(600);
}

/// Where the picture is painted.
fn picture(phone: &mut Phone) -> (f32, f32, f32, f32) {
    let painted = phone.window.tree.painted_quads();
    let shown = painted
        .iter()
        .rev()
        .find(|quad| matches!(quad.content, QuadContent::Image { .. }))
        .expect("a picture");
    let scale = shown.transform.a;
    (shown.x, shown.y, shown.width * scale, shown.height * scale)
}

fn pinch(phone: &mut Phone, from: f32, to: f32) {
    let tree = &mut phone.window.tree;
    let (x, y) = (195.0, 420.0);
    tree.finger(1, TouchPhase::Start, x - from, y, None);
    tree.finger(2, TouchPhase::Start, x + from, y, None);
    for step in 1..=10 {
        let apart = from + (to - from) * step as f32 / 10.0;
        tree.finger(1, TouchPhase::Move, x - apart, y, None);
        tree.finger(2, TouchPhase::Move, x + apart, y, None);
    }
    tree.finger(1, TouchPhase::End, x - to, y, None);
    tree.finger(2, TouchPhase::End, x + to, y, None);
    phone.settle();
}

#[test]
fn an_image_fills_every_window_and_says_who_sent_it() {
    for size in SIZES {
        let mut phone = filled(size);
        let tokens = Tokens::for_light(phone.window.model.light());
        let window = (size.0 as f32, size.1 as f32);
        assert_eq!(
            phone.bounds("phone-image-ground"),
            (0.0, 0.0, window.0, window.1)
        );
        assert!(is_filled(
            &mut phone,
            "phone-image-ground",
            tokens.behind_video
        ));
        let (_, _, width, height) = picture(&mut phone);
        assert!(
            close(width, window.0) || close(height, window.1),
            "{size:?}"
        );
        assert!(width <= window.0 + 0.01 && height <= window.1 + 0.01);
        assert_eq!(texts(&phone, "phone-image-author"), ["IceTroll"]);
        assert_eq!(ink(&mut phone, "phone-image-author"), [tokens.text]);
        assert!(has_icon(
            &mut phone,
            "phone-image-close",
            Icon::Close,
            tokens.text
        ));
        assert!(has_icon(
            &mut phone,
            "phone-image-download",
            Icon::Download,
            tokens.text
        ));
        for id in PARTS {
            let (x, y, width, height) = phone.bounds(id);
            assert!(x >= 0.0 && y >= 0.0, "{id} at {size:?}");
            assert!(x + width <= window.0 && y + height <= window.1);
            assert!(height >= 44.0);
        }
        // The page behind is off stage.
        let painted = phone.window.tree.painted_quads();
        let words = painted.iter().filter_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(words.collect::<Vec<_>>(), ["IceTroll"], "{size:?}");
        assert_eq!(restless(&mut phone), 0);
    }
}

#[test]
fn it_goes_by_its_button_a_swipe_down_and_back() {
    let ways: [fn(&mut Phone); 3] = [
        |phone| quick(phone, "phone-image-close"),
        |phone| phone.swipe((195.0, 300.0), (195.0, 560.0)),
        |phone| assert!(phone.back()),
    ];
    for way in ways {
        let mut phone = filled(SIZE);
        way(&mut phone);
        assert!(!phone.exists("phone-image"));
        assert_eq!(phone.title(), "clips-and-links", "the page is under it");
        assert!(phone.exists("attachment-71"));
        assert_eq!(phone.sent(), []);
    }
}

#[test]
fn two_fingers_bring_it_up_to_four_times_as_close() {
    let mut phone = filled(SIZE);
    let whole = picture(&mut phone);
    pinch(&mut phone, 40.0, 80.0);
    let twice = picture(&mut phone);
    let closer = twice.2 / whole.2;
    assert!((1.5..=2.0).contains(&closer), "{whole:?} {twice:?}");
    // One finger moves a large picture, and does not send it away.
    phone.swipe((195.0, 300.0), (195.0, 560.0));
    assert!(phone.exists("phone-image"));
    for _ in 0..4 {
        pinch(&mut phone, 40.0, 160.0);
    }
    assert!((picture(&mut phone).2 / whole.2 - 4.0).abs() < 0.05);
    for _ in 0..4 {
        pinch(&mut phone, 160.0, 40.0);
    }
    assert!((picture(&mut phone).2 / whole.2 - 1.0).abs() < 0.01);
}

#[test]
fn a_tap_shows_and_hides_what_is_over_it() {
    let mut phone = filled(SIZE);
    let mut tapped = |are_shown: bool| {
        tap(&mut phone, (195.0, 420.0));
        // They fade out.
        phone.advance(500);
        phone.advance(500);
        for id in PARTS {
            assert_eq!(phone.exists(id), are_shown, "{id}");
        }
        assert!(phone.exists("phone-image-picture"));
    };
    tapped(false);
    tapped(true);
    phone.settle();
    for id in PARTS {
        assert!(!phone.exists(id), "{id} goes by itself");
    }
}

#[test]
fn its_file_is_saved_from_there_and_the_button_follows() {
    let mut phone = filled(SIZE);
    let tokens = Tokens::for_light(phone.window.model.light());
    phone.slow_core();
    let save = "phone-image-download";
    quick(&mut phone, save);
    assert_eq!(phone.sent(), [Command::DownloadAttachment(71)]);
    let set = |phone: &mut Phone, now: Transfer| {
        phone.begin(|state| {
            let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
            let Attachment::Image { download, .. } = &mut entry.attachments[0] else {
                unreachable!()
            };
            *download = now;
        });
    };
    set(&mut phone, Transfer::Running(30));
    assert!(has_icon(&mut phone, save, Icon::Close, tokens.text));
    quick(&mut phone, save);
    assert_eq!(phone.sent(), [Command::CancelDownload(71)]);
    set(&mut phone, Transfer::Done);
    assert!(has_icon(&mut phone, save, Icon::Check, tokens.accent));
    quick(&mut phone, save);
    assert_eq!(phone.sent(), []);
    set(&mut phone, Transfer::Failed);
    assert!(has_icon(&mut phone, save, Icon::Retry, tokens.danger_icon));
    // Nothing comes from a party that is lost.
    lose(&mut phone);
    assert!(phone.exists("phone-image"), "it is here already");
    tap(&mut phone, (195.0, 420.0));
    phone.advance(500);
    quick(&mut phone, save);
    assert_eq!(phone.sent(), []);
    assert!(phone.window.has_class(save, "dim"));
    assert!(!painted_in(&mut phone, save).is_empty());
}

#[test]
fn it_goes_with_its_message_its_file_and_its_channel() {
    let ways: [fn(&mut ShellState); 4] = [
        |state| {
            state.chat.items.retain(
                |item| !matches!(item, ChatItem::Message(entry) if entry.id == MessageId(IMAGES)),
            );
        },
        |state| {
            let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
            entry.attachments.remove(0);
        },
        |state| {
            state.selected_channel = CHANNEL_GENERAL;
            state.chat.channel = CHANNEL_GENERAL;
        },
        |state| state.switcher.connected = None,
    ];
    for (number, way) in ways.into_iter().enumerate() {
        let mut phone = filled(SIZE);
        phone.change(way);
        assert!(!phone.exists("phone-image"), "way {number}");
        // It does not come again with what is there next.
        phone.change(|state| *state = came());
        assert!(!phone.exists("phone-image"), "way {number}");
        assert_eq!(restless(&mut phone), 0);
    }
}

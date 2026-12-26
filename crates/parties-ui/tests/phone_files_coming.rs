//! Files the user chose for a message and that are not here yet: what stands
//! over the composer meanwhile, and what can be done.

mod common;

use common::{
    looks::{SIZES, cut, has_icon, is_surface, look, painted_in, texts},
    phone::Phone,
    phone_chat::{keyboard, kinds, messages, open, open_at},
    room::lose,
};
use lurq::layout::quad::QuadContent;
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::CHANNEL_GENERAL,
    model::{FilesComing, ShellState, Transfer, Upload},
    theme::{Surface, Tokens, tokens::RADIUS_CONTROL},
};

const CARD: &str = "phone-uploads-coming";
const LINE: &str = "phone-uploads";
const ATTACH: &str = "phone-attach";
const SEND: &str = "phone-send";
const WORDS: [&str; 2] = ["Getting your files", "Photos can take a while"];

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

fn file(id: u64, state: Transfer) -> Upload {
    Upload::named(id, &format!("clip-{id}.mp4"), "48 MB", state)
}

fn coming(state: &mut ShellState) {
    state.chat.files_coming = FilesComing::Here;
}

/// A chat with `files`, and more that were chosen a while ago.
fn waiting(files: impl IntoIterator<Item = Upload>) -> Phone {
    let mut phone = open(messages(1, 30));
    let files = files.into_iter().collect();
    phone.change(|state| state.chat.uploads = files);
    phone.change(coming);
    assert!(phone.exists(CARD));
    phone.sent();
    phone
}

/// The words of the card, which begins with a glyph for its ring.
fn said(phone: &Phone) -> Vec<String> {
    texts(phone, CARD).split_off(1)
}

/// The files that were chosen are here, and have their cards.
fn came(state: &mut ShellState) {
    state.chat.files_coming = FilesComing::No;
    state.chat.uploads = vec![file(1, Transfer::Running(0))];
}

fn write(phone: &mut Phone, text: &str) {
    phone.window.model.draft_signal().set(text.to_owned());
    phone.settle();
}

#[test]
fn the_card_comes_once_it_has_lasted_and_goes_for_those_of_the_files() {
    let mut phone = open(messages(1, 30));
    phone.begin(coming);
    assert!(!phone.exists(LINE), "most are here by then");
    phone.advance(280);
    assert!(!phone.exists(CARD));
    phone.advance(40);
    assert!(phone.exists(CARD));
    assert_eq!(said(&phone), WORDS);
    phone.begin(came);
    // In the same frame.
    assert!(!phone.exists(CARD) && phone.exists("phone-upload-1"));

    // The next ones have their own while.
    phone.settle();
    phone.begin(coming);
    phone.advance(280);
    assert!(!phone.exists(CARD));
    phone.settle();
    assert!(phone.exists(CARD));
}

#[test]
fn files_that_are_here_at_once_bring_no_card() {
    let mut phone = open(messages(1, 30));
    phone.begin(coming);
    phone.advance(200);
    assert!(!phone.exists(LINE));
    phone.begin(|state| state.chat.files_coming = FilesComing::No);
    for _ in 0..5 {
        phone.advance(100);
        assert!(!phone.exists(CARD) && !phone.exists(LINE));
    }
}

#[test]
fn it_stands_after_the_files_and_has_a_ring_and_two_lines() {
    let mut phone = waiting([file(1, Transfer::Done)]);
    let tokens = tokens(&phone);
    let surface = Surface {
        radius: RADIUS_CONTROL,
        ..tokens.card
    };
    assert!(is_surface(&mut phone, CARD, surface, RADIUS_CONTROL));
    let (line, file) = (phone.bounds(LINE), phone.bounds("phone-upload-1"));
    let (x, y, width, height) = phone.bounds(CARD);
    assert_eq!((line.3, height), (56.0, 44.0));
    assert_eq!((x, y), (file.0 + file.2 + 8.0, file.1));

    let quads = painted_in(&mut phone, CARD);
    let words: Vec<_> = quads
        .iter()
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, style, .. } => Some((text.as_str(), style.color, quad.x)),
            _ => None,
        })
        .skip(1)
        .collect();
    // 10 to the box of the ring, 28 for that, and 8 to the words.
    let left = x + 46.0;
    assert_eq!(
        words,
        [
            (WORDS[0], tokens.text, left),
            (WORDS[1], tokens.text_secondary, left)
        ]
    );
    let widest = quads
        .iter()
        .filter(|quad| matches!(quad.content, QuadContent::Text { .. }))
        .map(|quad| quad.width)
        .fold(0.0, f32::max);
    assert!((width - (46.0 + widest + 14.0)).abs() < 1.5, "{width}");
    let track = quads.iter().find(|quad| {
        let line = quad.border.and_then(|border| border.top);
        line.is_some_and(|line| line.color == tokens.switch_track && line.width == 2.0)
    });
    let track = track.expect("the ring");
    assert_eq!((track.width, track.height, track.x), (20.0, 20.0, x + 14.0));
}

#[test]
fn it_is_nothing_to_press() {
    let mut phone = waiting([]);
    let secondary = tokens(&phone).text_secondary;
    assert!(!has_icon(&mut phone, CARD, Icon::Close, secondary));
    let (x, y, width, height) = phone.bounds(CARD);
    for share in [0.05, 0.5, 0.95] {
        phone.tap((x + width * share, y + height / 2.0));
    }
    assert_eq!(phone.sent(), []);
    assert!(phone.exists(CARD));
}

#[test]
fn nothing_more_is_attached_meanwhile_and_what_is_there_is_sent() {
    let mut phone = open(messages(1, 30));
    phone.press(ATTACH);
    assert_eq!(phone.sent(), [Command::AttachFile]);
    phone.change(|state| state.chat.uploads.clear());

    // From the choice on, before the card.
    phone.begin(coming);
    assert!(phone.window.has_class(ATTACH, "dim"));
    phone.settle();
    phone.press(ATTACH);
    assert_eq!(phone.sent(), []);
    assert!(phone.window.has_class(SEND, "inert"), "nothing to send");
    write(&mut phone, "Look at these");
    phone.press(SEND);
    assert_eq!(phone.sent(), [Command::SendDraft]);
    assert!(phone.exists(CARD), "those go with the next message");
    phone.change(|state| state.chat.uploads = vec![file(1, Transfer::Done)]);
    phone.press(SEND);
    assert_eq!(phone.sent(), [Command::SendDraft]);

    phone.change(came);
    assert!(!phone.window.has_class(ATTACH, "dim"));
    phone.press(ATTACH);
    assert_eq!(phone.sent(), [Command::AttachFile]);
}

#[test]
fn the_card_is_in_the_channel_of_its_files_and_attach_is_off_in_every_one() {
    let mut phone = waiting([]);
    phone.press("phone-back");
    phone.press(&format!("phone-chat-{}", CHANNEL_GENERAL.0));
    assert_eq!(phone.window.model.chat().channel, CHANNEL_GENERAL);
    assert!(!phone.exists(CARD) && !phone.exists(LINE));
    assert!(phone.window.has_class(ATTACH, "dim"));
    phone.sent();
    phone.press(ATTACH);
    assert_eq!(phone.sent(), []);
    write(&mut phone, "Hello");
    phone.press(SEND);
    assert_eq!(phone.sent(), [Command::SendDraft]);

    phone.press("phone-back");
    phone.press("phone-chat-2");
    assert!(phone.exists(CARD));
    // Another tab and back.
    phone.press("phone-tab-you");
    phone.press("phone-tab-chat");
    assert!(phone.exists(CARD));
}

#[test]
fn it_stays_while_the_party_is_lost() {
    let mut phone = waiting([]);
    lose(&mut phone);
    assert!(phone.exists(CARD));
    assert_eq!(said(&phone), WORDS);
}

#[test]
fn it_fits_every_window_with_and_without_the_keyboard() {
    for size in SIZES {
        for wide in [false, true] {
            let mut phone = open_at(kinds(), size);
            if wide {
                phone.wider_texts();
            }
            phone.change(coming);
            look(&mut phone, "files on their way", false);
            assert_eq!(cut(&phone), [] as [String; 0], "{size:?}");
            let (x, _, width, _) = phone.bounds(CARD);
            assert!(x + width <= size.0 as f32, "{size:?}");
            phone.safe_area(keyboard(size));
            look(&mut phone, "files on their way over the keyboard", false);
        }
    }
}

/// lurq keeps the names only for the tools of a test build.
#[cfg(feature = "mcp")]
#[test]
fn it_is_said_to_who_does_not_see_it() {
    let mut phone = open(messages(1, 30));
    phone.change(coming);
    let mut said = |id: &str, what: &str| {
        let element = phone.window.tree.get_element_by_id_mut(id).expect(id);
        element.description(what).unwrap_or_default()
    };
    assert_eq!(said(CARD, "a11y_role"), "status");
    assert_eq!(said(CARD, "a11y_name"), WORDS.join(", "));
    assert_eq!(said(ATTACH, "a11y_name"), "Attach a file");
}

//! The viewer of a picture on the phone: what it draws in every state, what
//! lies over the picture, and for how long.

mod common;

use common::{
    close,
    looks::{SIZES, fills, has_icon, is_filled, is_surface, look, restless, texts},
    phone::{Phone, SIZE},
    phone_chat::IMAGES,
    room::{is_apart, tap},
    viewer::{
        FIRST, NEXT, PARTS, SAVE, ZOOM, at_picture, bring_parts, came, comes, double_tap, is_open,
        opened, painted, parts, picture, ready, run, saving, tap_at, tap_beside, viewer, written,
    },
};
use parties_ui::{
    Command,
    components::icon::Icon,
    model::{Attachment, FullPicture, MessageId, Transfer},
    theme::{
        Tokens,
        tokens::{RADIUS_BLOCK, RADIUS_CONTROL},
    },
};

const CLOSE: &str = "phone-viewer-close";
const LOADING: &str = "phone-viewer-loading";
const PROBLEM: &str = "phone-viewer-problem";
/// The windows of the drawings.
const DRAWN: [(u32, u32); 3] = [(360, 640), (390, 844), (844, 390)];

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

/// Beside what lies over the picture and beside the picture.
fn beside(size: (u32, u32)) -> (f32, f32) {
    (size.0 as f32 / 2.0, size.1 as f32 * 0.7)
}

// --- The picture ---

#[test]
fn the_picture_stands_whole_in_the_middle_and_is_never_drawn_larger() {
    // The table of the drawings.
    let sizes = [
        (DRAWN[0], [(360.0, 201.0), (360.0, 640.0), (96.0, 96.0)]),
        (DRAWN[1], [(390.0, 218.0), (390.0, 693.0), (96.0, 96.0)]),
        (DRAWN[2], [(699.0, 390.0), (219.0, 390.0), (96.0, 96.0)]),
    ];
    for (window, found) in sizes {
        let mut phone = opened(1, window);
        let pictures = [(1376, 768), (1080, 1920), (96, 96)];
        for (pixels, (width, height)) in pictures.into_iter().zip(found) {
            comes(&mut phone, FIRST, pixels);
            phone.settle();
            let now = picture(&phone);
            let what = format!("{pixels:?} in {window:?}: {now:?}");
            assert!((now.2 - width).abs() < 1.0, "{what}");
            assert!((now.3 - height).abs() < 1.0, "{what}");
            let middle = (now.0 + now.2 / 2.0, now.1 + now.3 / 2.0);
            assert!((middle.0 - window.0 as f32 / 2.0).abs() < 0.5, "{what}");
            assert!((middle.1 - window.1 as f32 / 2.0).abs() < 0.5, "{what}");
        }
        let ground = phone.bounds("phone-viewer");
        assert_eq!(ground, (0.0, 0.0, window.0 as f32, window.1 as f32));
        let black = tokens(&phone).behind_video;
        assert!(is_filled(&mut phone, "phone-viewer", black));
        assert_eq!(restless(&mut phone), 0);
    }
}

#[test]
fn the_full_picture_takes_the_place_of_its_small_copy() {
    let mut phone = opened(1, SIZE);
    let id = "phone-viewer-picture-71";
    assert!(phone.window.has_class(id, "small"));
    run(&mut phone, 300);
    let small = picture(&phone);
    // Its place is that of the full one, whose size the state says before.
    let (_, _, width, height) = phone.bounds(id);
    assert!(close(width, 390.0) && (height - 218.0).abs() < 0.5);
    comes(&mut phone, FIRST, (1376, 768));
    phone.settle();
    assert!(phone.window.has_class(id, "full"));
    let full = picture(&phone);
    assert!((full.1 - small.1).abs() < 1.0, "{small:?} {full:?}");
    assert!((full.3 - small.3).abs() < 1.0, "{small:?} {full:?}");
}

#[test]
fn a_picture_that_takes_long_says_how_far_it_is() {
    for has_copy in [true, false] {
        let mut state = came(1);
        let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
        if let Attachment::Image { picture, .. } = &mut entry.attachments[0]
            && !has_copy
        {
            *picture = None;
        }
        let mut phone = at_picture(state, SIZE, FIRST);
        phone.window.click("attachment-71");
        phone.advance(100);
        assert!(is_open(&mut phone));
        assert!(!phone.exists(LOADING), "one that is held shows no flash");
        phone.advance(150);
        phone.advance(16);
        assert!(phone.exists(LOADING));
        let colors = tokens(&phone);
        assert!(is_surface(
            &mut phone,
            LOADING,
            colors.overlay_chip,
            RADIUS_BLOCK
        ));
        assert_eq!(texts(&phone, LOADING), ["Loading", "42%"]);
        let (x, y, width, height) = phone.bounds(LOADING);
        assert!(close(width, 200.0) && close(x, 95.0));
        assert!((y + height / 2.0 - 422.0).abs() < 0.5);
        let line = 200.0 - 24.0;
        assert_eq!(
            fills(&mut phone, LOADING, (line, 3.0)),
            [colors.switch_track]
        );
        assert_eq!(
            fills(&mut phone, LOADING, (line * 0.42, 3.0)),
            [colors.accent]
        );
        let shown = painted(&phone).len();
        assert_eq!(shown, usize::from(has_copy), "the ground is black without");
        // There is nothing to bring closer without a copy.
        assert_eq!(phone.window.has_class(ZOOM, "dim"), !has_copy);
        // What waits stays, and a tap goes through the card to the picture.
        phone.settle();
        assert!(phone.exists(CLOSE));
        tap(&mut phone, (195.0, 422.0));
        phone.advance(500);
        assert!(!phone.exists(CLOSE));
        comes(&mut phone, FIRST, (1376, 768));
        phone.advance(500);
        assert!(!phone.exists(LOADING));
    }
}

#[test]
fn a_picture_that_did_not_load_is_asked_for_again() {
    for size in DRAWN {
        let mut phone = opened(2, size);
        viewer(&mut phone, |viewer| viewer.full = FullPicture::Failed);
        phone.settle();
        let colors = tokens(&phone);
        assert_eq!(
            texts(&phone, PROBLEM),
            [
                "The picture did not load",
                "Check your connection, then try again.",
                "Try again"
            ]
        );
        assert!(has_icon(
            &mut phone,
            PROBLEM,
            Icon::Warning,
            colors.danger_icon
        ));
        assert!(has_icon(
            &mut phone,
            "phone-viewer-retry",
            Icon::Retry,
            colors.text
        ));
        assert_eq!(phone.bounds(PROBLEM).2, 340.0_f32.min(size.0 as f32 - 24.0));
        assert_eq!(
            parts(&mut phone),
            [CLOSE, "phone-viewer-from", "phone-viewer-steps", SAVE],
            "there is nothing to bring closer"
        );
        let card = phone.bounds(PROBLEM);
        for id in parts(&mut phone) {
            assert!(is_apart(card, phone.bounds(id)), "{id} at {size:?}");
        }
        look(&mut phone, "a picture that did not load", false);
        // Nothing is brought closer.
        let before = picture(&phone);
        double_tap(&mut phone, beside(size));
        assert_eq!(picture(&phone), before);
        phone.sent();
        tap_at(&mut phone, "phone-viewer-retry");
        assert_eq!(phone.sent(), [Command::RetryPicture]);
        assert!(!phone.exists(PROBLEM));
    }
}

#[test]
fn a_file_that_cannot_be_shown_is_saved_from_its_card() {
    let mut phone = opened(1, SIZE);
    viewer(&mut phone, |viewer| viewer.full = FullPicture::NotShown);
    phone.settle();
    let colors = tokens(&phone);
    assert_eq!(
        texts(&phone, PROBLEM),
        [
            "This picture cannot be shown here",
            "Save it and open it in another app.",
            "Save"
        ]
    );
    assert_eq!(parts(&mut phone), [CLOSE, "phone-viewer-from", SAVE]);
    let (card, save) = (phone.bounds(PROBLEM), phone.bounds(SAVE));
    assert!(!is_apart(card, save), "the one button that saves is there");
    assert!(has_icon(&mut phone, SAVE, Icon::Download, colors.text));
    phone.slow_core();
    tap_at(&mut phone, SAVE);
    assert_eq!(phone.sent(), [Command::DownloadAttachment(FIRST)]);
    saving(&mut phone, Transfer::Running(30));
    assert_eq!(texts(&phone, SAVE), ["30%"]);
    tap_at(&mut phone, SAVE);
    assert_eq!(phone.sent(), [Command::CancelDownload(FIRST)]);
    saving(&mut phone, Transfer::Done);
    assert_eq!(texts(&phone, SAVE), ["Saved"]);
    saving(&mut phone, Transfer::Failed);
    assert_eq!(texts(&phone, SAVE), ["Not saved"]);
}

// --- What lies over it ---

#[test]
fn what_lies_over_the_picture_stands_where_it_is_drawn() {
    let edges = [(12.0, 55.0, 42.0), (12.0, 55.0, 42.0), (59.0, 16.0, 29.0)];
    for (size, (side, top, bottom)) in DRAWN.into_iter().zip(edges) {
        let mut phone = ready(10, size);
        // The tenth: the longest count there is.
        for _ in 0..9 {
            phone.window.key("ArrowRight");
        }
        phone.settle();
        let last = FIRST + 9;
        comes(&mut phone, last, (1376, 768));
        saving(&mut phone, Transfer::Failed);
        phone.advance(16);
        let (width, height) = (size.0 as f32, size.1 as f32);
        assert_eq!(texts(&phone, "phone-viewer-count"), ["10 of 10"]);
        assert_eq!(texts(&phone, SAVE), ["Not saved"]);
        assert_eq!(parts(&mut phone), PARTS);
        assert_eq!(
            phone.bounds(CLOSE),
            (width - side - 44.0, top, 44.0, 44.0),
            "{size:?}"
        );
        let from = phone.bounds("phone-viewer-from");
        assert_eq!((from.0, from.1, from.3), (side, top, 44.0));
        assert!(from.2 <= width - 2.0 * side - 52.0);
        let low = height - bottom - 44.0;
        let steps = phone.bounds("phone-viewer-steps");
        assert_eq!((steps.0, steps.1, steps.3), (side, low, 44.0));
        let save = phone.bounds(SAVE);
        assert!(close(save.0 + save.2, width - side), "{save:?} at {size:?}");
        assert_eq!((save.1, save.3), (low, 44.0));
        let zoom = phone.bounds(ZOOM);
        assert!(close(zoom.0 + 52.0, save.0) && zoom.2 == 44.0, "{zoom:?}");
        for (index, one) in PARTS.into_iter().enumerate() {
            for other in &PARTS[index + 1..] {
                let apart = is_apart(phone.bounds(one), phone.bounds(other));
                assert!(apart, "{one} and {other} at {size:?}");
            }
        }
        look(&mut phone, "the viewer", false);
    }
}

#[test]
fn the_cross_stands_in_the_middle_of_the_ring() {
    let mut phone = ready(1, DRAWN[0]);
    saving(&mut phone, Transfer::Running(34));
    let (x, y, width, height) = phone.bounds("phone-viewer-ring");
    assert_eq!((width, height), (30.0, 30.0));
    let cross = phone.bounds("phone-viewer-cross");
    assert_eq!(cross, (x + 7.0, y + 7.0, 16.0, 16.0));
}

#[test]
fn nothing_overlaps_in_any_window() {
    for size in SIZES {
        let mut phone = ready(10, size);
        saving(&mut phone, Transfer::Running(100));
        assert_eq!(parts(&mut phone), PARTS, "{size:?}");
        for (index, one) in PARTS.into_iter().enumerate() {
            let (x, y, width, height) = phone.bounds(one);
            assert!(x >= 0.0 && y >= 0.0, "{one} at {size:?}");
            assert!(x + width <= size.0 as f32 && y + height <= size.1 as f32);
            for other in &PARTS[index + 1..] {
                let apart = is_apart(phone.bounds(one), phone.bounds(other));
                assert!(apart, "{one} and {other} at {size:?}");
            }
        }
        look(&mut phone, "the viewer", false);
    }
}

#[test]
fn it_says_who_sent_the_picture_and_when() {
    let mut phone = ready(1, SIZE);
    let colors = tokens(&phone);
    let from = "phone-viewer-from";
    assert_eq!(
        texts(&phone, from)[texts(&phone, from).len() - 2..],
        ["IceTroll", "Today, 18:41"]
    );
    assert_eq!(
        written(&mut phone, "phone-viewer-when"),
        [colors.text_secondary]
    );
    assert!(is_surface(
        &mut phone,
        from,
        colors.overlay_chip,
        RADIUS_CONTROL
    ));
    assert_eq!(parts(&mut phone), [CLOSE, from, ZOOM, SAVE], "it is alone");
    // The name gives way, and nothing else.
    viewer(&mut phone, |viewer| {
        viewer.author = "Somebody with a name that is far too long for a phone".to_owned();
    });
    let (x, _, width, _) = phone.bounds(from);
    assert!(x + width <= phone.bounds(CLOSE).0 - 8.0);
    look(&mut phone, "a long name", true);
}

#[test]
fn a_tap_shows_and_hides_what_is_over_it() {
    let mut phone = ready(2, SIZE);
    let mut tapped = |are_shown: bool| {
        tap_beside(&mut phone);
        for id in PARTS {
            assert_eq!(phone.exists(id), are_shown, "{id}");
        }
        assert!(is_open(&mut phone));
    };
    tapped(false);
    tapped(true);
    phone.settle();
    assert_eq!(parts(&mut phone), [""; 0], "they go by themselves");
}

#[test]
fn what_is_over_it_stays_while_there_is_something_to_wait_for() {
    let mut phone = opened(2, SIZE);
    let stays = |phone: &mut Phone, why: &str| {
        phone.settle();
        assert!(phone.exists(CLOSE), "{why}");
    };
    stays(&mut phone, "on its way");
    comes(&mut phone, FIRST, (1376, 768));
    // Three seconds from then on.
    phone.advance(2500);
    assert!(phone.exists(CLOSE));
    saving(&mut phone, Transfer::Running(30));
    stays(&mut phone, "being saved");
    saving(&mut phone, Transfer::Failed);
    stays(&mut phone, "not saved");
    saving(&mut phone, Transfer::Idle);
    phone.settle();
    assert!(!phone.exists(CLOSE));
    // What went wrong is seen, although they were gone.
    saving(&mut phone, Transfer::Failed);
    stays(&mut phone, "not saved");
    saving(&mut phone, Transfer::Idle);
    phone.settle();
    assert!(!phone.exists(CLOSE));
    for full in [FullPicture::Failed, FullPicture::NotShown] {
        viewer(&mut phone, |viewer| viewer.full = full);
        stays(&mut phone, "not there");
    }
}

#[test]
fn a_press_on_one_of_them_keeps_them_for_as_long_again() {
    let mut phone = ready(2, SIZE);
    phone.advance(2000);
    tap_at(&mut phone, ZOOM);
    phone.advance(2000);
    assert!(phone.exists(ZOOM), "less than three seconds after it");
    phone.settle();
    assert!(!phone.exists(ZOOM), "a finger leaves the keyboard in none");
    bring_parts(&mut phone);
    tap_at(&mut phone, NEXT);
    comes(&mut phone, FIRST + 1, (1376, 768));
    phone.advance(2500);
    assert!(phone.exists(NEXT), "another picture is there");
    phone.settle();
    assert!(!phone.exists(NEXT));
}

/// lurq keeps the names only for the tools of a test build.
#[cfg(feature = "mcp")]
#[test]
fn what_is_drawn_has_names() {
    let mut phone = ready(2, SIZE);
    let name = |phone: &mut Phone, id: &str| {
        let element = phone.window.tree.get_element_by_id_mut(id).expect(id);
        element.description("a11y_name").unwrap_or_default()
    };
    let sent = "IceTroll · Today, 18:41";
    let file = name(&mut phone, "phone-viewer");
    assert!(!file.is_empty());
    let picture = [file.as_str(), sent, "1 of 2"].join(", ");
    assert_eq!(name(&mut phone, "phone-viewer-picture-71"), picture);
    assert_eq!(name(&mut phone, CLOSE), "Close");
    assert_eq!(
        name(&mut phone, common::viewer::PREVIOUS),
        "Previous picture"
    );
    assert_eq!(name(&mut phone, NEXT), "Next picture");
    let (closer, save) = (name(&mut phone, ZOOM), name(&mut phone, SAVE));
    assert!(save.contains(&file), "{save}");
    tap_at(&mut phone, ZOOM);
    assert_ne!(name(&mut phone, ZOOM), closer);
    saving(&mut phone, Transfer::Running(30));
    assert_ne!(name(&mut phone, SAVE), save);
    viewer(&mut phone, |viewer| viewer.full = FullPicture::Coming(42));
    phone.advance(300);
    phone.advance(16);
    assert_eq!(name(&mut phone, LOADING), "Loading 42%");
    viewer(&mut phone, |viewer| viewer.full = FullPicture::Failed);
    let why = "The picture did not load. Check your connection, then try again.";
    assert_eq!(name(&mut phone, PROBLEM), why);
}

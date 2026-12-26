//! The viewer of a picture on the phone: how it opens, how it saves the picture,
//! and every way it goes.

mod common;

use common::{
    looks::{has_icon, restless, texts},
    phone::{KEYBOARD, Phone, SIZE},
    phone_chat::IMAGES,
    room::{lose, tap},
    viewer::{
        FIRST, NEXT, PARTS, PREVIOUS, SAVE, ZOOM, at_picture, bring_parts, came, came_bare, comes,
        is_open, opened_in, parts, place, ready, remove, run, saving, tap_at, viewer, written,
    },
};
use parties_ui::{
    Command,
    components::icon::Icon,
    fixtures::CHANNEL_GENERAL,
    model::{Attachment, FullPicture, MessageId, PictureViewer, ShellState, Transfer},
    theme::Tokens,
};

const CLOSE: &str = "phone-viewer-close";
const PROBLEM: &str = "phone-viewer-problem";

fn tokens(phone: &Phone) -> Tokens {
    Tokens::for_light(phone.window.model.light())
}

// --- Opening ---

#[test]
fn a_tap_opens_a_picture_in_every_state_and_saves_nothing() {
    let states = [
        Transfer::Idle,
        Transfer::Running(30),
        Transfer::Done,
        Transfer::Failed,
    ];
    for now in states {
        for has_copy in [true, false] {
            let mut state = came(2);
            let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
            let Attachment::Image {
                download, picture, ..
            } = &mut entry.attachments[0]
            else {
                unreachable!()
            };
            *download = now;
            if !has_copy {
                *picture = None;
            }
            let mut phone = at_picture(state, SIZE, FIRST);
            phone.sent();
            tap_at(&mut phone, "attachment-71");
            assert_eq!(phone.sent(), [Command::OpenPicture(FIRST)], "{now:?}");
            assert!(is_open(&mut phone), "{now:?}, {has_copy}");
        }
    }
}

#[test]
fn it_opens_without_the_keyboard_and_the_draft_stays() {
    let mut state = came(1);
    state.draft = "not sent yet".to_owned();
    let mut phone = at_picture(state, SIZE, FIRST);
    phone.press("phone-composer-input");
    phone.safe_area(KEYBOARD);
    let up = phone.window.focused();
    assert!(up.is_some());
    phone.window.click("attachment-71");
    phone.advance(300);
    assert!(is_open(&mut phone));
    assert_ne!(
        phone.window.focused(),
        up,
        "the keyboard goes with the focus"
    );
    assert_eq!(phone.window.model.snapshot().draft, "not sent yet");
}

#[test]
fn a_second_tap_of_the_one_that_opened_or_closed_it_does_nothing() {
    let mut phone = at_picture(came(2), SIZE, FIRST);
    let (x, y, width, height) = phone.bounds("attachment-71");
    let at = (x + width / 2.0, y + height / 2.0);
    phone.touch(at);
    phone.advance(120);
    assert!(is_open(&mut phone));
    let there = parts(&mut phone);
    phone.touch(at);
    phone.advance(60);
    phone.advance(60);
    assert_eq!(parts(&mut phone), there, "it was meant for the chat");

    phone.advance(500);
    phone.sent();
    let (x, y, width, height) = phone.bounds(CLOSE);
    let at = (x + width / 2.0, y + height / 2.0);
    phone.touch(at);
    phone.advance(120);
    assert_eq!(phone.sent(), [Command::ClosePicture]);
    phone.touch(at);
    phone.settle();
    assert_eq!(phone.title(), "clips-and-links");
    assert_eq!(phone.sent(), [], "a button of the page is there");
}

// --- Saving ---

#[test]
fn the_button_says_how_far_saving_is() {
    let mut phone = ready(1, SIZE);
    let colors = tokens(&phone);
    phone.slow_core();
    let right = |phone: &mut Phone| {
        let (x, _, width, height) = phone.bounds(SAVE);
        assert_eq!((x + width, height), (378.0, 44.0));
        width
    };
    assert!(has_icon(&mut phone, SAVE, Icon::Download, colors.text));
    assert_eq!(right(&mut phone), 44.0);
    tap_at(&mut phone, SAVE);
    assert_eq!(phone.sent(), [Command::DownloadAttachment(FIRST)]);

    saving(&mut phone, Transfer::Running(30));
    assert_eq!(texts(&phone, SAVE), ["30%"]);
    assert!(has_icon(&mut phone, SAVE, Icon::Close, colors.text));
    assert!(right(&mut phone) > 44.0);
    // All of it stops the save, also where the number is.
    let (x, y, _, height) = phone.bounds(SAVE);
    tap(&mut phone, (x + 6.0, y + height / 2.0));
    assert_eq!(phone.sent(), [Command::CancelDownload(FIRST)]);

    saving(&mut phone, Transfer::Failed);
    assert_eq!(texts(&phone, SAVE), ["Not saved"]);
    run(&mut phone, 300);
    assert_eq!(written(&mut phone, SAVE), [colors.danger_label]);
    assert!(has_icon(&mut phone, SAVE, Icon::Retry, colors.danger_label));
    right(&mut phone);
    tap_at(&mut phone, SAVE);
    assert_eq!(phone.sent(), [Command::DownloadAttachment(FIRST)]);
}

#[test]
fn it_says_saved_for_three_seconds_and_only_of_a_save_it_saw() {
    let mut phone = ready(2, SIZE);
    let colors = tokens(&phone);
    saving(&mut phone, Transfer::Running(90));
    saving(&mut phone, Transfer::Done);
    assert_eq!(texts(&phone, SAVE), ["Saved"]);
    assert!(has_icon(&mut phone, SAVE, Icon::Check, colors.accent));
    phone.sent();
    phone.window.click(SAVE);
    assert_eq!(phone.sent(), [], "it is saved, and that is all");
    phone.advance(2800);
    assert_eq!(texts(&phone, SAVE), ["Saved"]);
    phone.advance(400);
    bring_parts(&mut phone);
    assert!(has_icon(&mut phone, SAVE, Icon::Download, colors.text));
    phone.slow_core();
    tap_at(&mut phone, SAVE);
    assert_eq!(phone.sent(), [Command::DownloadAttachment(FIRST)]);

    // Not of the picture beside it, and not as it opens.
    let mut state = came(2);
    let entry = state.chat.message_mut(MessageId(IMAGES)).unwrap();
    for file in &mut entry.attachments {
        if let Attachment::Image { download, .. } = file {
            *download = Transfer::Done;
        }
    }
    let mut phone = at_picture(state, SIZE, FIRST);
    tap_at(&mut phone, "attachment-71");
    assert!(has_icon(&mut phone, SAVE, Icon::Download, colors.text));
    tap_at(&mut phone, NEXT);
    assert!(has_icon(&mut phone, SAVE, Icon::Download, colors.text));
}

#[test]
fn a_lost_party_closes_nothing_and_saves_nothing() {
    let mut phone = ready(2, SIZE);
    lose(&mut phone);
    assert!(is_open(&mut phone), "it is here already");
    assert!(!phone.exists(PROBLEM));
    bring_parts(&mut phone);
    phone.sent();
    assert!(phone.window.has_class(SAVE, "dim"));
    phone.window.click(SAVE);
    assert_eq!(phone.sent(), []);
    saving(&mut phone, Transfer::Failed);
    assert!(phone.window.has_class(SAVE, "dim"));
    phone.window.click(SAVE);
    assert_eq!(phone.sent(), []);
    saving(&mut phone, Transfer::Running(30));
    assert!(!phone.window.has_class(SAVE, "dim"));
    phone.window.click(SAVE);
    assert_eq!(phone.sent(), [Command::CancelDownload(FIRST)]);
}

// --- Closing ---

#[test]
fn it_goes_by_its_button_a_swipe_down_escape_and_back() {
    let ways: [fn(&mut Phone); 4] = [
        |phone| tap_at(phone, CLOSE),
        |phone| phone.swipe((195.0, 300.0), (195.0, 560.0)),
        |phone| assert!(phone.back()),
        |phone| phone.window.key("Escape"),
    ];
    let mut stayed = 0;
    for way in ways {
        let mut phone = ready(2, SIZE);
        let chat = phone.bounds("attachment-71");
        way(&mut phone);
        phone.settle();
        assert_eq!(phone.sent(), [Command::ClosePicture]);
        assert!(!is_open(&mut phone));
        assert_eq!(phone.title(), "clips-and-links", "the page is under it");
        // For the keyboard the picture is brought into view.
        if phone.window.focused().is_none() {
            assert_eq!(phone.bounds("attachment-71"), chat, "where it was");
            stayed += 1;
        }
    }
    assert_eq!(stayed, 3, "all but Escape");
}

#[test]
fn it_goes_with_its_message_its_file_and_its_channel() {
    let ways: [fn(&mut Phone); 5] = [
        |phone| {
            let model = &phone.window.model;
            model.dispatch(Command::AskDeleteMessage(MessageId(IMAGES)));
            model.dispatch(Command::AcceptPrompt);
        },
        |phone| (phone.window.model).dispatch(Command::SelectChannel(CHANNEL_GENERAL)),
        |phone| phone.window.model.dispatch(Command::ShowLists),
        |phone| phone.change(|state| state.switcher.connected = None),
        // The message stays, with its other picture.
        |phone| remove(phone, FIRST),
    ];
    for (number, way) in ways.into_iter().enumerate() {
        let mut phone = ready(2, SIZE);
        way(&mut phone);
        phone.settle();
        assert!(!is_open(&mut phone), "way {number}");
        // It does not come again with what is there next.
        phone.change(|state| *state = came(2));
        assert!(!is_open(&mut phone), "way {number}");
        assert_eq!(restless(&mut phone), 0);
    }
}

#[test]
fn back_leaves_the_viewer_before_what_lies_under_it() {
    let mut phone = at_picture(came(2), SIZE, FIRST);
    phone
        .window
        .model
        .dispatch(Command::ReplyTo(MessageId(IMAGES)));
    phone.settle();
    tap_at(&mut phone, "attachment-71");
    phone.sent();
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::ClosePicture]);
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CancelReply]);
    // On another page nobody sees it, and back is that page's.
    let hidden = |state: &mut ShellState| {
        state.chat.viewer = PictureViewer::on(&state.chat, FIRST);
    };
    phone.press("phone-back");
    phone.change(hidden);
    assert!(!is_open(&mut phone));
    phone.sent();
    phone.back();
    assert!(!phone.sent().contains(&Command::ClosePicture));
}

#[test]
fn the_keyboard_stays_in_it_and_goes_back_to_the_picture() {
    let mut phone = at_picture(came(3), SIZE, FIRST);
    for _ in 0..40 {
        if phone.window.focused().as_deref() == Some("attachment-71") {
            break;
        }
        // Tab comes to the messages, and the arrows go through them.
        let is_in_chat = |id: String| id.starts_with("message-");
        let key = phone.window.focused().is_some_and(is_in_chat);
        phone.window.key(if key { "ArrowDown" } else { "Tab" });
    }
    assert_eq!(phone.window.focused().as_deref(), Some("attachment-71"));
    phone.window.key("Enter");
    phone.advance(300);
    phone.advance(16);
    assert!(is_open(&mut phone));
    let focused = |phone: &Phone| phone.window.focused().unwrap_or_default();
    assert_eq!(focused(&phone), CLOSE);
    comes(&mut phone, FIRST, (1376, 768));
    for id in [NEXT, ZOOM, SAVE, CLOSE] {
        phone.window.key("Tab");
        assert_eq!(focused(&phone), id);
    }
    phone.settle();
    assert!(phone.exists(CLOSE), "the keyboard is in one of them");
    // The button that has nowhere to go gives it to the other one.
    phone.window.key("Tab");
    phone.window.key("Enter");
    phone.window.key("Enter");
    phone.advance(16);
    assert_eq!(place(&phone), 2);
    assert_eq!(focused(&phone), PREVIOUS);
    phone.window.key("Escape");
    phone.settle();
    assert!(!is_open(&mut phone));
    assert_eq!(focused(&phone), "attachment-71");
}

#[test]
fn tab_passes_over_what_is_off() {
    let goes_round = |phone: &mut Phone, stops: &[&str]| {
        phone.advance(16);
        // From the first, where a focus that is nowhere comes to.
        for _ in 0..8 {
            if phone.window.focused().as_deref() == Some(CLOSE) {
                break;
            }
            phone.window.key("Tab");
        }
        for is_back in [false, true] {
            let mut way = stops[1..].to_vec();
            if is_back {
                way.reverse();
            }
            for id in way.into_iter().chain([CLOSE]) {
                phone.window.keys("Tab", is_back);
                assert_eq!(phone.window.focused().as_deref(), Some(id), "{stops:?}");
            }
        }
    };
    // Nothing is there to bring closer, and saving works.
    let mut phone = opened_in(came_bare(2), SIZE, FIRST);
    goes_round(&mut phone, &[CLOSE, NEXT, SAVE]);

    // The button the keyboard is in goes off with the party.
    let mut phone = ready(2, SIZE);
    goes_round(&mut phone, &[CLOSE, NEXT, ZOOM, SAVE]);
    phone.window.keys("Tab", true);
    assert_eq!(phone.window.focused().as_deref(), Some(SAVE));
    lose(&mut phone);
    goes_round(&mut phone, &[CLOSE, NEXT, ZOOM]);
    // What is on its way can be stopped.
    saving(&mut phone, Transfer::Running(30));
    goes_round(&mut phone, &[CLOSE, NEXT, ZOOM, SAVE]);
    saving(&mut phone, Transfer::Failed);
    goes_round(&mut phone, &[CLOSE, NEXT, ZOOM]);

    let retry = "phone-viewer-retry";
    for (full, button, others) in [
        (FullPicture::Failed, retry, &[SAVE][..]),
        (FullPicture::NotShown, SAVE, &[]),
    ] {
        let mut phone = opened_in(came(2), SIZE, FIRST);
        viewer(&mut phone, |viewer| viewer.full = full);
        let all = [&[CLOSE, NEXT, button][..], others].concat();
        goes_round(&mut phone, &all);
        lose(&mut phone);
        goes_round(&mut phone, &[CLOSE, NEXT]);
        assert!(phone.window.has_class(button, "dim"));
        phone.sent();
        phone.window.click(button);
        assert_eq!(phone.sent(), []);
    }
}

#[test]
fn tab_brings_what_lies_over_it_and_goes_to_the_first() {
    let mut phone = ready(2, SIZE);
    phone.settle();
    assert!(!phone.exists(CLOSE));
    phone.window.key("Tab");
    phone.advance(16);
    assert_eq!(phone.window.focused().as_deref(), Some(CLOSE));
    assert_eq!(parts(&mut phone), PARTS);
}

//! What lies over the pages of the phone, and what "back" does with it:
//! the sheet with a question, the notices, the keyboard.

mod common;

use common::phone::{KEYBOARD, Phone, SAFE, SIZE};
use lurq::{
    app::{events::NavigationCommand, window::SafeAreaInsets},
    layout::quad::QuadContent,
};
use parties_ui::{
    Command,
    fixtures::{self, Pictures},
    model::{Confirm, Prompt, ShellState},
    theme::Tokens,
};

fn party() -> ShellState {
    fixtures::glass_shell(&Pictures::none())
}

fn ask(phone: &mut Phone, party: &'static str) {
    phone.change(|state| state.prompt = Some(Prompt::Confirm(Confirm::leave(party))));
}

/// The phone as the tests have it, with less motion, and one where
/// everything moves: the two close a sheet in different ways. The second is
/// made when the first is done with: the timers of all windows of a thread
/// go by one clock.
fn still_and_moving() -> impl Iterator<Item = Phone> {
    [false, true].into_iter().map(|moves| {
        let mut phone = Phone::new(party());
        if moves {
            phone.with_motion();
        }
        phone
    })
}

/// Whether the sheet is up: on its way out the toolkit still has it.
fn asks(phone: &mut Phone) -> bool {
    phone.exists("phone-question")
}

// --- The question ---

#[test]
fn a_question_comes_in_a_sheet_and_goes_with_its_state() {
    for mut phone in still_and_moving() {
        assert!(!asks(&mut phone));
        ask(&mut phone, "Night Shift");
        assert!(asks(&mut phone));
        let title = phone.window.text("phone-question-title");
        assert!(title.contains("Night Shift"), "{title}");
        assert!(!phone.window.text("phone-question-body").is_empty());

        // Another question takes the place of the first: there is one sheet.
        ask(&mut phone, "Old Guild");
        let title = phone.window.text("phone-question-title");
        assert!(title.contains("Old Guild"), "{title}");

        phone.change(|state| state.prompt = None);
        assert!(!asks(&mut phone));
        assert_eq!(phone.sent(), []);
    }
}

#[test]
fn the_buttons_of_a_question_answer_it() {
    for mut phone in still_and_moving() {
        ask(&mut phone, "Night Shift");
        phone.tap_in_sheet("phone-question-cancel");
        assert_eq!(phone.sent(), [Command::CancelPrompt]);
        assert!(!asks(&mut phone));

        ask(&mut phone, "Night Shift");
        phone.tap_in_sheet("phone-question-accept");
        assert_eq!(phone.sent(), [Command::AcceptPrompt]);
    }
}

#[test]
fn a_question_that_is_put_away_is_answered_with_no() {
    for mut phone in still_and_moving() {
        // A tap beside the sheet.
        ask(&mut phone, "Night Shift");
        let x = SIZE.0 as f32 / 2.0;
        phone.tap((x, 100.0));
        assert_eq!(phone.sent(), [Command::CancelPrompt]);
        assert!(!asks(&mut phone));

        // A finger that drags it down, by a part that is no button.
        ask(&mut phone, "Night Shift");
        let (_, top, _, height) = phone.in_sheet("phone-question-title");
        let from = (x, top + height / 2.0);
        phone.swipe(from, (x, SIZE.1 as f32 - 10.0));
        assert_eq!(phone.sent(), [Command::CancelPrompt]);
        assert!(!asks(&mut phone));

        // "Back".
        ask(&mut phone, "Night Shift");
        assert!(phone.back());
        assert_eq!(phone.sent(), [Command::CancelPrompt]);
        assert!(!asks(&mut phone));
        assert!(phone.exists("phone-party"), "only the question went");
    }
}

#[test]
fn a_question_ends_at_the_lower_edge_with_room_under_it() {
    let mut phone = Phone::new(party());
    ask(&mut phone, "Night Shift");
    let end = |phone: &mut Phone| {
        let (_, y, _, height) = phone.in_sheet("phone-question-cancel");
        SIZE.1 as f32 - y - height
    };
    let above = end(&mut phone);
    assert!(
        (above - SAFE.bottom).abs() < 0.01,
        "{above} under the buttons"
    );
    let (_, _, width, height) = phone.bounds("phone-question-accept");
    assert!((width - 358.0).abs() < 0.01 && (height - 52.0).abs() < 0.01);

    phone.safe_area(SafeAreaInsets::default());
    let above = end(&mut phone);
    assert!((above - 16.0).abs() < 0.01, "{above} under the buttons");
}

#[test]
fn a_question_after_a_press_shows_no_ring_until_a_key_is_pressed() {
    for mut phone in still_and_moving() {
        // By the mouse, for which the toolkit would show one.
        phone.press("phone-tab-parties");
        ask(&mut phone, "Night Shift");
        assert!(!phone.window.ringed());
        phone.window.key("Tab");
        assert!(phone.window.ringed());
        let first = phone.window.focused();
        assert_eq!(first.as_deref(), Some("phone-question-cancel"));
    }
}

#[test]
fn a_question_after_a_key_keeps_the_focus_and_gives_it_back() {
    for mut phone in still_and_moving() {
        let button = "phone-open-members";
        while phone.window.focused().as_deref() != Some(button) {
            phone.window.key("Tab");
        }
        ask(&mut phone, "Night Shift");
        let first = phone.window.focused();
        assert_eq!(first.as_deref(), Some("phone-question-cancel"));
        assert!(phone.window.ringed());
        for _ in 0..4 {
            phone.window.key("Tab");
            let held = phone.window.focused().unwrap_or_default();
            assert!(held.starts_with("phone-question"), "the focus is at {held}");
        }
        phone.window.key("Escape");
        phone.settle();
        assert_eq!(phone.sent(), [Command::CancelPrompt]);
        assert!(!asks(&mut phone));
        assert_eq!(phone.window.focused().as_deref(), Some(button));
    }
}

// --- Less motion ---

/// How dark the window is behind the sheet, as a share of the darkest.
fn scrim(phone: &Phone) -> f32 {
    let colour = Tokens::for_light(phone.window.model.light()).scrim;
    phone
        .window
        .tree
        .painted_quads()
        .iter()
        .find(|quad| matches!(quad.content, QuadContent::Rect { color, .. } if color == colour))
        .map_or(0.0, |quad| quad.opacity)
}

/// Where the line `said` is painted, from above.
fn painted_at(phone: &Phone, said: &str) -> Option<(f32, f32)> {
    let quads = phone.window.tree.painted_quads();
    quads.iter().find_map(|quad| match &quad.content {
        QuadContent::Text { text, .. } if text == said => Some((quad.x, quad.y)),
        _ => None,
    })
}

#[test]
fn with_less_motion_a_question_fades_in_its_place_both_ways() {
    // The user asked this application only, and then the whole system.
    for of_the_system in [false, true] {
        let mut phone = Phone::new(party());
        if of_the_system {
            phone.still_system();
        }
        let question = Confirm::leave("Night Shift");
        let title = question.title.clone();
        let fades = |phone: &Phone| (0.05..0.95).contains(&scrim(phone));

        phone.begin(|state| state.prompt = Some(Prompt::Confirm(question)));
        phone.advance(20);
        phone.advance(50);
        assert!(fades(&phone), "in: {} {of_the_system}", scrim(&phone));
        let on_its_way = painted_at(&phone, &title);
        phone.settle();
        let place = painted_at(&phone, &title);
        assert!(place.is_some(), "the question is not painted");
        assert_eq!(on_its_way, place, "the sheet moved in");
        assert!(scrim(&phone) > 0.99);

        phone.begin(|state| state.prompt = None);
        phone.advance(70);
        assert!(fades(&phone), "out: {} {of_the_system}", scrim(&phone));
        assert_eq!(painted_at(&phone, &title), place, "the sheet moved out");
        phone.advance(80);
        assert_eq!(painted_at(&phone, &title), None, "it stays longer");
        assert!(scrim(&phone) < 0.01);
    }
}

#[test]
fn with_less_motion_a_tap_beside_a_question_lets_it_fade_too() {
    let mut phone = Phone::new(party());
    let question = Confirm::leave("Night Shift");
    let title = question.title.clone();
    phone.change(|state| state.prompt = Some(Prompt::Confirm(question)));
    let place = painted_at(&phone, &title);
    // The toolkit puts this one away itself, before the state hears of it.
    phone.touch((SIZE.0 as f32 / 2.0, 100.0));
    phone.advance(0);
    phone.advance(70);
    assert_eq!(phone.sent(), [Command::CancelPrompt]);
    assert_eq!(painted_at(&phone, &title), place);
    assert!((0.05..0.95).contains(&scrim(&phone)), "{}", scrim(&phone));
}

#[test]
fn with_motion_a_question_goes_down() {
    let mut phone = Phone::new(party());
    phone.with_motion();
    let question = Confirm::leave("Night Shift");
    let title = question.title.clone();
    phone.change(|state| state.prompt = Some(Prompt::Confirm(question)));
    let (x, y) = painted_at(&phone, &title).expect("the question is painted");
    phone.begin(|state| state.prompt = None);
    phone.advance(0);
    phone.advance(60);
    let (now_x, now_y) = painted_at(&phone, &title).expect("it is on its way");
    assert!(now_x == x && now_y > y, "from {y} to {now_y}");
    phone.settle();
    assert_eq!(painted_at(&phone, &title), None);
}

#[test]
fn a_page_fades_in_its_place_both_ways_when_the_system_asks_for_less_motion() {
    let mut phone = Phone::new(party());
    phone.still_system();
    let members = "Members";
    phone.window.click("phone-open-members");
    phone.advance(20);
    phone.advance(50);
    let on_its_way = painted_at(&phone, members);
    phone.settle();
    let place = painted_at(&phone, members);
    assert!(place.is_some());
    assert_eq!(on_its_way, place, "the page moved in");

    phone.window.click("phone-back");
    phone.advance(20);
    phone.advance(70);
    assert_eq!(
        painted_at(&phone, members),
        place,
        "it went at once or moved"
    );
    phone.advance(120);
    assert_eq!(painted_at(&phone, members), None, "it takes longer");
}

#[test]
fn a_page_moves_all_its_way_once_the_user_wants_motion_again() {
    let mut phone = Phone::new(party());
    phone.with_motion();
    phone.press("phone-open-members");
    let (x, _) = painted_at(&phone, "Members").expect("the page is painted");
    phone.window.click("phone-back");
    phone.advance(20);
    phone.advance(100);
    let (now, _) = painted_at(&phone, "Members").expect("it is on its way");
    assert!(now > x, "from {x} to {now}");
}

// --- Back ---

#[test]
fn back_walks_out_of_the_phone() {
    let mut phone = Phone::new(party());
    phone.press("phone-tab-you");
    assert!(phone.back());
    assert!(phone.exists("phone-party"));
    assert!(phone.back());
    assert!(phone.exists("phone-parties"));
    assert!(!phone.back(), "nothing is left to go back from");
}

#[test]
fn a_page_that_was_left_is_not_found_again() {
    let mut phone = Phone::new(party());
    assert!(phone.back());
    phone.sent();
    let tree = &mut phone.window.tree;
    tree.run_navigation(NavigationCommand::Forward);
    phone.settle();
    assert!(phone.exists("phone-parties") && !phone.exists("phone-party"));
    assert_eq!(phone.sent(), []);
}

#[test]
fn escape_is_the_same_way_back() {
    let mut phone = Phone::new(party());
    phone.press("phone-open-members");
    phone.window.key("Escape");
    phone.settle();
    assert!(phone.exists("phone-party") && !phone.exists("phone-members"));
}

#[test]
fn back_with_the_keyboard_up_moves_no_page() {
    let mut phone = Phone::new(party());
    phone.press("phone-open-members");
    phone.window.key("Tab");
    assert!(phone.window.focused().is_some());
    phone.safe_area(KEYBOARD);
    assert!(phone.back());
    assert!(phone.exists("phone-members"));
    // The keyboard is up for what has the focus.
    assert_eq!(phone.window.focused(), None);
    phone.safe_area(SAFE);
    assert!(phone.back());
    assert!(phone.exists("phone-party") && !phone.exists("phone-members"));
}

#[test]
fn back_leaves_the_whole_screen_and_then_the_stream() {
    let mut phone = Phone::new(fixtures::glass_stream(&Pictures::none()));
    let model = phone.window.model.clone();
    model.dispatch(Command::SetStreamFullscreen(true));
    phone.settle();
    phone.sent();
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::SetStreamFullscreen(false)]);
    assert!(phone.exists("phone-room"));
    assert!(phone.back());
    assert_eq!(phone.sent(), [Command::CloseStream]);
    assert!(phone.exists("phone-room"));
}

// --- The notices ---

fn notices(phone: &mut Phone) -> Vec<u64> {
    let mut there: Vec<(f32, u64)> = Vec::new();
    for id in 1..=3 {
        let name = format!("phone-notice-{id}");
        if phone.exists(&name) {
            there.push((phone.bounds(&name).1, id));
        }
    }
    there.sort_by(|a, b| a.0.total_cmp(&b.0));
    there.into_iter().map(|(_, id)| id).collect()
}

#[test]
fn the_newest_notice_is_on_top() {
    let mut phone = Phone::new(fixtures::glass_notices(&Pictures::none()));
    assert_eq!(notices(&mut phone), [3, 2, 1]);
    let (x, y, width, _) = phone.bounds("phone-notice-3");
    assert_eq!((x, y, width), (12.0, 47.0 + 8.0, 366.0));

    let safe = SafeAreaInsets { top: 0.0, ..SAFE };
    let mut phone = Phone::sized(fixtures::glass_notices(&Pictures::none()), (844, 390), safe);
    assert_eq!(notices(&mut phone), [3], "one in a low window");
}

#[test]
fn nothing_shows_through_a_notice() {
    let mut phone = Phone::new(fixtures::glass_notices(&Pictures::none()));
    let bounds = phone.bounds("phone-notice-3");
    let ground = phone
        .window
        .tree
        .painted_quads()
        .into_iter()
        .filter(|quad| (quad.x, quad.y, quad.width, quad.height) == bounds)
        .find_map(|quad| match quad.content {
            QuadContent::Rect { color, .. } => Some(color),
            _ => None,
        });
    assert_eq!(ground.map(|color| color.a()), Some(255));
}

#[test]
fn a_notice_goes_by_a_press_or_a_flick_upwards() {
    let mut phone = Phone::new(fixtures::glass_notices(&Pictures::none()));
    phone.press("phone-notice-3");
    assert_eq!(phone.sent(), [Command::DismissToast(3)]);
    assert_eq!(notices(&mut phone), [2, 1]);

    let (x, y, width, height) = phone.bounds("phone-notice-2");
    let from = (x + width / 2.0, y + height / 2.0);
    phone.swipe(from, (from.0 + 150.0, from.1));
    assert_eq!(phone.sent(), [], "to the side");
    phone.swipe(from, (from.0, 0.0));
    assert_eq!(phone.sent(), [Command::DismissToast(2)]);
    assert_eq!(notices(&mut phone), [1]);
}

#[test]
fn the_page_is_pressed_beside_the_notices() {
    let mut phone = Phone::new(fixtures::glass_notices(&Pictures::none()));
    phone.change(|state| state.toasts.truncate(1));
    phone.press("phone-tab-you");
    assert!(phone.exists("phone-you"));
    phone.change(|state| state.toasts.clear());
    assert!(notices(&mut phone).is_empty());
    // Where they were the head is.
    phone.press("phone-tab-parties");
    phone.press("phone-back");
    assert!(phone.exists("phone-parties"));
}

//! Headless tests of which link the menu of a message is about: the one a
//! left press on the same point opens, whatever is written before it, and
//! for the menu key the one that has the keyboard.

mod common;

use common::links::{Chat, Point, state, wait_out_a_double_click};
use lurq::{app::events::MouseButton, node::CursorIcon};
use parties_ui::model::{ChatItem, Reaction};

const ONE: &str = "https://a.example/one";
const TWO: &str = "https://b.example/two";

/// What the menu a right press at `at` opens would open: none where it does
/// not speak of a link.
fn in_menu(chat: &mut Chat, at: Point) -> Option<String> {
    chat.press(at, MouseButton::Right);
    menu_link(chat)
}

/// The same for the menu that is open.
fn menu_link(chat: &mut Chat) -> Option<String> {
    assert!(chat.shell.exists("message-menu"), "a menu");
    if !chat.shell.exists("message-menu-open-link") {
        chat.shell.key("Escape");
        return None;
    }
    chat.shell.click("message-menu-open-link");
    chat.opened().pop()
}

/// The stretches of a row where the pointer is a hand.
fn stretches(row: &[Point]) -> Vec<Vec<Point>> {
    let mut found: Vec<Vec<Point>> = Vec::new();
    for at in row {
        match found.last_mut() {
            Some(last) if at.0 - last[last.len() - 1].0 < 3.0 => last.push(*at),
            _ => found.push(vec![*at]),
        }
    }
    found
}

/// Presses all along the text with both buttons: the same address, or none
/// from both. The addresses that were found.
fn both_buttons_agree(text: &str) -> Vec<String> {
    let mut chat = Chat::new(&[text]);
    let rows = chat.hands(1);
    let (left, _, width, _) = chat.shell.bounds("message-text-1");
    let mut found = Vec::new();
    // From link to link and not twice on one, which would be a double click.
    for part in [0.0, 0.5, 1.0] {
        for stretch in rows.iter().flat_map(|row| stretches(row)) {
            let at = stretch[((stretch.len() - 1) as f32 * part) as usize];
            chat.press(at, MouseButton::Left);
            let mut opened = chat.opened().pop();
            if opened.is_none() {
                // The next row of the same address: not a double click.
                wait_out_a_double_click();
                chat.press(at, MouseButton::Left);
                opened = chat.opened().pop();
            }
            assert!(opened.is_some(), "{text:?}: a hand and no link at {at:?}");
            assert_eq!(in_menu(&mut chat, at), opened, "{text:?} at {at:?}");
            found.extend(opened);
        }
    }
    for row in rows {
        let Some(&(_, y)) = row.first() else {
            continue;
        };
        for step in 0..(width / 9.0) as usize {
            let x = left + 4.0 + step as f32 * 9.0;
            chat.shell.tree.mouse_move(x, y);
            let hand = chat.shell.tree.cursor() == CursorIcon::Pointer;
            let named = in_menu(&mut chat, (x, y));
            assert_eq!(named.is_some(), hand, "{text:?} at {x}, {y}");
        }
    }
    found.sort();
    found.dedup();
    found
}

/// Letters that are drawn as one, though they are written as several.
const COMPOSED: [&str; 8] = [
    "\u{1f44d}\u{1f3fd}",
    "\u{1f1fa}\u{1f1e6}",
    "\u{2764}\u{fe0f}",
    "\u{1f468}\u{200d}\u{1f4bb}",
    "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
    "\u{1f937}\u{200d}\u{2642}\u{fe0f}",
    "e\u{301}",
    "cafe\u{301}",
];

#[test]
fn both_buttons_mean_the_same_link_behind_a_composed_letter() {
    for letter in COMPOSED {
        let text = format!("So {letter} {ONE} or {letter} {TWO} {letter}");
        assert_eq!(both_buttons_agree(&text), [ONE, TWO], "{letter}");
    }
}

#[test]
fn both_buttons_mean_the_same_link_with_a_composed_letter_on_a_row_before() {
    for letter in COMPOSED {
        let text = format!("So {letter}\nand {ONE} or\n{TWO}");
        assert_eq!(both_buttons_agree(&text), [ONE, TWO], "{letter}");
    }
}

#[test]
fn both_buttons_mean_the_same_link_with_a_composed_letter_in_the_first() {
    for letter in COMPOSED {
        let first = format!("https://a.example/{letter}/x");
        let text = format!("{first} and {TWO}");
        assert_eq!(both_buttons_agree(&text), [first.as_str(), TWO], "{letter}");
    }
}

#[test]
fn both_buttons_mean_the_same_link_beside_what_is_read_from_the_right() {
    let hebrew = "\u{5e9}\u{5dc}\u{5d5}\u{5dd}";
    let arabic = "\u{645}\u{631}\u{62d}\u{628}\u{627} \u{644}\u{627}";
    for word in [hebrew, arabic] {
        for text in [
            format!("{word} {ONE} {TWO}"),
            format!("{word} {ONE} {word} {TWO} {word}"),
            format!("So {word} {ONE} {word}, {TWO} {word} so"),
            format!("{word}\n{ONE} {word}\n{word} {TWO}"),
        ] {
            assert_eq!(both_buttons_agree(&text), [ONE, TWO], "{text}");
        }
        // Within an address, and at its end.
        let first = format!("https://a.example/{word}/x").replace(' ', "");
        let second = format!("https://b.example/{word}").replace(' ', "");
        for text in [
            format!("{first} or {second}"),
            format!("{word} {first} {second} so"),
        ] {
            assert_eq!(
                both_buttons_agree(&text),
                [first.as_str(), second.as_str()],
                "{text}"
            );
        }
    }
}

#[test]
fn both_buttons_mean_the_same_link_in_a_text_that_is_turned_round() {
    for turn in ['\u{202e}', '\u{2067}', '\u{200f}'] {
        for text in [
            format!("{turn}{ONE} {TWO}"),
            format!("So {turn}{ONE} or {TWO}"),
        ] {
            assert_eq!(both_buttons_agree(&text), [ONE, TWO], "{text:?}");
        }
    }
}

#[test]
fn both_buttons_mean_the_same_link_where_rows_are_broken() {
    let words = "Some words before it ".repeat(4);
    let long = format!("https://a.example/{}", "a!=b==c--every-office/".repeat(9));
    for text in [
        format!("{words}{words}{ONE} {words}{TWO}"),
        format!("{words}{long} {TWO}"),
        // The two are drawn as one arrow, and the second ends the address.
        format!("https://a.example/on->to {TWO}"),
        format!("{words}https://a.example/on->to {words}{TWO}"),
        format!("\u{5e9}\u{5dc}\u{5d5}\u{5dd} {words}{long} {words}{TWO}"),
    ] {
        assert_eq!(both_buttons_agree(&text).len(), 2, "{text}");
    }
}

/// What the menu that the menu key `key` opens would open. The keyboard is
/// where it was after it.
fn menu_by_key(chat: &mut Chat, key: &str) -> Option<String> {
    chat.shell.keys(key, key == "F10");
    assert!(chat.shell.exists("message-menu"), "a menu");
    if !chat.shell.exists("message-menu-open-link") {
        chat.shell.key("Escape");
        return None;
    }
    while chat.shell.focused().as_deref() != Some("message-menu-open-link") {
        chat.shell.key("ArrowDown");
    }
    chat.shell.key("Enter");
    chat.opened().pop()
}

/// The address of the link that has the keyboard, as the window has it.
fn with_keyboard(chat: &Chat) -> Option<String> {
    let focused = chat.shell.tree.focused_element()?;
    let text = focused.text_content()?;
    text.starts_with("https://").then(|| text.to_owned())
}

fn to_first_message(chat: &mut Chat) {
    // The keyboard comes in at the newest.
    for _ in 0..200 {
        match chat.shell.focused().as_deref() {
            Some("message-1") => return,
            Some(id) if id.starts_with("message-") => chat.shell.key("ArrowUp"),
            _ => chat.shell.key("Tab"),
        }
    }
    panic!("the keyboard does not reach the first message");
}

#[test]
fn the_menu_key_names_the_link_that_has_the_keyboard() {
    let mut chat = Chat::new(&[&format!("{ONE} or {TWO}"), "No link"]);
    to_first_message(&mut chat);
    let of_message = menu_by_key(&mut chat, "ContextMenu");
    assert_eq!(of_message, None, "the message has it");
    for (key, link) in [
        ("ArrowRight", ONE),
        ("ArrowRight", TWO),
        ("ArrowLeft", ONE),
        ("End", TWO),
    ] {
        chat.shell.key(key);
        assert_eq!(with_keyboard(&chat).as_deref(), Some(link));
        // The menu gives the keyboard back to the link as it closes, and
        // the keys in the menu are not keys in the text.
        for within in ["ArrowDown", "ArrowRight", "Tab"] {
            chat.shell.key("ContextMenu");
            assert!(chat.shell.exists("message-menu-copy-link"));
            chat.shell.key(within);
            chat.shell.key("Escape");
            assert_eq!(with_keyboard(&chat).as_deref(), Some(link));
        }
        assert_eq!(menu_by_key(&mut chat, "F10").as_deref(), Some(link));
        assert_eq!(with_keyboard(&chat).as_deref(), Some(link));
    }
}

/// Many keys in an order nobody chose: the menu names the link that has the
/// keyboard, or none, and never another.
#[test]
fn the_menu_key_never_names_another_link() {
    let three = format!("{ONE} or {TWO} or https://c.example/three");
    let mut state = state(&[&three, "No link", &format!("{TWO}\n{ONE}"), ONE]);
    // Something else to go to behind the links.
    if let Some(ChatItem::Message(third)) = state.chat.items.get_mut(2) {
        third.reactions = vec![Reaction {
            emoji: "\u{1f44d}".to_owned(),
            count: 1,
            mine: false,
        }];
    }
    let mut chat = Chat::with(state);
    let keys = [
        "ArrowRight",
        "ArrowLeft",
        "ArrowRight",
        "ArrowUp",
        "ArrowDown",
        "End",
        "Home",
        "PageUp",
        "PageDown",
        "Tab",
        "ArrowRight",
        "ArrowUp",
    ];
    let (mut dice, mut on_links, mut named) = (7_u32, 0, 0);
    for _ in 0..500 {
        dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let key = keys[(dice >> 16) as usize % keys.len()];
        chat.shell.keys(key, key == "Tab" && dice & 0x8000 != 0);
        while !chat
            .shell
            .focused()
            .is_some_and(|id| id.starts_with("message-"))
        {
            chat.shell.key("Tab");
        }
        let Some(link) = with_keyboard(&chat) else {
            continue;
        };
        on_links += 1;
        let address = menu_by_key(&mut chat, "ContextMenu");
        if let Some(address) = address {
            assert_eq!(address, link, "after {key}");
            named += 1;
        }
    }
    assert!(
        on_links > 100 && named * 4 > on_links * 3,
        "{named} of {on_links}"
    );
}

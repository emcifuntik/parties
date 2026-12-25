//! Headless tests of which link the menu of a message is about: the one a
//! left press on the same point opens, whatever is written before it, and
//! for the menu key the one that has the keyboard.

mod common;

use std::time::{Duration, Instant};

use common::links::{Chat, Point, state, wait_out_a_double_click};
use lurq::{app::events::MouseButton, node::CursorIcon};
use parties_ui::{
    ShellState,
    model::{ChatItem, Reaction},
};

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

/// Exactly between two rows, where both reach to: the first link of the two
/// is the one of both buttons.
#[test]
fn both_buttons_mean_the_same_link_on_the_edge_of_a_row() {
    for (text, on_edges) in [
        (
            format!("{ONE}\n{TWO}\nso"),
            [Some(ONE), Some(ONE), Some(TWO)],
        ),
        (format!("so\n{ONE}\n{TWO}"), [None, Some(ONE), Some(ONE)]),
    ] {
        let mut chat = Chat::new(&[&text]);
        let (left, top, ..) = chat.shell.bounds("message-text-1");
        for (row, link) in on_edges.into_iter().enumerate() {
            let at = (left + 60.0, top + row as f32 * chat.row_height());
            wait_out_a_double_click();
            chat.press(at, MouseButton::Left);
            assert_eq!(chat.opened().pop().as_deref(), link, "{text:?} at {at:?}");
            assert_eq!(
                in_menu(&mut chat, at).as_deref(),
                link,
                "{text:?} at {at:?}"
            );
        }
    }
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
    }
}

/// Without the rule the first link of each reads as `https://google.com`,
/// for it is drawn from its last part to its first.
#[test]
fn an_address_that_would_be_drawn_in_parts_has_no_link() {
    let letter = "\u{5d0}";
    for text in [
        format!("{letter} https://evil.example/{letter}/https://google.com"),
        format!("{letter} https://evil.example/(https://google.com {letter})"),
        format!("{letter} ({letter} https://evil.example/)https://google.com"),
    ] {
        assert_eq!(both_buttons_agree(&text), [""; 0], "{text}");
        let beside = format!("{text} {TWO}");
        assert_eq!(both_buttons_agree(&beside), [TWO], "{beside}");
    }
}

/// Beside letters that are read from the right, with digits that could be
/// theirs, an address stands from its beginning to its end.
#[test]
fn an_address_in_a_line_from_the_right_begins_on_the_left() {
    for word in ["\u{5e9}\u{5dc}\u{5d5}\u{5dd}", "\u{645}\u{631}\u{62d}"] {
        for (text, addresses) in [
            (format!("{word} https://a.b:8080/1 23 {word}"), 1),
            (format!("{word} 12 https://a.b/34"), 1),
            (format!("{word} (https://a.b/12) 3"), 1),
            (format!("{word} http://[::1]:80/a 5 {word}"), 1),
            (format!("{word} https://a.b/1 https://c.d/2"), 2),
            (format!("{word} https://a.b/1 {word} 7 https://c.d/2"), 2),
        ] {
            let links = parties_proto::links::links(&text);
            assert_eq!(links.len(), addresses, "{text}");
            let mut chat = Chat::new(&[&text]);
            let rows = chat.hands(1);
            assert_eq!(rows.len(), 1, "one row");
            let mut shown: Vec<&str> = Vec::new();
            for link in stretches(&rows[0]) {
                let (first, last) = (link[0], link[link.len() - 1]);
                // From within the link: at its edge a caret may stand for
                // what is beside it.
                let begin = (first.0 + 10.0, first.1);
                let middle = ((first.0 + last.0) / 2.0, first.1);
                chat.drag(begin, middle);
                let left = chat.shell.tree.selected_text().unwrap_or_default();
                chat.drag(middle, (last.0 - 10.0, last.1));
                let right = chat.shell.tree.selected_text().unwrap_or_default();
                let of_link = |link: &&std::ops::Range<usize>| {
                    let at = text[(*link).clone()].find(&format!("{left}{right}"));
                    // A letter or two are left out on each side.
                    at.is_some_and(|at| at < 4 && at + left.len() + right.len() + 4 > link.len())
                };
                let whole = links.iter().find(of_link);
                let whole = whole.unwrap_or_else(|| panic!("{text}: {left} and {right}"));
                shown.push(&text[whole.clone()]);
            }
            shown.sort_unstable();
            let written: Vec<&str> = links.iter().map(|link| &text[link.clone()]).collect();
            assert_eq!(shown, written, "{text}");
        }
    }
}

/// The first is drawn as `https://google.com/elpmaxe.live//:sptth`. What is
/// turned round has no link for any button, and the line below it has.
#[test]
fn a_line_that_is_turned_round_has_no_link() {
    for text in [
        "\u{202e}https://evil.example/moc.elgoog//:sptth".to_owned(),
        format!("So \u{202e}{ONE} or {TWO}"),
        format!("\u{2067}{ONE}\u{2069} {TWO}"),
        format!("\u{200f}{ONE}"),
    ] {
        assert_eq!(both_buttons_agree(&text), [""; 0], "{text:?}");
        let below = format!("{text}\n{TWO}");
        assert_eq!(both_buttons_agree(&below), [TWO], "{below:?}");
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
    // While the menu before it still fades, the arrows do not move in one.
    let begun = Instant::now();
    while chat.shell.focused().as_deref() != Some("message-menu-open-link")
        && begun.elapsed() < Duration::from_secs(5)
    {
        chat.shell.key("ArrowDown");
    }
    let row = chat.shell.focused();
    assert_eq!(row.as_deref(), Some("message-menu-open-link"));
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

/// The messages below go while one of them has the keyboard, and the
/// toolkit moves it to a link of what is left.
#[test]
fn the_menu_key_names_no_link_the_keyboard_was_moved_to() {
    let mut chat = Chat::new(&[&format!("{ONE} or {TWO}"), "No link", "Last"]);
    to_first_message(&mut chat);
    for key in ["ArrowRight", "ArrowLeft", "PageDown"] {
        chat.shell.key(key);
    }
    let mut left = chat.shell.model.snapshot();
    left.chat.items.truncate(1);
    chat.shell.model.apply(left);
    chat.shell.pass();
    assert_eq!(with_keyboard(&chat).as_deref(), Some(TWO));
    assert_eq!(menu_by_key(&mut chat, "ContextMenu"), None);
}

/// A message goes, or is edited, or all are as they were.
fn change(chat: &Chat, whole: &ShellState, dice: usize) {
    let mut now = chat.shell.model.snapshot();
    let at = dice / 3 % now.chat.items.len();
    if now.chat.items.len() < 3 {
        now.chat.items.clone_from(&whole.chat.items);
    } else if dice.is_multiple_of(3) {
        if let ChatItem::Message(message) = &mut now.chat.items[at] {
            message.text = format!("{TWO} or {ONE}");
        }
    } else {
        now.chat.items.remove(at);
    }
    chat.shell.model.apply(now);
}

/// Many keys in an order nobody chose, while messages are edited, go and
/// come back: the menu names the link that has the keyboard, or none, and
/// never another.
#[test]
fn the_menu_key_never_names_another_link() {
    let three = format!("{ONE} or {TWO} or https://c.example/three");
    let two = format!("{TWO}\n{ONE}");
    let mut whole = state(&[&three, "No link", &two, ONE, &three, &two]);
    // Something else to go to behind the links.
    if let Some(ChatItem::Message(third)) = whole.chat.items.get_mut(2) {
        third.reactions = vec![Reaction {
            emoji: "\u{1f44d}".to_owned(),
            count: 1,
            mine: false,
        }];
    }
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
    let mut chat = Chat::with(whole.clone());
    let (mut dice, mut on_links, mut named) = (7_u32, 0, 0);
    let mut next = |sides: usize| {
        dice = dice.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (dice >> 16) as usize % sides
    };
    for step in 0..900 {
        if next(12) == 0 {
            change(&chat, &whole, next(1_000));
            chat.shell.pass();
        } else {
            let key = keys[next(keys.len())];
            chat.shell.keys(key, key == "Tab" && next(2) == 0);
        }
        let in_list = |chat: &Chat| {
            let focused = chat.shell.focused();
            focused.is_some_and(|id| id.starts_with("message-"))
        };
        while !in_list(&chat) {
            chat.shell.key("Tab");
        }
        // Not after every key: a menu tells the text nothing, but the ways
        // between two of them are what may go wrong.
        let Some(link) = with_keyboard(&chat).filter(|_| next(3) == 0) else {
            continue;
        };
        on_links += 1;
        let address = menu_by_key(&mut chat, "ContextMenu");
        if let Some(address) = address {
            assert_eq!(address, link, "after {step} steps");
            named += 1;
        }
    }
    assert!(
        on_links > 100 && named * 2 > on_links,
        "{named} of {on_links}"
    );
}

//! Headless tests of the links in the text of a message: what opens them and
//! what does not, their part of the menu, the keyboard, and that the text
//! around them is the one it was. No browser opens here: the model writes
//! down what it is asked for.

mod common;

use std::sync::{Arc, Mutex};

use common::Harness;
use lurq::{app::events::MouseButton, layout::quad::QuadContent, node::CursorIcon};
use parties_ui::{
    Command, ShellModel, ShellState,
    fixtures::{self, FixtureCore, Pictures},
    model::{ChatItem, Delivery, MessageId},
    theme::{TextRole, Tokens},
};

/// A chat on what `messages` say, whose commands are answered as the
/// fixture does and written down.
struct Chat {
    shell: Harness,
    asked: Arc<Mutex<Vec<Command>>>,
}

/// A point of the window.
type Point = (f32, f32);

fn state(messages: &[&str]) -> ShellState {
    let mut state = fixtures::glass_links(&Pictures::none());
    let Some(ChatItem::Message(first)) = state.chat.items.first().cloned() else {
        panic!("the chat of links begins with a message");
    };
    state.chat.items = (1..)
        .zip(messages)
        .map(|(id, text)| {
            let mut message = first.clone();
            message.id = MessageId(id);
            message.text = (*text).to_owned();
            ChatItem::Message(message)
        })
        .collect();
    state
}

impl Chat {
    fn new(messages: &[&str]) -> Self {
        Self::with(state(messages))
    }

    fn with(state: ShellState) -> Self {
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        let core = Mutex::new(FixtureCore::new());
        let model = ShellModel::with_handler(
            state,
            Arc::new(move |model: &ShellModel, command: Command| {
                log.lock().unwrap().push(command.clone());
                let mut state = model.snapshot();
                core.lock().unwrap().handle(&mut state, command);
                model.apply(state);
            }),
        );
        let shell = Harness::on_model(model, false);
        Self { shell, asked }
    }

    /// The addresses that were asked to be opened since the last call.
    fn opened(&self) -> Vec<String> {
        let asked = std::mem::take(&mut *self.asked.lock().unwrap());
        asked
            .into_iter()
            .filter_map(|command| match command {
                Command::OpenLink(address) => Some(address),
                _ => None,
            })
            .collect()
    }

    /// The points of the text of `message` where the pointer is a hand, a
    /// row of the text after the other.
    fn hands(&mut self, message: u64) -> Vec<Vec<Point>> {
        let (x, y, width, height) = self.shell.bounds(&format!("message-text-{message}"));
        let row = self.row_height();
        let mut rows = Vec::new();
        for row_at in 0..(height / row).round() as usize {
            let y = y + row * (row_at as f32 + 0.5);
            let mut hands = Vec::new();
            for step in 0..(width / 2.0) as usize {
                let at = (x + step as f32 * 2.0 + 1.0, y);
                self.shell.tree.mouse_move(at.0, at.1);
                if self.shell.tree.cursor() == CursorIcon::Pointer {
                    hands.push(at);
                }
            }
            rows.push(hands);
        }
        rows
    }

    /// The first row of the text of `message`, from its first point with a
    /// hand to its last.
    fn link(&mut self, message: u64) -> (Point, Point) {
        let rows = self.hands(message);
        let row = rows.into_iter().find(|row| !row.is_empty());
        let row = row.expect("a link in the message");
        (row[0], row[row.len() - 1])
    }

    fn row_height(&self) -> f32 {
        let style = TextRole::Body.style();
        style.font_size * style.line_height
    }

    fn press(&mut self, (x, y): Point, button: MouseButton) {
        self.shell.tree.mouse_move(x, y);
        self.shell.tree.mouse_down(x, y, button);
        // The window draws what the press changed before the button is up.
        self.shell.pass();
        self.shell.tree.mouse_up(x, y, button);
        self.shell.pass();
    }

    fn drag(&mut self, from: Point, to: Point) {
        let tree = &mut self.shell.tree;
        tree.mouse_move(from.0, from.1);
        tree.mouse_down(from.0, from.1, MouseButton::Left);
        tree.mouse_move((from.0 + to.0) / 2.0, to.1);
        tree.mouse_move(to.0, to.1);
        tree.mouse_up(to.0, to.1, MouseButton::Left);
        self.shell.pass();
    }
}

/// After it a press is not the other half of a double click.
fn wait_out_a_double_click() {
    std::thread::sleep(std::time::Duration::from_millis(550));
}

const PLACE: &str = "https://example.org/rules?page=2";
const AROUND: &str = "The rules are at https://example.org/rules?page=2, read them first.";

/// An address of several rows.
fn long_address() -> String {
    format!(
        "https://example.org/{}",
        "recordings-of-the-evening/".repeat(12)
    )
}

#[test]
fn a_click_on_a_link_opens_the_whole_address_and_one_beside_it_does_not() {
    let mut chat = Chat::new(&[AROUND]);
    let (first, last) = chat.link(1);
    for at in [first, last] {
        chat.press(at, MouseButton::Left);
        assert_eq!(chat.opened(), [PLACE], "{at:?}");
        wait_out_a_double_click();
    }
    // The letters before it and after it, on the same row.
    for x in [first.0 - 6.0, last.0 + 6.0, last.0 + 60.0] {
        chat.press((x, first.1), MouseButton::Left);
        assert_eq!(chat.opened(), [""; 0], "at {x}");
    }
}

#[test]
fn a_wrapped_address_opens_from_every_row() {
    let address = long_address();
    let mut chat = Chat::new(&[&format!("See {address} tonight")]);
    let rows = chat.hands(1);
    assert!(rows.len() > 2, "{} rows", rows.len());
    assert!(
        rows.iter().all(|row| !row.is_empty()),
        "a row without a hand"
    );
    chat.press(rows[1][rows[1].len() / 2], MouseButton::Left);
    assert_eq!(chat.opened(), [address]);
}

#[test]
fn two_links_of_one_message_open_their_own() {
    let mut chat = Chat::new(&["https://example.org/a or https://example.org/b"]);
    let (first, last) = chat.link(1);
    chat.press(first, MouseButton::Left);
    chat.press(last, MouseButton::Left);
    assert_eq!(
        chat.opened(),
        ["https://example.org/a", "https://example.org/b"]
    );
}

#[test]
fn a_double_click_opens_once() {
    let mut chat = Chat::new(&[AROUND]);
    let (first, last) = chat.link(1);
    let middle = ((first.0 + last.0) / 2.0, first.1);
    chat.press(middle, MouseButton::Left);
    chat.press(middle, MouseButton::Left);
    assert_eq!(chat.opened(), [PLACE]);
    assert!(
        chat.shell.tree.selected_text().is_some(),
        "a word is selected"
    );
}

#[test]
fn a_drag_over_a_link_selects_and_opens_nothing() {
    let mut chat = Chat::new(&[AROUND]);
    let (x, _, width, _) = chat.shell.bounds("message-text-1");
    let (first, last) = chat.link(1);
    let (start, end) = ((x + 0.5, first.1), (x + width - 1.0, first.1));

    chat.drag(start, end);
    assert_eq!(chat.shell.tree.selected_text().as_deref(), Some(AROUND));
    // From within the link to behind it, from before it into it, and from
    // one letter of it to another.
    let middle = ((first.0 + last.0) / 2.0, first.1);
    for (from, to) in [(middle, end), (start, middle), (first, last)] {
        chat.drag(from, to);
        let selected = chat.shell.tree.selected_text().expect("a selection");
        assert!(AROUND.contains(&selected), "{selected}");
    }
    assert_eq!(chat.opened(), [""; 0]);
}

#[test]
fn a_right_click_on_a_link_adds_it_to_the_menu_and_one_beside_it_does_not() {
    let two = "Either https://example.org/a or https://example.org/b";
    let mut chat = Chat::new(&[two]);
    let (first, last) = chat.link(1);
    for (at, address) in [
        (first, "https://example.org/a"),
        (last, "https://example.org/b"),
    ] {
        for (row, asked) in [
            (
                "message-menu-copy-link",
                Command::CopyLink(address.to_owned()),
            ),
            (
                "message-menu-open-link",
                Command::OpenLink(address.to_owned()),
            ),
        ] {
            chat.press(at, MouseButton::Right);
            assert!(chat.shell.exists("message-menu-reply"), "the menu it had");
            chat.shell.click(row);
            let commands = std::mem::take(&mut *chat.asked.lock().unwrap());
            assert_eq!(commands.last(), Some(&asked));
            assert!(!chat.shell.exists("message-menu"), "{row} closes the menu");
        }
    }
    // Beside the links, and on the row beside the text.
    let (x, _, _, _) = chat.shell.bounds("message-text-1");
    for at in [(x + 2.0, first.1), (last.0 + 40.0, first.1)] {
        chat.press(at, MouseButton::Right);
        assert!(chat.shell.exists("message-menu"));
        assert!(!chat.shell.exists("message-menu-open-link"), "at {at:?}");
        chat.shell.key("Escape");
    }
    assert_eq!(chat.opened(), [""; 0], "a right press opens nothing");
}

#[test]
fn the_menu_moves_from_link_to_link_and_to_a_message_without_one() {
    let mut chat = Chat::new(&["https://example.org/a or https://example.org/b", "No link"]);
    let (first, last) = chat.link(1);
    chat.press(first, MouseButton::Right);
    // Anew in the same message, while the menu is open.
    chat.shell.key("Escape");
    chat.press(last, MouseButton::Right);
    chat.shell.click("message-menu-open-link");
    assert_eq!(chat.opened(), ["https://example.org/b"]);

    chat.press(first, MouseButton::Right);
    chat.shell.key("Escape");
    chat.shell.right_click("message-text-2");
    assert!(chat.shell.exists("message-menu"));
    assert!(!chat.shell.exists("message-menu-open-link"));

    // A menu that no press asked for has nothing of the last press.
    chat.press(first, MouseButton::Right);
    let model = chat.shell.model.clone();
    model.dispatch(Command::OpenMessageMenu(MessageId(2)));
    chat.shell.pass();
    assert!(chat.shell.exists("message-menu"));
    assert!(!chat.shell.exists("message-menu-open-link"));
}

#[test]
fn a_press_on_a_link_beside_an_open_menu_closes_it_and_opens_the_link() {
    // The menu hangs from the start of its message and hides what is there:
    // the link stands further along.
    let text = format!("{}{PLACE}", "The rules, again. ".repeat(3));
    let mut chat = Chat::new(&[&text, "Something else"]);
    let (first, _) = chat.link(1);
    // The list of the pinned messages, then the menu of another message.
    for opens in ["chat-pinned", "message-text-2"] {
        let button = if opens == "chat-pinned" {
            MouseButton::Left
        } else {
            MouseButton::Right
        };
        chat.shell.press(opens, 0.5, button);
        assert!(chat.shell.model.snapshot().over_place().is_some());
        chat.press(first, MouseButton::Left);
        assert_eq!(chat.opened(), [PLACE], "beside {opens}");
        assert!(chat.shell.model.snapshot().over_place().is_none());
        wait_out_a_double_click();
    }
}

#[test]
fn the_keyboard_reaches_every_link_and_enter_opens_it() {
    let mut chat = Chat::new(&["https://example.org/a or https://example.org/b"]);
    while chat.shell.focused().as_deref() != Some("message-1") {
        chat.shell.key("Tab");
    }
    for address in ["https://example.org/a", "https://example.org/b"] {
        chat.shell.key("ArrowRight");
        assert!(chat.shell.ringed());
        chat.shell.key("Enter");
        assert_eq!(chat.opened(), [address]);
    }
    chat.shell.key("ArrowLeft");
    chat.shell.key("ArrowLeft");
    assert_eq!(chat.shell.focused().as_deref(), Some("message-1"));
}

#[test]
fn a_message_that_is_under_way_or_failed_shows_its_links() {
    for delivery in [Delivery::Sending, Delivery::Failed] {
        let mut state = state(&[AROUND]);
        if let Some(ChatItem::Message(message)) = state.chat.items.first_mut() {
            message.delivery = delivery;
        }
        let mut chat = Chat::with(state);
        let (first, _) = chat.link(1);
        chat.press(first, MouseButton::Left);
        assert_eq!(chat.opened(), [PLACE], "{delivery:?}");
    }
}

/// Every row of the text of `message`, as a drag along it selects it.
fn rows_of(chat: &mut Chat, message: u64) -> Vec<String> {
    let (x, y, width, height) = chat.shell.bounds(&format!("message-text-{message}"));
    let row = chat.row_height();
    (0..(height / row).round() as usize)
        .map(|at| {
            let y = y + row * (at as f32 + 0.5);
            chat.drag((x + 0.5, y), (x + width - 1.0, y));
            chat.shell.tree.selected_text().unwrap_or_default()
        })
        .collect()
}

/// The same letters twice, the second time with two of the scheme in
/// another order, which is no address and is drawn as a text without links
/// is.
#[test]
fn a_text_with_a_link_has_the_rows_of_a_text_without_one() {
    let long = long_address();
    for linked in [
        AROUND.to_owned(),
        long.clone(),
        format!("The recording of the whole evening is here: {long} and it takes a while to load."),
        format!("One\n\nthree \u{1f44d}\u{1f3fd} https://example.org \u{1f525}\n{long}"),
        format!(
            "{}https://example.org/maps",
            "A line that is nearly full of words ".repeat(5)
        ),
    ] {
        let plain = linked.replace("https", "htpts");
        let mut chat = Chat::new(&[&linked, &plain]);
        let (x, _, width, height) = chat.shell.bounds("message-text-1");
        let other = chat.shell.bounds("message-text-2");
        assert_eq!((x, width, height), (other.0, other.2, other.3), "{linked}");
        assert!(chat.hands(2).iter().all(Vec::is_empty));
        let rows: Vec<String> = rows_of(&mut chat, 1)
            .iter()
            .map(|row| row.replace("https", "htpts"))
            .collect();
        assert_eq!(rows, rows_of(&mut chat, 2));
        assert_eq!(chat.opened(), [""; 0]);
    }
}

#[test]
fn markdown_stays_as_it_was_written() {
    let text = "*not* _bold_ # [a](https://example.org/b) `c` ~~d~~\n- one\n1. two https://example.org/_e_";
    let mut chat = Chat::new(&[text]);
    let (x, y, width, height) = chat.shell.bounds("message-text-1");
    let row = chat.row_height();
    assert!((height - row * 3.0).abs() < 0.5, "three rows, not {height}");
    chat.drag((x + 0.5, y + 2.0), (x + width - 1.0, y + height - 2.0));
    assert_eq!(chat.shell.tree.selected_text().as_deref(), Some(text));
    let rows = chat.hands(1);
    chat.press(rows[0][0], MouseButton::Left);
    chat.press(rows[2][0], MouseButton::Left);
    assert_eq!(
        chat.opened(),
        ["https://example.org/b", "https://example.org/_e_"]
    );
}

#[test]
fn a_text_without_an_address_has_no_link() {
    let mut chat = Chat::new(&["example.org, ftp://example.org and xhttps://example.org"]);
    assert_eq!(chat.hands(1), [Vec::new()]);
}

/// How many lines in the ink of a link are drawn under the text of
/// `message`.
fn underlines(chat: &mut Chat, message: u64) -> usize {
    let (left, top, width, height) = chat.shell.bounds(&format!("message-text-{message}"));
    let ink = Tokens::for_light(chat.shell.model.snapshot().light).accent_text;
    let quads = chat.shell.quads();
    let inside = quads.iter().filter(|quad| {
        (left..left + width).contains(&quad.x) && (top..top + height).contains(&quad.y)
    });
    inside
        .filter(|quad| {
            quad.height < 3.0
                && matches!(&quad.content, QuadContent::Rect { color, .. } if *color == ink)
        })
        .count()
}

#[test]
fn a_link_is_underlined_under_the_pointer_and_with_the_keyboard() {
    let mut chat = Chat::new(&[AROUND]);
    let (first, _) = chat.link(1);
    chat.shell.tree.mouse_move(1.0, 1.0);
    chat.shell.pass();
    assert_eq!(underlines(&mut chat, 1), 0);
    chat.shell.tree.mouse_move(first.0, first.1);
    chat.shell.pass();
    assert_eq!(underlines(&mut chat, 1), 1);
    chat.shell.tree.mouse_move(1.0, 1.0);
    chat.shell.pass();
    assert_eq!(underlines(&mut chat, 1), 0);
    while chat.shell.focused().as_deref() != Some("message-1") {
        chat.shell.key("Tab");
    }
    chat.shell.key("ArrowRight");
    assert_eq!(underlines(&mut chat, 1), 1);
}

#[test]
fn the_menu_finds_the_link_in_a_list_that_is_scrolled_and_at_the_edge_of_a_row() {
    let address = long_address();
    let mut said = vec!["Nothing to open"; 60];
    let last = format!("See {address} or https://example.org/b");
    said.push(&last);
    let mut chat = Chat::new(&said);
    let rows = chat.hands(61);
    let half_row = chat.row_height() / 2.0;
    let first = rows[0][0];
    let second = rows[1][rows[1].len() / 2];
    let end = rows[rows.len() - 1][rows[rows.len() - 1].len() - 1];
    for (at, wanted) in [
        (first, address.as_str()),
        ((second.0, second.1 - half_row + 0.6), &address),
        ((second.0, second.1 + half_row - 0.6), &address),
        (end, "https://example.org/b"),
    ] {
        chat.press(at, MouseButton::Right);
        chat.shell.click("message-menu-open-link");
        assert_eq!(chat.opened(), [wanted], "{at:?}");
    }
}

#[test]
fn a_selection_runs_through_texts_with_and_without_links() {
    let mut chat = Chat::new(&["The first one", AROUND, "The last one"]);
    let (x, y, _, _) = chat.shell.bounds("message-text-1");
    let (other, end, width, height) = chat.shell.bounds("message-text-3");
    chat.drag(
        (x + 0.5, y + 5.0),
        (other + width - 1.0, end + height / 2.0),
    );
    let selected = chat.shell.tree.selected_text().expect("a selection");
    let mut from = 0;
    for part in ["The first one", AROUND, "The last one"] {
        from += selected[from..]
            .find(part)
            .unwrap_or_else(|| panic!("{part:?} in {selected:?}"));
    }
    assert_eq!(chat.opened(), [""; 0]);
}

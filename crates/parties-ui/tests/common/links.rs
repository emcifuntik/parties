//! A chat whose messages a test writes, with the links it finds in them.
//! Nothing is opened: what is asked for is written down.

use std::sync::{Arc, Mutex};

use lurq::{app::events::MouseButton, node::CursorIcon};
use parties_ui::{
    Command, ShellModel, ShellState,
    fixtures::{self, FixtureCore, Pictures},
    model::{ChatItem, MessageId},
    theme::TextRole,
};

use super::Harness;

/// A chat on what `messages` say, whose commands are answered as the
/// fixture does and written down.
pub struct Chat {
    pub shell: Harness,
    pub asked: Arc<Mutex<Vec<Command>>>,
}

/// A point of the window.
pub type Point = (f32, f32);

pub fn state(messages: &[&str]) -> ShellState {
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
    pub fn new(messages: &[&str]) -> Self {
        Self::with(state(messages))
    }

    pub fn with(state: ShellState) -> Self {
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
    pub fn opened(&self) -> Vec<String> {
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
    pub fn hands(&mut self, message: u64) -> Vec<Vec<Point>> {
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
    pub fn link(&mut self, message: u64) -> (Point, Point) {
        let rows = self.hands(message);
        let row = rows.into_iter().find(|row| !row.is_empty());
        let row = row.expect("a link in the message");
        (row[0], row[row.len() - 1])
    }

    pub fn row_height(&self) -> f32 {
        let style = TextRole::Body.style();
        style.font_size * style.line_height
    }

    pub fn press(&mut self, (x, y): Point, button: MouseButton) {
        self.shell.tree.mouse_move(x, y);
        self.shell.tree.mouse_down(x, y, button);
        // The window draws what the press changed before the button is up.
        self.shell.pass();
        self.shell.tree.mouse_up(x, y, button);
        self.shell.pass();
    }

    pub fn drag(&mut self, from: Point, to: Point) {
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
pub fn wait_out_a_double_click() {
    std::thread::sleep(std::time::Duration::from_millis(550));
}

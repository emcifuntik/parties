//! A chat longer than its panel, for the test files that scroll it.

use lurq::app::events::ScrollPhase;
use parties_ui::{
    fixtures::{self, Pictures},
    model::{ChatItem, Message, MessageId, ShellState},
};

use super::Harness;

/// The first message of the long chat, and how many it has. The fixture
/// gives no message of its own such a number.
pub const FIRST: u64 = 5000;
pub const MANY: u64 = 40;
pub const LAST: u64 = FIRST + MANY - 1;

/// A message of somebody else. Some are higher than others.
pub fn message(state: &ShellState, id: u64) -> ChatItem {
    let template = state.chat.items.iter().find_map(|item| match item {
        ChatItem::Message(entry) => Some(entry),
        _ => None,
    });
    let template = template.expect("the chat of the fixture has messages");
    ChatItem::from(Message {
        id: MessageId(id),
        text: "The next round starts in ten minutes. ".repeat(1 + (id % 4) as usize * 5),
        attachments: Vec::new(),
        reactions: Vec::new(),
        reply_to: None,
        pinned: false,
        mine: false,
        ..(**template).clone()
    })
}

/// The window on a chat of many messages, still or moving.
pub fn long_state() -> ShellState {
    let mut state = fixtures::glass_shell(&Pictures::none());
    state.chat.items = (FIRST..=LAST).map(|id| message(&state, id)).collect();
    state
}

/// Changes the chat the way the core does, and draws one frame.
pub fn change(shell: &mut Harness, edit: impl FnOnce(&mut ShellState)) {
    let mut state = shell.model.snapshot();
    edit(&mut state);
    shell.model.apply(state);
    shell.pass();
}

pub fn comes(shell: &mut Harness, id: u64) {
    change(shell, |state| {
        let item = message(state, id);
        state.chat.items.push(item);
    });
}

/// Turns the wheel over the messages: up for a positive `by`.
pub fn wheel(shell: &mut Harness, by: f32) {
    let (x, y, width, _) = shell.bounds("chat");
    let (x, y) = (x + width / 2.0, y + 300.0);
    shell.tree.scroll(x, y, 0.0, by, ScrollPhase::Scroll);
    shell.pass();
}

/// How far under the last message the composer is, or the line that says
/// who is typing.
pub fn under(shell: &mut Harness, last: u64) -> f32 {
    let (_, y, _, height) = shell.bounds(&format!("message-{last}"));
    let next = if shell.exists("chat-typing") {
        "chat-typing"
    } else {
        "composer"
    };
    shell.bounds(next).1 - (y + height)
}

/// The end of the chat is in view, with `last` as its last message.
pub fn at_end(shell: &mut Harness, last: u64) -> bool {
    let gap = under(shell, last);
    (0.0..24.0).contains(&gap)
}

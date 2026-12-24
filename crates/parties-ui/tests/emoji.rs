//! Headless tests of the emoji picker: the button of the composer opens
//! it, a page, a search by name, a press on an emoji that puts it into
//! the draft where the caret is, the emoji used last, and a reaction
//! with any emoji from the menu of a message.

mod common;

use common::Harness;
use lurq::{app::events::MouseButton, layout::quad::QuadContent};
use parties_ui::{
    components::emoji_picker::cell_id,
    fixtures::{self, MESSAGE_SARA, Pictures},
    model::{ChatItem, EmojiPicker, Message, MessageId, ShellState},
};

const FIRE: &str = "\u{1f525}";
const PARTY_POPPER: &str = "\u{1f389}";
const GRINNING: &str = "\u{1f600}";

fn key(shell: &mut Harness, name: &str) {
    shell
        .tree
        .key_down(name.to_owned(), name.to_owned(), false, false, false);
    shell
        .tree
        .key_up(name.to_owned(), name.to_owned(), false, false, false);
    shell.pass();
    shell.pass();
}

fn type_text(shell: &mut Harness, text: &str) {
    for letter in text.chars() {
        key(shell, &letter.to_string());
    }
}

fn state(shell: &Harness) -> ShellState {
    shell.model.snapshot()
}

fn focused(shell: &Harness) -> Option<String> {
    shell
        .tree
        .focused_element()
        .and_then(|element| element.id().map(str::to_owned))
}

fn message(shell: &Harness, id: MessageId) -> Message {
    state(shell)
        .chat
        .items
        .into_iter()
        .find_map(|item| match item {
            ChatItem::Message(message) if message.id == id => Some(*message),
            _ => None,
        })
        .expect("the message is in the chat")
}

fn right_press(shell: &mut Harness, id: &str) {
    let (x, y, width, height) = shell.bounds(id);
    let (x, y) = (x + width / 2.0, y + height / 2.0);
    shell.tree.mouse_move(x, y);
    shell.tree.mouse_down(x, y, MouseButton::Right);
    shell.tree.mouse_up(x, y, MouseButton::Right);
    shell.pass();
}

/// A window on the chat with an empty draft.
fn fresh() -> Harness {
    let mut shell = Harness::new();
    shell.model.draft_signal().set(String::new());
    shell.pass();
    shell
}

fn open(shell: &mut Harness) {
    shell.click("composer-emoji");
    // The picker is drawn, and then has the keyboard.
    shell.pass();
    shell.pass();
    assert!(shell.exists("emoji-picker"), "the button opens the picker");
}

#[test]
fn the_button_of_the_composer_opens_and_closes_the_picker() {
    let mut shell = fresh();
    assert!(!shell.exists("emoji-picker"));
    assert_eq!(state(&shell).emoji_picker, None);
    open(&mut shell);
    // Whoever reads the state of the window sees that the picker lies
    // over it, and what it is open for.
    assert_eq!(
        state(&shell)
            .emoji_picker
            .map(|picker| (picker.target, picker.search)),
        Some((parties_ui::model::EmojiTarget::Draft, String::new()))
    );
    // Inside the window, above the composer, and the search has the
    // keyboard: a name is typed at once.
    let picker = shell.bounds("emoji-picker");
    let composer = shell.bounds("composer");
    assert!(
        picker.0 >= 0.0 && picker.0 + picker.2 <= 1440.0,
        "{picker:?}"
    );
    assert!(
        picker.1 >= 0.0 && picker.1 + picker.3 <= composer.1,
        "{picker:?}"
    );
    assert_eq!(focused(&shell).as_deref(), Some("emoji-search-input"));
    // Nothing was used yet: the first page shown is the first with emoji.
    assert_eq!(shell.text("emoji-title"), "Smileys and emotion");
    assert!(shell.has_class("emoji-tab-smileys", "on"));
    assert!(shell.exists(&cell_id(GRINNING)));

    // The same button closes it.
    shell.click("composer-emoji");
    shell.pass();
    assert!(!shell.exists("emoji-picker"));
    assert_eq!(state(&shell).emoji_picker, None);
    // And so does Escape, which closes the picker and nothing under it.
    shell
        .model
        .dispatch(parties_ui::Command::ReplyTo(MESSAGE_SARA));
    shell.pass();
    open(&mut shell);
    key(&mut shell, "Escape");
    assert!(!shell.exists("emoji-picker"));
    assert!(state(&shell).chat.replying.is_some(), "the answer is kept");
    assert_eq!(focused(&shell).as_deref(), Some("composer-input"));
}

#[test]
fn an_emoji_goes_into_the_draft_where_the_caret_is() {
    let mut shell = fresh();
    shell.click("composer-input");
    type_text(&mut shell, "ab");
    key(&mut shell, "ArrowLeft");
    open(&mut shell);
    shell.click(&cell_id(GRINNING));
    shell.pass();
    assert_eq!(state(&shell).draft, format!("a{GRINNING}b"));
    assert!(
        !shell.exists("emoji-picker"),
        "the picker closes with the pick"
    );
    // The sentence goes on behind the emoji.
    assert_eq!(focused(&shell).as_deref(), Some("composer-input"));
    type_text(&mut shell, "c");
    assert_eq!(state(&shell).draft, format!("a{GRINNING}cb"));
}

#[test]
fn a_page_is_chosen_by_its_tab() {
    let mut shell = fresh();
    open(&mut shell);
    for (slug, title) in [
        ("people", "People and body"),
        ("nature", "Animals and nature"),
        ("food", "Food and drink"),
        ("travel", "Travel and places"),
        ("activities", "Activities"),
        ("objects", "Objects"),
        ("symbols", "Symbols"),
        ("flags", "Flags"),
        ("smileys", "Smileys and emotion"),
    ] {
        shell.click(&format!("emoji-tab-{slug}"));
        shell.pass();
        assert_eq!(shell.text("emoji-title"), title);
        assert!(shell.has_class(&format!("emoji-tab-{slug}"), "on"));
        let cells = shell.tree.get_elements_by_class_name("emoji").len();
        assert!(cells >= 9, "the page {slug} shows emoji: {cells}");
    }
    shell.click("emoji-tab-activities");
    shell.pass();
    assert!(shell.exists(&cell_id(PARTY_POPPER)));
    // Every cell is inside the picker across, whatever the page.
    let picker = shell.bounds("emoji-picker");
    let cell = shell.bounds(&cell_id(PARTY_POPPER));
    assert!(cell.0 >= picker.0 && cell.0 + cell.2 <= picker.0 + picker.2);
}

#[test]
fn an_emoji_is_found_by_its_name() {
    let mut shell = fresh();
    open(&mut shell);
    type_text(&mut shell, "fire");
    assert_eq!(
        state(&shell).emoji_picker.map(|picker| picker.search),
        Some("fire".to_owned())
    );
    assert_eq!(shell.text("emoji-title"), "Emoji called \"fire\"");
    assert!(shell.exists(&cell_id(FIRE)));
    assert!(!shell.exists(&cell_id(GRINNING)));

    // Enter takes the first one found.
    key(&mut shell, "Enter");
    assert!(!shell.exists("emoji-picker"));
    assert_eq!(state(&shell).draft, FIRE);
    assert_eq!(
        state(&shell).chat.items.len(),
        fresh_items(),
        "nothing was sent"
    );

    // A name no emoji has says so.
    open(&mut shell);
    type_text(&mut shell, "qqqq");
    assert_eq!(shell.text("emoji-title"), "No emoji is called \"qqqq\"");
    assert_eq!(shell.text("emoji-empty"), "Try another name.");
    key(&mut shell, "Enter");
    assert!(shell.exists("emoji-picker"), "nothing to take: it stays");
    assert_eq!(state(&shell).draft, FIRE);
}

fn fresh_items() -> usize {
    state(&fresh()).chat.items.len()
}

#[test]
fn the_emoji_used_last_are_the_first_page() {
    let mut shell = fresh();
    assert!(state(&shell).recent_emoji.is_empty());
    open(&mut shell);
    shell.click("emoji-tab-recent");
    shell.pass();
    assert_eq!(shell.text("emoji-empty"), "The emoji you use will be here.");
    shell.click("emoji-tab-activities");
    shell.pass();
    shell.click(&cell_id(PARTY_POPPER));
    shell.pass();
    open(&mut shell);
    type_text(&mut shell, "fire");
    shell.click(&cell_id(FIRE));
    shell.pass();
    assert_eq!(state(&shell).recent_emoji, [FIRE, PARTY_POPPER]);

    // The picker opens on them now, newest first.
    open(&mut shell);
    assert_eq!(shell.text("emoji-title"), "Recently used");
    assert!(shell.has_class("emoji-tab-recent", "on"));
    let fire = shell.bounds(&cell_id(FIRE));
    let popper = shell.bounds(&cell_id(PARTY_POPPER));
    assert!(fire.0 < popper.0 && fire.1 == popper.1);
    // One used again moves to the front and is not there twice.
    shell.click(&cell_id(PARTY_POPPER));
    shell.pass();
    assert_eq!(state(&shell).recent_emoji, [PARTY_POPPER, FIRE]);
    // The list is bounded.
    let mut recent = Vec::new();
    for emoji in emojis::iter().take(2 * EmojiPicker::MAX_RECENT) {
        recent = parties_ui::model::emoji::picked(recent, emoji.as_str());
    }
    assert_eq!(recent.len(), EmojiPicker::MAX_RECENT);
}

#[test]
fn a_message_takes_any_emoji_as_a_reaction() {
    let mut shell = fresh();
    let before = message(&shell, MESSAGE_SARA).reactions;
    assert!(before.iter().all(|reaction| reaction.emoji != PARTY_POPPER));

    right_press(&mut shell, "message-3");
    assert!(shell.exists("message-menu"));
    shell.click("message-menu-react");
    shell.pass();
    assert!(state(&shell).chat.menu.is_none(), "the menu gave way");
    assert!(shell.exists("emoji-picker"));
    shell.click("emoji-tab-activities");
    shell.pass();
    shell.click(&cell_id(PARTY_POPPER));
    shell.pass();
    assert!(!shell.exists("emoji-picker"));

    let after = message(&shell, MESSAGE_SARA).reactions;
    assert_eq!(after.len(), before.len() + 1);
    let added = after
        .iter()
        .position(|reaction| reaction.emoji == PARTY_POPPER)
        .expect("the reaction is on the message");
    assert_eq!((after[added].count, after[added].mine), (1, true));
    assert_eq!(state(&shell).draft, "", "the draft is not where it went");
    // Its chip shows the emoji and takes the reaction back.
    let chip = format!("message-3-reaction-{added}");
    assert!(shell.exists(&chip));
    shell.click(&chip);
    assert_eq!(message(&shell, MESSAGE_SARA).reactions, before);
}

/// How large the text `needle`, which is drawn once, is: 1 at rest.
fn scale(shell: &mut Harness, needle: &str) -> f32 {
    let found: Vec<f32> = shell
        .quads()
        .iter()
        .filter_map(|quad| match &quad.content {
            QuadContent::Text { text, .. } if text.contains(needle) => Some(quad.transform.a),
            _ => None,
        })
        .collect();
    assert_eq!(found.len(), 1, "{needle:?} is drawn once: {found:?}");
    found[0]
}

/// A message of somebody else comes in.
fn message_arrives(shell: &mut Harness) {
    let mut now = state(shell);
    let mut new = message(shell, MESSAGE_SARA);
    new.id = MessageId(1_000_000);
    now.chat.items.push(ChatItem::Message(Box::new(new)));
    shell.model.apply(now);
}

#[test]
fn what_is_open_over_the_chat_does_not_open_again_as_a_message_arrives() {
    /// A text of what opens, and what a person does to open it.
    type Opened = (&'static str, fn(&mut Harness));
    let opened_by: [Opened; 3] = [
        ("Smileys and emotion", |shell| shell.click("composer-emoji")),
        ("Smileys and emotion", |shell| {
            right_press(shell, "message-3");
            shell.click("message-menu-react");
        }),
        ("Copy text", |shell| right_press(shell, "message-3")),
    ];
    for (needle, opens) in opened_by {
        let mut shell = Harness::moving(fixtures::glass_shell(&Pictures::none()));
        opens(&mut shell);
        shell.pass();
        shell.advance(16);
        assert!(scale(&mut shell, needle) < 1.0, "{needle}: it opens");
        shell.settle();
        assert_eq!(scale(&mut shell, needle), 1.0);

        message_arrives(&mut shell);
        for _ in 0..6 {
            shell.pass();
            assert_eq!(scale(&mut shell, needle), 1.0, "{needle}: it stays open");
            shell.advance(16);
        }
        assert!(shell.exists("message-1000000"), "the message is there");
    }
}

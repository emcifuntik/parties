//! Text chat between two members, and files.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::audit;
use crate::client::{Area, Client, NETWORK, Res, SHORTLY, SOON};
use crate::png;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::tree::Layout;
use crate::world::{NAME_B, World};

use super::{
    calm, failure_line, members, message_with, open_chat, retry_links, say, says_why, sent,
};

/// Opens the menu of a message, as a press of the right button does.
fn menu_of(client: &Client, message: &str) -> Res<()> {
    let node = client.reach(&format!("message-text-{message}"))?;
    let (x, y) = node.rect.center();
    client.right_click_at(x, y)?;
    client.settle();
    client.wait_id("message-menu")?;
    Ok(())
}

/// Chooses a row of the menu of a message.
fn choose(client: &Client, message: &str, row: &str) -> Res<()> {
    menu_of(client, message)?;
    client.click(&format!("message-menu-{row}"))?;
    Ok(())
}

/// Waits until the other side shows a message with this text.
fn arrives(world: &World, to: &Client, text: &str, step: &str) -> Option<String> {
    let layout = to.wait_layout(&format!("the message \"{text}\""), NETWORK, |layout| {
        message_with(layout, text).is_some()
    });
    let id = layout.ok().and_then(|layout| message_with(&layout, text));
    world.report.add(
        step,
        if id.is_some() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        if id.is_some() {
            String::new()
        } else {
            format!(
                "\"{text}\" did not show in the window of client {}",
                to.name
            )
        },
        None,
        &if id.is_some() {
            Vec::new()
        } else {
            to.shot_or_none(step)
        },
    );
    id
}

/// What the composer holds.
fn draft_of(client: &Client) -> Res<String> {
    Ok(client
        .state()?
        .at("draft")
        .as_str()
        .unwrap_or_default()
        .to_owned())
}

/// Empties the composer, with a press on it.
fn empty_composer(client: &Client) -> Res<()> {
    client.click("composer-input")?;
    client.key("a", &["ctrl"])?;
    client.key("Backspace", &[])?;
    Ok(())
}

/// Whether the composer has the keyboard: a letter typed without a press
/// on the field lands in what it holds. The letter is taken out again.
fn has_keyboard(client: &Client) -> Res<bool> {
    let before = draft_of(client)?;
    client.type_text("q")?;
    let typed = draft_of(client)? != before;
    if typed {
        client.key("Backspace", &[])?;
    }
    Ok(typed)
}

/// Reports whether the composer has the keyboard after `after`: the user
/// goes on typing there without a press on the field.
fn keyboard_stays(world: &World, client: &Client, after: &str) -> Res<bool> {
    let typed = has_keyboard(client)?;
    world.report.add(
        &format!("the composer has the keyboard after {after}"),
        if typed { Outcome::Pass } else { Outcome::Fail },
        if typed {
            String::new()
        } else {
            "a letter typed without a press on the field went nowhere".to_owned()
        },
        None,
        &if typed {
            Vec::new()
        } else {
            client.shot_or_none("keyboard-not-in-composer")
        },
    );
    Ok(typed)
}

/// Types into the composer after a row of the message menu set it to
/// edit or to reply, and sends. The composer should have the keyboard
/// by then; when it does not, the field is pressed, as a person would.
fn type_into_mode(world: &World, client: &Client, text: &str, row: &str) -> Res<()> {
    let before = client.state()?.at("draft").clone();
    client.type_text(text)?;
    let focused = *client.state()?.at("draft") != before;
    world.report.check(
        &format!("after \"{row}\" of the message menu the composer has the keyboard"),
        focused,
        if focused {
            ""
        } else {
            "what was typed went nowhere until the field was pressed"
        },
    );
    if !focused {
        client.click("composer-input")?;
        client.key("End", &["ctrl"])?;
        client.type_text(text)?;
    }
    client.key("Enter", &[])?;
    sent(world, client)
}

fn both(world: &mut World) -> Res<(Arc<Client>, Arc<Client>)> {
    let (a, b) = members(world)?;
    open_chat(&a)?;
    open_chat(&b)?;
    Ok((a, b))
}

pub fn chat(world: &mut World) -> Res<()> {
    let (a, b) = both(world)?;

    // Both ways, with Enter and with the button.
    let first = say(world, &a, "Hello from the owner")?;
    keyboard_stays(world, &a, "a message was sent with Enter")?;
    arrives(
        world,
        &b,
        "Hello from the owner",
        "a message of the owner arrives at the member",
    );
    b.click("composer-input")?;
    b.type_text("And hello back")?;
    let ready = b
        .layout()?
        .by_id("composer-send")
        .is_some_and(|send| send.has_class("ready"));
    b.click("composer-send")?;
    sent(world, &b)?;
    world
        .report
        .check("the send button is ready once there is text", ready, "");
    keyboard_stays(world, &b, "a message was sent with the button")?;
    arrives(
        world,
        &a,
        "And hello back",
        "a message sent with the button arrives at the owner",
    );
    world.report.check(
        "the composer is empty after a message went",
        b.state()?.at("draft") == "",
        format!("the draft is {}", b.state()?.at("draft")),
    );

    // Other alphabets and emoji, typed and pasted.
    let cyrillic = "Привет, как дела? Всё хорошо";
    say(world, &a, cyrillic)?;
    arrives(
        world,
        &b,
        cyrillic,
        "a message in Cyrillic arrives as it was typed",
    );
    let emoji = "Party time \u{1F389}\u{1F525} caf\u{e9} na\u{ef}ve";
    say(world, &b, emoji)?;
    arrives(
        world,
        &a,
        "Party time",
        "a message with emoji and accents arrives",
    );
    let pasted = "Pasted: line with\ttab, \"quotes\" and Ünïcödé — done";
    a.click("composer-input")?;
    a.paste(pasted)?;
    world.report.check(
        "a paste goes into the composer",
        a.state()?
            .at("draft")
            .as_str()
            .is_some_and(|draft| draft.contains("Pasted: line")),
        format!("the draft is {}", a.state()?.at("draft")),
    );
    a.key("Enter", &[])?;
    sent(world, &a)?;
    arrives(world, &b, "Pasted: line", "a pasted message arrives");
    // Shift and Enter make a line, not a message.
    a.click("composer-input")?;
    a.type_text("two")?;
    a.key("Enter", &["shift"])?;
    let after_key = a.state()?.at("draft").to_string();
    a.type_text("lines")?;
    let after_text = a.state()?.at("draft").to_string();
    let two_lines = after_text.contains("\\n") && after_text.contains("lines");
    let mut seen = format!(
        "after \"two\" and Shift+Enter the draft is {after_key}; after \"lines\" it is {after_text}"
    );
    if !two_lines && !after_text.contains("lines") {
        // Where did the letters go? Into the field again once it is
        // pressed: then Shift+Enter took the keyboard from it.
        a.click("composer-input")?;
        a.type_text("x")?;
        let again = a.state()?.at("draft").to_string();
        seen.push_str(&format!(
            "; what was typed after Shift+Enter went nowhere, and after a press on the field \"x\" gives {again}: \
             Shift+Enter takes the keyboard from the composer"
        ));
    }
    world.report.add(
        "Shift and Enter make a new line in the composer",
        if two_lines {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        seen,
        None,
        &a.shot_or_none("composer-two-lines"),
    );
    // Enter sends the lines as one message.
    if two_lines {
        a.key("Enter", &[])?;
        sent(world, &a)?;
        let both = b
            .wait_layout("the message of two lines", NETWORK, |layout| {
                message_with(layout, "lines").is_some_and(|id| {
                    layout
                        .text_in(&format!("message-text-{id}"))
                        .contains("two")
                })
            })
            .is_ok();
        world.report.add(
            "Enter sends the lines of the composer as one message",
            if both && draft_of(&a)?.is_empty() {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "the member sees \"{}\"; the draft of the sender is \"{}\"",
                message_with(&b.layout()?, "lines")
                    .map(|id| b
                        .layout()
                        .map(|layout| layout.text_in(&format!("message-text-{id}")))
                        .unwrap_or_default())
                    .unwrap_or_default(),
                draft_of(&a)?
            ),
            None,
            &b.shot_or_none("message-of-two-lines"),
        );
    }
    empty_composer(&a)?;

    // The layout of a chat with such messages, on both sides.
    for client in [&a, &b] {
        client.settle();
        let shot = client.shot_or_none("chat-with-messages");
        let seen: Vec<screen::Seen> = audit::audit(&client.layout()?, &audit::Options::default())
            .into_iter()
            .map(|finding| (finding, Vec::new(), shot.first().cloned()))
            .collect();
        screen::report_findings(
            world,
            &format!("layout of the chat with messages, client {}", client.name),
            &seen,
            &shot,
        );
    }

    // Typing is told to the other side.
    b.click("composer-input")?;
    b.type_text("typing...")?;
    let told = a
        .wait(
            "the note that the other one types",
            SOON,
            |state, layout| {
                state
                    .at("chat.typing")
                    .as_array()
                    .is_some_and(|typing| !typing.is_empty())
                    && layout
                        .text_in("chat-typing")
                        .contains(NAME_B.split(' ').next().unwrap_or(NAME_B))
            },
        )
        .is_ok();
    world
        .report
        .check("the owner is told that the member types", told, "");
    b.key("a", &["ctrl"])?;
    b.key("Backspace", &[])?;

    // The menu of a message.
    let opened = {
        let node = a.reach(&format!("message-text-{first}"))?;
        let (x, y) = node.rect.center();
        a.hover_at(x, y)?;
        a.settle();
        a.record(&Area::Window, 90)?;
        a.right_click_at(x, y)?;
        a.sheet(
            "message-menu-opens",
            Duration::from_millis(260),
            Duration::from_millis(2600),
        )?
    };
    let layout = a.wait_id("message-menu")?;
    world.report.pass(
        "a press of the right button on a message opens its menu",
        layout.text_in("message-menu"),
    );
    screen::expect_animated(world, "the message menu comes in animated", &opened);
    let shot = a.shot_or_none("message-menu");
    let seen: Vec<screen::Seen> = screen::overlay_findings(&layout, &Screen::default())
        .into_iter()
        .map(|finding| (finding, Vec::new(), shot.first().cloned()))
        .collect();
    screen::report_findings(world, "layout of the message menu", &seen, &shot);
    a.escape()?;
    world.report.check(
        "Escape closes the message menu",
        !truthy(a.state()?.at("chat.menu")),
        "",
    );

    // Copy.
    choose(&a, &first, "copy")?;
    let copied = a.wait_state("the text on the clipboard", SOON, |state| {
        state.system["clipboard"] == "Hello from the owner"
    });
    world.report.check(
        "\"Copy text\" puts the text of the message on the clipboard",
        copied.is_ok(),
        format!("the clipboard holds {}", a.state()?.system["clipboard"]),
    );

    // Edit.
    choose(&a, &first, "edit")?;
    let editing = a.wait_state("the composer to edit", SOON, |state| {
        truthy(state.at("chat.editing"))
    });
    world.report.check(
        "\"Edit\" puts the message into the composer",
        editing.is_ok() && a.state()?.at("draft") == "Hello from the owner",
        format!("the draft is {}", a.state()?.at("draft")),
    );
    type_into_mode(world, &a, ", edited", "Edit")?;
    let edited = b
        .wait_layout("the edited text", NETWORK, |layout| {
            layout
                .text_in(&format!("message-text-{first}"))
                .contains(", edited")
                && layout.has(&format!("message-{first}-edited"))
        })
        .is_ok();
    world.report.check(
        "an edit shows at the other side, marked as edited",
        edited,
        format!(
            "the member sees \"{}\"",
            b.layout()?.text_in(&format!("message-text-{first}"))
        ),
    );

    // Reply.
    choose(&b, &first, "reply")?;
    let replying = b.wait_state("the composer to reply", SOON, |state| {
        truthy(state.at("chat.replying"))
    });
    world.report.check(
        "\"Reply\" sets the composer to answer the message",
        replying.is_ok() && b.layout()?.has("composer-mode"),
        b.layout()?.text_in("composer-mode"),
    );
    type_into_mode(world, &b, "This is a reply", "Reply")?;
    let reply = arrives(world, &a, "This is a reply", "a reply arrives");
    if let Some(reply) = reply {
        let layout = a.layout()?;
        world.report.check(
            "a reply shows what it answers",
            layout
                .text_in(&format!("message-{reply}"))
                .contains("Hello from the owner"),
            layout.text_in(&format!("message-{reply}")),
        );
    }

    // Reactions.
    choose(&b, &first, "thumbs-up")?;
    let reacted = a
        .wait_state("the reaction at the owner", NETWORK, |state| {
            state.at("chat.items").to_string().contains('\u{1f44d}')
        })
        .is_ok();
    world.report.add(
        "a reaction shows at the other side",
        if reacted {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        "",
        None,
        &a.shot_or_none("reaction"),
    );
    emoji_picker(world, &a, &b)?;
    reaction_of_any_emoji(world, &a, &b, &first)?;

    // Pin, and the list of pins.
    choose(&a, &first, "pin")?;
    let pinned = b
        .wait_layout("the pin mark", NETWORK, |layout| {
            layout.has(&format!("message-{first}-pinned"))
        })
        .is_ok();
    world
        .report
        .check("a pinned message is marked at the other side", pinned, "");
    let drawer = press::press(&b, "chat-pinned", "pinned-drawer-opens", &Area::Window)?;
    let listed = b
        .wait_layout("the pinned message in the list", NETWORK, |layout| {
            layout.has(&format!("chat-drawer-message-{first}"))
        })
        .is_ok();
    world.report.add(
        "the list of pinned messages has the pinned message",
        if listed { Outcome::Pass } else { Outcome::Fail },
        b.layout()?.text_in("chat-drawer"),
        None,
        &b.shot_or_none("pinned-drawer"),
    );
    screen::expect_animated(world, "the list of pins comes in animated", &drawer.motion);
    calm(&b);

    // Search.
    a.click("chat-search")?;
    a.wait_id("chat-search-input")?;
    a.click("chat-search-input")?;
    a.type_text("Привет")?;
    a.key("Enter", &[])?;
    let found = a
        .wait_layout("the search result", NETWORK, |layout| {
            layout
                .with_prefix("chat-drawer-message-")
                .iter()
                .any(|row| layout.text_of(row).contains("Привет"))
        })
        .is_ok();
    world.report.add(
        "a search finds a message by a word in Cyrillic",
        if found { Outcome::Pass } else { Outcome::Fail },
        a.layout()?.text_in("chat-drawer"),
        None,
        &a.shot_or_none("search"),
    );
    calm(&a);
    if a.layout()?.has("chat-search-input") {
        a.click("chat-search")?;
    }

    mention(world, &a, &b)?;

    // Delete.
    let doomed = say(world, &b, "This one goes away")?;
    arrives(
        world,
        &a,
        "This one goes away",
        "the message to delete arrives",
    );
    choose(&b, &doomed, "delete")?;
    if b.shows_shortly("prompt-accept") {
        // The question before something that cannot be taken back: Enter
        // is no answer to it, and Escape takes it away with nothing done.
        b.key("Enter", &[])?;
        std::thread::sleep(SHORTLY);
        let state = b.state()?;
        let kept = truthy(state.at("prompt"))
            && b.layout()?.has(&format!("message-text-{doomed}"))
            && a.layout()?.has(&format!("message-text-{doomed}"));
        world.report.add(
            "Enter does not press the button of a dialog that deletes",
            if kept { Outcome::Pass } else { Outcome::Fail },
            format!(
                "after Enter the question is {}; the message is {} at who asked",
                if truthy(state.at("prompt")) {
                    "still open"
                } else {
                    "gone"
                },
                if b.layout()?.has(&format!("message-text-{doomed}")) {
                    "still there"
                } else {
                    "gone"
                }
            ),
            None,
            &b.shot_or_none("enter-on-a-delete-question"),
        );
        if truthy(b.state()?.at("prompt")) {
            b.escape()?;
            let closed = b
                .wait_state("the question to close", SOON, |state| {
                    !truthy(state.at("prompt"))
                })
                .is_ok();
            world.report.check(
                "Escape closes the question and deletes nothing",
                closed && b.layout()?.has(&format!("message-text-{doomed}")),
                "",
            );
            if closed {
                keyboard_stays(world, &b, "a dialog was closed")?;
            }
        }
        if b.layout()?.has(&format!("message-text-{doomed}")) {
            choose(&b, &doomed, "delete")?;
            b.wait_id("prompt-accept")?;
            b.click("prompt-accept")?;
        }
    }
    let gone = a
        .wait_layout("the deleted message to go", NETWORK, |layout| {
            !layout.has(&format!("message-text-{doomed}"))
        })
        .is_ok();
    world
        .report
        .check("a deleted message goes at the other side too", gone, "");

    refused(world, &a)?;
    Ok(())
}

/// The first emoji the picker shows: the id of its cell and the emoji.
fn first_cell(layout: &Layout) -> Option<(String, String)> {
    let cell = layout
        .with_prefix("emoji-")
        .into_iter()
        .find(|node| node.has_class("emoji"))?;
    Some((cell.id.clone()?, layout.text_of(cell).trim().to_owned()))
}

/// Opens the emoji picker of the composer with a press on its button.
fn open_picker(client: &Client) -> Res<Layout> {
    client.click("composer-emoji")?;
    let (_, layout) = client.wait("the emoji picker", SOON, |state, layout| {
        truthy(state.at("emoji_picker")) && layout.has("emoji-picker")
    })?;
    Ok(layout)
}

/// Types a name into the search field of the open picker. The keyboard
/// should be there as the picker opens; says whether it was, and presses
/// the field when it was not.
fn search_emoji(client: &Client, name: &str) -> Res<bool> {
    client.type_text(name)?;
    let had_keyboard = client.state()?.at("emoji_picker.search") == name;
    if !had_keyboard {
        client.click("emoji-search-input")?;
        client.key("a", &["ctrl"])?;
        client.type_text(name)?;
    }
    client.wait_state("the search of the picker", SOON, |state| {
        state.at("emoji_picker.search") == name
    })?;
    Ok(had_keyboard)
}

/// The emoji picker of the composer: the page it opens on, its search,
/// Enter, the emoji used last, a tab, a press on an emoji, and the ways
/// it closes.
fn emoji_picker(world: &World, a: &Client, b: &Client) -> Res<()> {
    empty_composer(a)?;
    let had_recent = a
        .state()?
        .at("recent_emoji")
        .as_array()
        .is_some_and(|recent| !recent.is_empty());
    let opened = press::press(a, "composer-emoji", "emoji-picker-opens", &Area::Window)?;
    let open = truthy(opened.after.at("emoji_picker")) && opened.layout.has("emoji-picker");
    if !open {
        world.report.add(
            "the emoji button of the composer opens the emoji picker",
            Outcome::Fail,
            opened.effect(),
            None,
            std::slice::from_ref(&opened.motion.sheet),
        );
        calm(a);
        return Ok(());
    }
    world.report.pass(
        "the emoji button of the composer opens the emoji picker",
        opened.effect(),
    );
    screen::expect_animated(world, "the emoji picker comes in animated", &opened.motion);
    let shot = a.shot_or_none("emoji-picker");
    let seen: Vec<screen::Seen> = screen::overlay_findings(&opened.layout, &Screen::default())
        .into_iter()
        .map(|finding| (finding, Vec::new(), shot.first().cloned()))
        .collect();
    screen::report_findings(world, "layout of the emoji picker", &seen, &shot);
    let group = opened.after.at("emoji_picker.group").to_string();
    world.report.check(
        "the picker opens on the emoji used last, or on its first page when none was used yet",
        group.contains(if had_recent { "Recent" } else { "Smileys" }),
        format!(
            "emoji were used before: {had_recent}; the page is {group}, titled \"{}\"",
            opened.layout.text_in("emoji-title")
        ),
    );

    // A name narrows the emoji, and Enter takes the first of them.
    let had_keyboard = search_emoji(a, "fire")?;
    world.report.check(
        "the search field of the picker has the keyboard as the picker opens",
        had_keyboard,
        if had_keyboard {
            ""
        } else {
            "what was typed went nowhere until the field was pressed"
        },
    );
    let layout = a.layout()?;
    let found = first_cell(&layout);
    world.report.add(
        "a name typed into the picker narrows its emoji",
        if layout.has("emoji-1f525")
            && layout
                .by_id("emoji-picker")
                .is_some_and(|picker| picker.has_class("searching"))
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "for \"fire\" the picker is titled \"{}\" and its first emoji is {found:?}",
            layout.text_in("emoji-title")
        ),
        None,
        &a.shot_or_none("emoji-search"),
    );
    a.key("Enter", &[])?;
    let closed = a
        .wait_state("the picker to close", SOON, |state| {
            !truthy(state.at("emoji_picker"))
        })
        .is_ok();
    let state = a.state()?;
    let taken = found.as_ref().map(|(_, emoji)| emoji.clone());
    world.report.check(
        "Enter in the search takes the first emoji found into the message and closes the picker",
        closed
            && taken.as_deref().is_some_and(|emoji| {
                !emoji.is_empty() && draft_of(a).is_ok_and(|draft| draft == emoji)
            }),
        format!(
            "the first emoji found was {taken:?}; the draft is {}; the picker is open: {}",
            state.at("draft"),
            truthy(state.at("emoji_picker"))
        ),
    );
    world.report.check(
        "an emoji that was picked is the first of the emoji used last",
        taken
            .as_deref()
            .is_some_and(|emoji| state.at("recent_emoji")[0] == emoji),
        format!("the emoji used last are {}", state.at("recent_emoji")),
    );
    keyboard_stays(world, a, "an emoji was picked")?;

    // Opened again it shows what was used last; a tab shows its page.
    let layout = open_picker(a)?;
    world.report.check(
        "the picker opens on the emoji used last once one was used",
        layout
            .by_id("emoji-tab-recent")
            .is_some_and(|tab| tab.has_class("on"))
            && taken
                .as_deref()
                .and_then(|emoji| first_cell(&layout).map(|(_, first)| first == emoji))
                == Some(true),
        format!(
            "the page is titled \"{}\" and begins with {:?}",
            layout.text_in("emoji-title"),
            first_cell(&layout)
        ),
    );
    let tab = press::press(
        a,
        "emoji-tab-food",
        "emoji-tab",
        &Area::Element {
            id: "emoji-picker".to_owned(),
            margin: 8.0,
        },
    )?;
    screen::discard(&tab.motion);
    world.report.check(
        "a tab of the picker shows its page",
        tab.after.at("emoji_picker.group") == "Food"
            && tab
                .layout
                .by_id("emoji-tab-food")
                .is_some_and(|tab| tab.has_class("on"))
            && tab.layout.text_in("emoji-title") == "Food and drink",
        format!(
            "the page is {}, titled \"{}\"",
            tab.after.at("emoji_picker.group"),
            tab.layout.text_in("emoji-title")
        ),
    );

    // A press on an emoji puts it where the caret is.
    let before = draft_of(a)?;
    if let Some((cell, emoji)) = first_cell(&tab.layout) {
        a.click(&cell)?;
        let closed = a
            .wait_state("the picker to close", SOON, |state| {
                !truthy(state.at("emoji_picker"))
            })
            .is_ok();
        let draft = draft_of(a)?;
        world.report.check(
            "a press on an emoji puts it into the message and closes the picker",
            closed && !emoji.is_empty() && draft == format!("{before}{emoji}"),
            format!("the draft was \"{before}\" and is \"{draft}\" after a press on {emoji}"),
        );
    } else {
        world.report.fail(
            "a press on an emoji puts it into the message and closes the picker",
            "the page of the tab shows no emoji",
        );
        calm(a);
    }

    // It closes with Escape, with a second press on its button and with
    // a press beside it, and nothing is picked.
    let draft = draft_of(a)?;
    open_picker(a)?;
    a.escape()?;
    let by_escape = !truthy(a.state()?.at("emoji_picker"));
    open_picker(a)?;
    a.click("composer-emoji")?;
    let by_button = !truthy(a.state()?.at("emoji_picker"));
    if !by_button {
        a.escape()?;
    }
    let layout = open_picker(a)?;
    let (x, y) = screen::beside(&layout);
    a.click_at(x, y)?;
    a.settle();
    let by_press = !truthy(a.state()?.at("emoji_picker"));
    world.report.check(
        "the picker closes with Escape, with a second press on its button and with a press beside it",
        by_escape && by_button && by_press && draft_of(a)? == draft,
        format!(
            "closed by Escape: {by_escape}; by a second press on the button: {by_button}; by a press beside \
             it: {by_press}; the draft is \"{}\"",
            draft_of(a)?
        ),
    );
    calm(a);

    // What was picked goes out as it is.
    if draft.is_empty() {
        return Ok(());
    }
    a.click("composer-input")?;
    a.key("End", &["ctrl"])?;
    a.type_text(" picked")?;
    a.key("Enter", &[])?;
    sent(world, a)?;
    let arrived = b
        .wait_layout("the message with the picked emoji", NETWORK, |layout| {
            message_with(layout, " picked").is_some_and(|id| {
                layout
                    .text_in(&format!("message-text-{id}"))
                    .contains(&draft)
            })
        })
        .is_ok();
    world.report.add(
        "a message with emoji from the picker arrives as it was written",
        if arrived {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("\"{draft} picked\" was sent"),
        None,
        &b.shot_or_none("picked-emoji-arrived"),
    );
    Ok(())
}

/// "Add reaction" of the menu of a message: any emoji of the picker is a
/// reaction, not only the two the menu names.
fn reaction_of_any_emoji(world: &World, a: &Client, b: &Client, message: &str) -> Res<()> {
    let step = "an emoji of the picker becomes a reaction and shows at the other side";
    menu_of(b, message)?;
    if !b.layout()?.has("message-menu-react") {
        world.report.fail(
            "the menu of a message offers \"Add reaction\"",
            b.layout()?.text_in("message-menu"),
        );
        calm(b);
        return Ok(());
    }
    b.click("message-menu-react")?;
    let opened = b.wait("the picker for a reaction", SOON, |state, layout| {
        state
            .at("emoji_picker.target")
            .to_string()
            .contains("Reaction")
            && layout.has("emoji-picker")
    });
    if opened.is_err() {
        world.report.add(
            step,
            Outcome::Fail,
            format!(
                "\"Add reaction\" did not open the picker for a reaction: the picker is {}",
                b.state()?.at("emoji_picker")
            ),
            None,
            &b.shot_or_none("reaction-picker"),
        );
        calm(b);
        return Ok(());
    }
    search_emoji(b, "rocket")?;
    let Some((_, emoji)) = first_cell(&b.layout()?).filter(|(_, emoji)| !emoji.is_empty()) else {
        world
            .report
            .fail(step, "a search for \"rocket\" found no emoji");
        calm(b);
        return Ok(());
    };
    b.key("Enter", &[])?;
    let chips = format!("message-{message}-reaction-");
    let shown = a
        .wait_layout("the reaction at the owner", NETWORK, |layout| {
            layout
                .with_prefix(&chips)
                .iter()
                .any(|chip| layout.text_of(chip).contains(&emoji))
        })
        .is_ok();
    world.report.add(
        step,
        if shown && !truthy(b.state()?.at("emoji_picker")) {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "{emoji} was taken with Enter from a search for \"rocket\"; the owner sees it under the message: \
             {shown}; the picker is open: {}",
            truthy(b.state()?.at("emoji_picker"))
        ),
        None,
        &a.shot_or_none("reaction-of-any-emoji"),
    );
    calm(b);
    Ok(())
}

/// How many messages are sent in a row to be refused: the server takes
/// five of a member in five seconds.
const BURST: usize = 8;

/// How long the server takes to let a member send again, and a little
/// more; and how often the refused messages are sent again at most.
const WRITE_AGAIN_AFTER: Duration = Duration::from_millis(5500);
const RETRY_ROUNDS: usize = 3;

/// A member who writes faster than the party lets them: the messages
/// that are not taken say so under them, with the reason and the wait,
/// and go with "Try again" once the wait is over.
///
/// The slow mode of a channel refuses a message the same way (the same
/// answer of the server, the same line, with "This channel is in slow
/// mode."), but nothing in the window sets it: only `partiesctl` does,
/// which a run does not have. So the refusal is brought about with the
/// party's own limit on how fast one member writes.
fn refused(world: &World, a: &Client) -> Res<()> {
    let step = "a message the party refuses says \"Not sent.\" and why";
    empty_composer(a)?;
    for index in 0..BURST {
        // Not `type_text` and `key`: they wait for the window to rest,
        // and the allowance of the server fills again meanwhile.
        a.call(
            "lurq_interact",
            json!({ "action": "type", "text": format!("burst {index}") }),
        )?;
        a.call(
            "lurq_interact",
            json!({ "action": "key", "key": "Enter", "modifiers": [] }),
        )?;
        // A message that is not taken is listed all the same, and the
        // composer is empty for the next one.
        if a.wait_state("the composer to empty", SHORTLY, |state| {
            state.at("draft") == ""
        })
        .is_err()
        {
            break;
        }
    }
    let Ok(layout) = a.wait_layout("a refused message", SOON, |layout| {
        !retry_links(layout).is_empty()
    }) else {
        world.report.skip(
            step,
            format!(
                "none of {BURST} messages sent in a row was refused: the run was slower than the limit of \
                 the server"
            ),
        );
        return Ok(());
    };
    a.settle();
    let layout = a.layout().unwrap_or(layout);
    let lines: Vec<String> = retry_links(&layout)
        .iter()
        .map(|link| failure_line(&layout, link))
        .collect();
    world.report.add(
        step,
        if lines
            .iter()
            .all(|line| says_why(line) && line.contains("write again"))
        {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "{} of {BURST} messages sent in a row were not taken; under them: {}",
            lines.len(),
            lines
                .iter()
                .map(|line| format!("\"{line}\""))
                .collect::<Vec<_>>()
                .join(" | ")
        ),
        None,
        &a.shot_or_none("refused-messages"),
    );

    // They go once the wait is over.
    for _ in 0..RETRY_ROUNDS {
        let links = retry_links(&a.layout()?);
        if links.is_empty() {
            break;
        }
        std::thread::sleep(WRITE_AGAIN_AFTER);
        for link in links {
            if a.click_if_there(&link)? {
                let _ = a.wait_layout("the message to go", SOON, |layout| !layout.has(&link));
            }
        }
    }
    let left = retry_links(&a.layout()?);
    world.report.add(
        "the refused messages go with \"Try again\" once the wait is over",
        if left.is_empty() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        if left.is_empty() {
            String::new()
        } else {
            format!("{} still say \"Not sent\"", left.len())
        },
        None,
        &a.shot_or_none("refused-messages-sent"),
    );
    empty_composer(a)
}

/// A mention taken from the list that "@" opens.
fn mention(world: &World, a: &Client, b: &Client) -> Res<()> {
    // The member looks at another channel, so that the mention is counted.
    let channels = b
        .state()?
        .at("text_channels")
        .as_array()
        .cloned()
        .unwrap_or_default();
    let here = a.state()?.at("selected_channel").as_u64();
    let elsewhere = channels
        .iter()
        .filter_map(|channel| channel["id"].as_u64())
        .find(|id| Some(*id) != here);
    if let Some(elsewhere) = elsewhere {
        b.click(&format!("channel-{elsewhere}"))?;
        b.wait_state("the other channel", SOON, |state| {
            state.at("selected_channel").as_u64() == Some(elsewhere)
        })?;
        keyboard_stays(world, b, "another channel was opened")?;
    }
    // Enter takes the name the list marks, and sends nothing.
    a.click("composer-input")?;
    a.type_text("@Gu")?;
    if a.wait_id("mention-list").is_ok() {
        a.key("Enter", &[])?;
        // The list fades out: it is in the window a moment longer.
        let closed = a.wait_gone("mention-list").is_ok();
        let draft = draft_of(a)?;
        world.report.check(
            "Enter takes the marked name of the list of members into the message, and sends nothing",
            closed && draft.len() > "@Gu".len() && draft.contains("Gu"),
            format!(
                "the draft is \"{draft}\"; the list is {}",
                if closed { "closed" } else { "still open" }
            ),
        );
    }
    empty_composer(a)?;
    a.type_text("@Gu")?;
    let list = a.wait_id("mention-list");
    world.report.add(
        "\"@\" and letters open the list of members to mention",
        if list.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        list.as_ref()
            .map(|layout| layout.text_in("mention-list"))
            .unwrap_or_default(),
        None,
        &a.shot_or_none("mention-list"),
    );
    if list.is_err() {
        a.key("a", &["ctrl"])?;
        a.key("Backspace", &[])?;
        return Ok(());
    }
    a.click("mention-row-0")?;
    let picked = draft_of(a)?;
    a.type_text(" look at this")?;
    let typed = draft_of(a)?.contains("look at this");
    world.report.check(
        "the composer has the keyboard after a name was picked from the list",
        typed,
        format!(
            "after the pick the draft was \"{picked}\"; {}",
            if typed {
                "what was typed next went into it"
            } else {
                "what was typed next went nowhere until the field was pressed"
            }
        ),
    );
    if !typed {
        a.click("composer-input")?;
        a.key("End", &["ctrl"])?;
        a.type_text(" look at this")?;
    }
    a.key("Enter", &[])?;
    sent(world, a)?;
    a.wait_layout("the message with the mention", NETWORK, |layout| {
        message_with(layout, "look at this").is_some()
    })?;
    if elsewhere.is_none() {
        world.report.skip(
            "a mention is counted on the channel of who was mentioned, and read when it is opened",
            "the party has one text channel: the scenario party-view makes the second",
        );
    }
    if let (Some(here), Some(_)) = (here, elsewhere) {
        let counted = b
            .wait_state("the mention to be counted", NETWORK, |state| {
                state
                    .at("text_channels")
                    .as_array()
                    .is_some_and(|channels| {
                        channels.iter().any(|channel| {
                            channel["id"].as_u64() == Some(here)
                                && channel["mentions"].as_u64() > Some(0)
                        })
                    })
            })
            .is_ok();
        world.report.add(
            "a mention is counted on the channel of who was mentioned",
            if counted {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "the channels of the member: {}",
                b.state()?.at("text_channels")
            ),
            None,
            &b.shot_or_none("mention-counted"),
        );
        b.click(&format!("channel-{here}"))?;
        let read = b
            .wait_state("the mention to be read", NETWORK, |state| {
                state
                    .at("text_channels")
                    .as_array()
                    .is_some_and(|channels| {
                        channels
                            .iter()
                            .all(|channel| channel["mentions"].as_u64() == Some(0))
                    })
            })
            .is_ok();
        world
            .report
            .check("opening the channel reads the mention", read, "");
    }
    Ok(())
}

pub fn attachments(world: &mut World) -> Res<()> {
    let (a, b) = both(world)?;
    let bytes: Vec<u8> = (0..40_000_u32)
        .map(|index| (index * 31 % 251) as u8)
        .collect();
    let file = world.scratch_file("notes \u{444}\u{430}\u{439}\u{43b}.bin", &bytes)?;
    let image = world.scratch_file("picture.png", &png::picture(96))?;

    // Without a chosen file nothing is attached.
    let asked = press::press(&a, "composer-attach", "composer-attach", &Area::Window)?;
    world.report.check(
        "the attach button asks for files",
        asked.system_changed,
        asked.effect(),
    );
    screen::discard(&asked.motion);

    a.answer_dialog("open_attachments", &[&file, &image])?;
    a.click("composer-attach")?;
    let staged = a.wait_state("the chosen files in the composer", SOON, |state| {
        state
            .at("chat.uploads")
            .as_array()
            .is_some_and(|uploads| uploads.len() == 2)
    });
    world.report.add(
        "chosen files wait in the composer",
        if staged.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("the uploads are {}", a.state()?.at("chat.uploads")),
        None,
        &a.shot_or_none("composer-with-files"),
    );
    if staged.is_err() {
        return Ok(());
    }
    a.click("composer-input")?;
    a.type_text("Two files for you")?;
    a.key("Enter", &[])?;
    sent(world, &a)?;
    let arrived = b.wait_layout("the message with the files", NETWORK, |layout| {
        message_with(layout, "Two files for you").is_some()
            && layout.with_prefix("attachment-").len() >= 2
    });
    let mut files = b.shot_or_none("files-arrived");
    let seen = if arrived.is_ok() {
        String::new()
    } else {
        // What the sender's side says about it.
        files.extend(a.shot_or_none("files-not-sent"));
        let state = a.state()?;
        format!(
            "it did not come; at the sender the draft is {}, the uploads are {}, the notices are {}, \
             and the message is {} in their own chat",
            state.at("draft"),
            state.at("chat.uploads"),
            state.at("toasts"),
            if message_with(&a.layout()?, "Two files for you").is_some() {
                "shown"
            } else {
                "not shown"
            }
        )
    };
    world.report.add(
        "a message with two files arrives",
        if arrived.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        seen,
        None,
        &files,
    );
    let Ok(layout) = arrived else {
        return Ok(());
    };
    let seen: Vec<screen::Seen> = audit::audit(&layout, &audit::Options::default())
        .into_iter()
        .map(|finding| (finding, Vec::new(), None))
        .collect();
    screen::report_findings(world, "layout of a chat with files", &seen, &[]);

    // Download the first file and compare it.
    let download = layout
        .with_prefix("attachment-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .find(|id| id.ends_with("-download"));
    let Some(download) = download else {
        world.report.fail(
            "a file offers to be downloaded",
            "no attachment has a download button",
        );
        return Ok(());
    };
    let target = world.work.join("files").join("downloaded.bin");
    b.answer_dialog("save_download", &[&target])?;
    b.click(&download)?;
    let deadline = std::time::Instant::now() + NETWORK;
    let mut got = Vec::new();
    while std::time::Instant::now() < deadline {
        got = std::fs::read(&target).unwrap_or_default();
        if got.len() == bytes.len() || got.len() == png::picture(96).len() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    world.report.check(
        "a downloaded file has the bytes that were attached",
        got == bytes || got == png::picture(96),
        format!(
            "{} bytes were written, {} were attached",
            got.len(),
            bytes.len()
        ),
    );
    Ok(())
}

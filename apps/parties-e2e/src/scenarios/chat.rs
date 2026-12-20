//! Text chat between two members, and files.

use std::sync::Arc;
use std::time::Duration;

use crate::audit;
use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::known;
use crate::png;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::world::{NAME_B, World};

use super::{calm, members, message_with, open_chat, say, sent};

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
    a.click("composer-input")?;
    a.key("a", &["ctrl"])?;
    a.key("Backspace", &[])?;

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
    screen::expect_animated(
        world,
        "the message menu comes in animated",
        &opened,
        Some(known::OTHER_MOTION),
    );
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
            state.at("chat.items").to_string().contains("ThumbsUp")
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
    screen::expect_animated(
        world,
        "the list of pins comes in animated",
        &drawer.motion,
        Some(known::OTHER_MOTION),
    );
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
    if b.wait_id("prompt-accept").is_ok() {
        b.click("prompt-accept")?;
    }
    let gone = a
        .wait_layout("the deleted message to go", NETWORK, |layout| {
            !layout.has(&format!("message-text-{doomed}"))
        })
        .is_ok();
    world
        .report
        .check("a deleted message goes at the other side too", gone, "");
    Ok(())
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
    }
    a.click("composer-input")?;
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
    a.type_text(" look at this")?;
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

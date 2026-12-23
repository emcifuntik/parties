//! Home, joining a party, the party view, a second member, leaving.

use parties_identity::JoinLink;

use crate::audit;
use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::world::{NAME_A, NAME_B, World};

use super::{
    calm, finish_join, identity, in_party_view, make_code, open_chat, open_party, owner, party_of,
};

fn go_home(client: &Client) -> Res<()> {
    calm(client);
    if client.state()?.at("switcher.view") != "Home" {
        client.click("switch-home")?;
    }
    client.wait_id("home-title")?;
    Ok(())
}

/// How many members the party has, as the members panel groups them.
fn member_count(state: &crate::client::State) -> u64 {
    state
        .at("members.groups")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|group| group["count"].as_u64())
        .sum()
}

pub fn home(world: &mut World) -> Res<()> {
    let a = identity(world, "a", NAME_A)?;
    screen::audit(
        world,
        &a,
        &Screen {
            name: "Home",
            root: Some("home"),
            ..Screen::default()
        },
        &go_home,
    )?;

    go_home(&a)?;
    let pressed = press::press(&a, "switch-add", "title-bar-add", &Area::Window)?;
    let opened = truthy(pressed.after.at("join"));
    world.report.check_known(
        "the + of the title bar opens the join dialog",
        opened,
        pressed.effect(),
        None,
        std::slice::from_ref(&pressed.motion.sheet),
    );
    calm(&a);

    let copied = press::press(
        &a,
        "home-copy-fingerprint",
        "home-copy-fingerprint",
        &Area::Window,
    )?;
    let bare = |text: &str| -> String {
        text.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|character| character.to_ascii_uppercase())
            .collect()
    };
    let shown = bare(&copied.layout.text_in("home-fingerprint"));
    let clipboard = bare(
        copied.after.system["clipboard"]
            .as_str()
            .unwrap_or_default(),
    );
    world.report.check(
        "the fingerprint of Home can be copied",
        !clipboard.is_empty() && (clipboard.contains(&shown) || shown.contains(&clipboard)),
        format!(
            "the clipboard holds {} characters of a key, Home shows {}",
            clipboard.len(),
            shown.len()
        ),
    );
    screen::discard(&copied.motion);

    // The views of the title bar change animated.
    let to_settings = press::press(&a, "switch-settings", "home-to-settings", &Area::Window)?;
    world.report.check(
        "the title bar leads to Settings",
        to_settings.after.at("switcher.view") == "Settings",
        to_settings.effect(),
    );
    screen::expect_animated(
        world,
        "the change from Home to Settings is animated",
        &to_settings.motion,
    );
    let back = press::press(&a, "switch-home", "settings-to-home", &Area::Window)?;
    world.report.check(
        "the title bar leads back to Home",
        back.after.at("switcher.view") == "Home",
        back.effect(),
    );
    screen::discard(&back.motion);
    Ok(())
}

pub fn join_owner(world: &mut World) -> Res<()> {
    let code = world.server()?.first_code.clone();
    let port = world.server()?.port;
    let a = identity(world, "a", NAME_A)?;
    if party_of(&a.state()?).is_some() {
        world.report.skip(
            "join as the owner",
            "client a is in the party already in this run",
        );
        return Ok(());
    }
    go_home(&a)?;
    let opened = press::press(&a, "home-join", "open-join-dialog", &Area::Window)?;
    world.report.check(
        "\"Join a party\" opens the join dialog",
        truthy(opened.after.at("join")),
        opened.effect(),
    );
    screen::expect_animated(world, "the join dialog comes in animated", &opened.motion);
    screen::audit_overlay(world, &a, "the join dialog")?;

    // A press beside the dialog closes it.
    let (x, y) = screen::beside(&a.layout()?);
    a.click_at(x, y)?;
    a.settle();
    let closed = !truthy(a.state()?.at("join"));
    world.report.check(
        "a press beside the join dialog closes it",
        closed,
        if closed {
            ""
        } else {
            "the dialog is still open"
        },
    );
    if closed {
        a.click("home-join")?;
    }
    a.wait_id("join-code-input")?;

    // What is no code is not accepted.
    a.click("join-code-input")?;
    a.type_text("not a join code")?;
    a.click("join-continue")?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    let state = a.state()?;
    world.report.check(
        "a text that is no join code is not accepted",
        truthy(state.at("join")) && party_of(&state).is_none(),
        format!("the dialog says: {}", a.layout()?.text_in("join-hint")),
    );
    a.click("join-code-input")?;
    a.key("a", &["ctrl"])?;
    a.key("Backspace", &[])?;
    a.paste(&code)?;
    let layout = a.wait_layout("the dialog to read the code", SOON, |layout| {
        layout
            .by_id("join-continue")
            .is_some_and(|button| !button.has_class("inert"))
    })?;
    let said = layout.text_in("join-dialog");
    world.report.check(
        "a pasted join code names the server it leads to",
        said.contains("127.0.0.1") && said.contains(&port.to_string()),
        "the dialog names the address of the code",
    );
    finish_join(&a)?;
    let state = a.state()?;
    world.report.check(
        "the first join code leads into the party",
        in_party_view(&state) && party_of(&state).is_some(),
        format!("the title bar lists {}", state.at("switcher.parties")),
    );
    a.click("party-menu")?;
    let layout = a.wait_id("party-menu-list")?;
    world.report.check(
        "who joins with the first join code is the owner",
        layout.has("party-menu-settings") && layout.has("party-menu-code"),
        format!(
            "the party menu offers: {}",
            layout.text_in("party-menu-list")
        ),
    );
    a.escape()?;
    Ok(())
}

/// Makes a channel through the dialog of the "+" beside a list: with a
/// press on the button of the dialog, or with Enter, which presses the
/// button a dialog goes on with.
fn make_channel(a: &Client, button: &str, name: &str, with_enter: bool) -> Res<()> {
    a.click(button)?;
    a.wait_id("prompt-name-input")?;
    a.click("prompt-name-input")?;
    a.type_text(name)?;
    if with_enter {
        a.key("Enter", &[])?;
    } else {
        a.click("prompt-accept")?;
    }
    a.wait_gone("prompt-name-input")?;
    Ok(())
}

/// How wide a letter of the first text in `id` is drawn, in pixels.
fn letter_width(layout: &crate::tree::Layout, id: &str) -> Option<f32> {
    let row = layout.by_id(id)?;
    let text = layout.descendants(row).find(|node| {
        node.text
            .as_deref()
            .is_some_and(|text| text.chars().count() >= 4)
    })?;
    Some(text.rect.w / text.text.as_deref()?.chars().count() as f32)
}

pub fn party_view(world: &mut World) -> Res<()> {
    let a = owner(world)?;
    open_chat(&a)?;

    // A channel with a name in Cyrillic.
    let before: Vec<u64> = channel_ids(&a)?;
    if before.len() < 2 {
        make_channel(&a, "add-channel", "Новости и планы", false)?;
    }
    let state = a.wait_state("the new channel in the list", NETWORK, |state| {
        state
            .at("text_channels")
            .as_array()
            .is_some_and(|list| list.len() >= 2)
    })?;
    let channels = state
        .at("text_channels")
        .as_array()
        .cloned()
        .unwrap_or_default();
    let cyrillic = channels.iter().find(|channel| {
        channel["name"]
            .as_str()
            .is_some_and(|name| !name.is_ascii())
    });
    let latin = channels
        .iter()
        .find(|channel| channel["name"].as_str().is_some_and(str::is_ascii));
    world.report.check(
        "a text channel with a name in Cyrillic can be made",
        cyrillic.is_some(),
        format!("the channels are {}", state.at("text_channels")),
    );
    if let (Some(cyrillic), Some(latin)) = (cyrillic, latin) {
        let layout = a.layout()?;
        let wide = letter_width(&layout, &format!("channel-{}", cyrillic["id"]));
        let narrow = letter_width(&layout, &format!("channel-{}", latin["id"]));
        if let (Some(wide), Some(narrow)) = (wide, narrow) {
            let shot = layout
                .by_id("channel-list")
                .and_then(|list| a.shot_of("channel-names", list.rect, 0.0).ok());
            world.report.check_known(
                "a channel name in Cyrillic is set as tightly as one in Latin letters",
                wide / narrow < 1.45,
                format!(
                    "a Cyrillic letter takes {wide:.1} pixels, a Latin one {narrow:.1}: {:.2} times as much",
                    wide / narrow
                ),
                None,
                &shot.into_iter().collect::<Vec<_>>(),
            );
        }
    }
    // A second voice room.
    if a.state()?
        .at("voice_rooms")
        .as_array()
        .is_some_and(|rooms| rooms.len() < 2)
    {
        // With Enter: the dialog goes on with its default button.
        let closed = make_channel(&a, "add-room", "Комната отдыха", true);
        if closed.is_err() {
            calm(&a);
        }
        let made = a
            .wait_state("the new room in the list", NETWORK, |state| {
                state
                    .at("voice_rooms")
                    .as_array()
                    .is_some_and(|rooms| rooms.len() >= 2)
            })
            .is_ok();
        world.report.add(
            "Enter in the dialog of a new room presses its default button, and the room is made",
            if closed.is_ok() && made {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            match &closed {
                Ok(()) => format!("the room is in the list: {made}"),
                Err(fault) => format!("the dialog stayed open after Enter: {fault}"),
            },
            None,
            &a.shot_or_none("room-made-with-enter"),
        );
        if !made {
            make_channel(&a, "add-room", "Комната отдыха", false)?;
            let made = a
                .wait_state("the new room in the list", NETWORK, |state| {
                    state
                        .at("voice_rooms")
                        .as_array()
                        .is_some_and(|rooms| rooms.len() >= 2)
                })
                .is_ok();
            world.report.check("a voice room can be made", made, "");
        }
    }
    join_code_keys(world, &a)?;

    open_chat(&a)?;
    screen::audit_layouts(
        world,
        &a,
        &Screen {
            name: "party view",
            ..Screen::default()
        },
    )?;
    for (name, root, skip, inert) in [
        (
            "party view, left panel",
            "left-panel",
            // The voice scenario joins rooms and presses the buttons of a
            // room; outside a room the last two have nothing to act on.
            &["room-*", "mic-button", "sound-button"][..],
            &["leave-button", "stream-button"][..],
        ),
        (
            "party view, chat",
            "chat-panel",
            // The members button is pressed below; "Send" has nothing to
            // send here.
            &["chat-members", "composer-send"][..],
            &[][..],
        ),
        ("party view, members", "members-panel", &[][..], &[][..]),
    ] {
        open_chat(&a)?;
        screen::audit_controls(
            world,
            &a,
            &Screen {
                name,
                root: Some(root),
                skip,
                inert,
                ..Screen::default()
            },
            &open_chat,
        )?;
    }

    // What stands at the right edge of the header stays there in the
    // smallest window, where the topic gives way.
    open_chat(&a)?;
    screen::right_edge_holds(
        world,
        &a,
        "the buttons of the chat header",
        &[("chat-members", "chat-header")],
    )?;

    // The members panel hides and shows, animated.
    open_chat(&a)?;
    let hide = press::press(&a, "chat-members", "members-panel-hide", &Area::Window)?;
    world.report.check(
        "the members button hides the members panel",
        hide.before.at("members_panel_open") == true
            && hide.after.at("members_panel_open") == false,
        hide.effect(),
    );
    screen::expect_animated(world, "the members panel hides animated", &hide.motion);
    let findings = audit::audit(&hide.layout, &audit::Options::default());
    let shot = a.shot_or_none("party-view-without-members");
    let seen: Vec<screen::Seen> = findings
        .into_iter()
        .map(|finding| (finding, Vec::new(), shot.first().cloned()))
        .collect();
    screen::report_findings(
        world,
        "layout of the party view without the members panel",
        &seen,
        &shot,
    );
    let show = press::press(&a, "chat-members", "members-panel-show", &Area::Window)?;
    world.report.check(
        "the members button shows the members panel again",
        show.after.at("members_panel_open") == true,
        show.effect(),
    );
    screen::expect_animated(world, "the members panel shows animated", &show.motion);
    Ok(())
}

/// The dialog of a new join code and the two keys: Enter makes the code
/// (the button the dialog goes on with); once the code shows, which is
/// shown once, neither Enter nor Escape takes the dialog away: only its
/// own button does.
fn join_code_keys(world: &World, a: &Client) -> Res<()> {
    open_chat(a)?;
    a.click("party-menu")?;
    a.wait_id("party-menu-code")?;
    a.click("party-menu-code")?;
    a.wait_id("prompt-title")?;
    if a.layout()?.has("prompt-copy-code") {
        // The dialog came with a code already: nothing for Enter to make.
        a.click("prompt-close")?;
        a.wait_gone("prompt-title")?;
        world.report.skip(
            "Enter in the dialog of a new join code makes the code",
            "the dialog opened with a code already made",
        );
        return Ok(());
    }
    a.key("Enter", &[])?;
    let made = a
        .wait_layout("the new join code", NETWORK, |layout| {
            layout.has("prompt-copy-code")
        })
        .is_ok();
    world.report.add(
        "Enter in the dialog of a new join code makes the code",
        if made { Outcome::Pass } else { Outcome::Fail },
        a.layout()?.text_in("prompt-title"),
        None,
        &a.shot_or_none("join-code-made-with-enter"),
    );
    if made {
        a.key("Enter", &[])?;
        a.escape()?;
        std::thread::sleep(std::time::Duration::from_millis(400));
        let kept = truthy(a.state()?.at("prompt")) && a.layout()?.has("prompt-copy-code");
        world.report.check(
            "a join code that is shown once is not taken away by Enter or Escape",
            kept,
            if kept {
                ""
            } else {
                "the dialog closed, and the code with it"
            },
        );
    }
    if a.layout()?.has("prompt-close") {
        a.click("prompt-close")?;
    } else {
        calm(a);
    }
    a.wait_gone("prompt-title")?;
    Ok(())
}

fn channel_ids(client: &Client) -> Res<Vec<u64>> {
    Ok(client
        .state()?
        .at("text_channels")
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|channel| channel["id"].as_u64())
        .collect())
}

pub fn second_member(world: &mut World) -> Res<()> {
    let a = owner(world)?;
    let b = identity(world, "b", NAME_B)?;
    if party_of(&b.state()?).is_some() {
        world.report.skip(
            "a second member joins",
            "client b is in the party already in this run",
        );
        return Ok(());
    }
    let code = make_code(&a)?;
    world.report.pass(
        "the owner makes a join code from the party's menu",
        format!("a code of {} characters went to the clipboard", code.len()),
    );
    // The same code as a link, the way a web page or a chat hands it on.
    let link = JoinLink::read(&code).map(|link| link.to_uri().to_string());
    let mut joined = false;
    match link {
        Ok(link) => {
            go_home(&b)?;
            // What the system does with a link while the client runs: a
            // second start, which hands the link to the first and ends.
            let handed = world.open_link("b", &link);
            let opened = b
                .wait_state("the join dialog with the link", SOON, |state| {
                    truthy(state.at("join"))
                })
                .is_ok();
            world.report.check(
                "a join link opened while the client runs opens its join dialog",
                handed.is_ok() && opened,
                match &handed {
                    Ok(()) if opened => "the second start ended and the dialog is open".to_owned(),
                    Ok(()) => "the second start ended, and no dialog opened".to_owned(),
                    Err(fault) => format!("the second start: {fault}"),
                },
            );
            if opened {
                let shot = b.shot_or_none("join-dialog-from-link");
                world.report.add(
                    "the join dialog shows where the link leads",
                    if b.layout()?.text_in("join-dialog").contains("127.0.0.1") {
                        Outcome::Pass
                    } else {
                        Outcome::Fail
                    },
                    "",
                    None,
                    &shot,
                );
                finish_join(&b)?;
                joined = true;
            }
        }
        Err(error) => world.report.fail(
            "the copied join code reads as a join link",
            format!("the text on the clipboard is no join code: {error}"),
        ),
    }
    if !joined {
        super::join_with(&b, &code)?;
    }
    world.report.pass("the second member is in the party", "");
    open_party(&a)?;
    let state = a.wait_state("the owner to see two members", NETWORK, |state| {
        member_count(state) == 2
    });
    world.report.check(
        "the owner sees the new member in the members panel",
        state.is_ok(),
        format!("{} members are listed", member_count(&a.state()?)),
    );
    open_chat(&a)?;
    let told = a
        .wait_layout("the line that says who joined", SOON, |layout| {
            layout.text_in("messages").contains(NAME_B)
        })
        .is_ok();
    world.report.check("the chat says who joined", told, "");
    open_party(&b)?;
    b.click("party-menu")?;
    let layout = b.wait_id("party-menu-list")?;
    world.report.check(
        "the party menu of a member offers to leave the party",
        layout.has("party-menu-leave"),
        format!(
            "the party menu offers: {}",
            layout.text_in("party-menu-list")
        ),
    );
    b.escape()?;
    Ok(())
}

pub fn leave_party(world: &mut World) -> Res<()> {
    let (a, b) = super::members(world)?;
    open_party(&b)?;
    b.click("party-menu")?;
    let layout = b.wait_id("party-menu-list")?;
    if !layout.has("party-menu-leave") {
        world.report.add(
            "the party menu of a member offers to leave",
            Outcome::Fail,
            format!("the menu offers: {}", layout.text_in("party-menu-list")),
            None,
            &b.shot_or_none("party-menu-of-a-member"),
        );
        b.escape()?;
        return Ok(());
    }
    let asked = press::press(&b, "party-menu-leave", "ask-leave-party", &Area::Window)?;
    world.report.check(
        "leaving a party asks first",
        truthy(asked.after.at("prompt")),
        asked.effect(),
    );
    screen::expect_animated(world, "the question comes in animated", &asked.motion);
    b.click("prompt-accept")?;
    let left = b.wait_state(
        "the party to be gone from the title bar",
        NETWORK,
        |state| party_of(state).is_none(),
    );
    world.report.check(
        "after leaving, the party is gone from the member's window",
        left.is_ok(),
        format!("the title bar lists {}", b.state()?.at("switcher.parties")),
    );
    open_party(&a)?;
    let seen = a.wait_state("the owner to see one member", NETWORK, |state| {
        member_count(state) == 1
    });
    world.report.check(
        "the party forgets who left",
        seen.is_ok(),
        format!("{} members are listed", member_count(&a.state()?)),
    );
    Ok(())
}

//! A voice room from two clients.

use std::time::Duration;

use crate::client::{Area, Client, LONGEST_MOTION, NETWORK, Res, State};
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::tree::{Layout, Rect};
use crate::world::World;

use super::{calm, members, open_chat, open_party};

/// The user id of the client's own member.
pub fn user_of(client: &Client) -> Res<u64> {
    client
        .state()?
        .at("me.user")
        .as_u64()
        .ok_or_else(|| format!("[{}] has no user id", client.name).into())
}

/// The members of the first voice room, as the state lists them.
fn room_members(state: &State) -> Vec<serde_json::Value> {
    state.at("voice_rooms")[0]["members"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// What the state says a member of the room does: "Listening", "Muted".
fn activity_of(state: &State, user: u64) -> String {
    room_members(state)
        .iter()
        .find(|member| member["user"].as_u64() == Some(user))
        .map(|member| member["activity"].to_string())
        .unwrap_or_default()
}

/// Puts the client into the first voice room of the party, unless it is
/// in a room already, and answers with the room's id.
///
/// # Errors
///
/// When the room is not joined.
pub fn join_room(client: &Client) -> Res<u64> {
    open_party(client)?;
    let state = client.state()?;
    let room = state.at("voice_rooms")[0]["id"]
        .as_u64()
        .ok_or_else(|| format!("[{}] the party has no voice room", client.name))?;
    if !truthy(state.at("me.room")) {
        client.click(&format!("room-{room}"))?;
        client.wait_state("to be in the voice room", NETWORK, |state| {
            truthy(state.at("me.room"))
        })?;
    }
    if client.state()?.at("center") != "Room" {
        client.click(&format!("room-{room}"))?;
    }
    client.wait_id("room-header")?;
    Ok(room)
}

/// Leaves the voice room when the client is in one.
///
/// # Errors
///
/// When the room is not left.
pub fn leave_room(client: &Client) -> Res<()> {
    calm(client);
    if truthy(client.state()?.at("me.room")) {
        client.click("leave-button")?;
        client.wait_state("to be out of the voice room", NETWORK, |state| {
            !truthy(state.at("me.room"))
        })?;
    }
    Ok(())
}

/// Presses a button of the voice block and checks what it sets and what
/// the other member is told.
fn toggle(
    world: &World,
    actor: &Client,
    watcher: &Client,
    button: &str,
    field: &str,
    told: &str,
    what: &str,
) -> Res<()> {
    let user = user_of(actor)?;
    let before = activity_of(&watcher.state()?, user);
    let pressed = press::press(
        actor,
        button,
        &format!("voice-{button}-{what}"),
        &Area::Window,
    )?;
    let set = pressed.after.at(field) == true;
    world.report.check(
        &format!("\"{what}\" sets it for the one who pressed"),
        set,
        pressed.effect(),
    );
    screen::discard(&pressed.motion);
    let seen = watcher.wait_state(
        &format!("the other member to be told: {told}"),
        NETWORK,
        |state| activity_of(state, user).contains(told),
    );
    world.report.add(
        &format!("\"{what}\" is shown to the other member"),
        if seen.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "the other member saw {before} before and sees {} now",
            activity_of(&watcher.state()?, user)
        ),
        None,
        &watcher.shot_or_none(&format!("other-sees-{what}")),
    );
    // And back.
    actor.click(button)?;
    let back = actor.wait_state(&format!("{what} to be off again"), NETWORK, |state| {
        state.at(field) == false
    });
    world
        .report
        .check(&format!("\"{what}\" can be taken back"), back.is_ok(), "");
    watcher
        .wait_state("the other member to be told it is over", NETWORK, |state| {
            !activity_of(state, user).contains(told)
        })
        .map(|_| ())
        .or_else(|fault| {
            world.report.fail(
                &format!("the end of \"{what}\" is shown to the other member"),
                fault.to_string(),
            );
            Ok(())
        })
}

/// Whether the field that renames oneself shows.
fn renaming(client: &Client) -> Res<bool> {
    Ok(client.layout()?.has("rename-self-input"))
}

/// A double click on one's own name renames oneself: in the list of the
/// room at the left, and on the stage (`#stage-own-name`), which says so
/// in words. Either way the field opens in the list of the room.
fn rename(world: &World, a: &Client) -> Res<()> {
    for (id, place) in [
        ("own-room-row".to_owned(), "in the list of the room"),
        (
            "stage-own-name".to_owned(),
            "on the stage, which says \"Double-click your name to rename\"",
        ),
    ] {
        if !a.layout()?.has(&id) {
            world.report.fail(
                &format!("one's own name is {place}"),
                format!("there is no #{id}"),
            );
            continue;
        }
        // On the letters of the name itself, as the hint says.
        a.reach(&id)?;
        let layout = a.layout()?;
        let Some(row) = layout.by_id(&id) else {
            continue;
        };
        let name = layout
            .descendants(row)
            .find(|node| {
                node.text
                    .as_deref()
                    .is_some_and(|text| text != "you" && !text.contains("Double-click"))
            })
            .unwrap_or(row);
        let (x, y) = layout.visible_part(name).center();
        a.double_click_at(x, y)?;
        let field_came = |client: &Client| {
            client
                .wait_layout(
                    "the field that renames",
                    Duration::from_millis(1500),
                    |layout| layout.has("rename-self-input"),
                )
                .is_ok()
        };
        let mut started = field_came(a);
        if !started {
            // Once more as two presses, one right after the other.
            a.click_at(x, y)?;
            a.click_at(x, y)?;
            started = field_came(a);
        }
        world.report.add(
            &format!("a double click on one's own name {place} starts a rename"),
            if started {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            if started {
                ""
            } else {
                "no field to type a name into came"
            },
            None,
            &a.shot_or_none("rename-self"),
        );
        if !started {
            continue;
        }
        // Escape leaves the name as it was.
        a.type_text(" Q")?;
        a.escape()?;
        // The field may leave with a movement: it is waited for.
        let ended = a.wait_gone("rename-self-input").is_ok();
        world.report.check(
            &format!("Escape ends the rename {place} and keeps the name"),
            ended && !a.layout()?.text_in("left-panel").contains(" Q"),
            a.layout()?.text_in("own-room-row"),
        );
        if renaming(a)? {
            a.click_if_there("rename-self-input")?;
            a.key("a", &["ctrl"])?;
            a.key("Backspace", &[])?;
            a.key("Enter", &[])?;
        }
    }
    Ok(())
}

/// The right button on a row of the members panel opens the card of the
/// member, as it does from the row under a room.
fn card_from_the_members_panel(world: &World, a: &Client, user: u64) -> Res<()> {
    open_chat(a)?;
    let row = a.reach(&format!("member-{user}"))?;
    let (x, y) = row.rect.center();
    a.right_click_at(x, y)?;
    let opened = a.wait_id("profile-card").is_ok();
    world.report.add(
        "the right button on a member in the members panel opens their card",
        if opened { Outcome::Pass } else { Outcome::Fail },
        "",
        None,
        &a.shot_or_none("profile-card-from-the-members-panel"),
    );
    if opened {
        a.escape()?;
        a.wait_gone("profile-card")?;
    }
    Ok(())
}

pub fn voice(world: &mut World) -> Res<()> {
    let (a, b) = members(world)?;
    leave_room(&a)?;
    leave_room(&b)?;
    open_party(&a)?;
    let room = a.state()?.at("voice_rooms")[0]["id"]
        .as_u64()
        .ok_or("the party has no voice room")?;

    let joined = press::press(
        &a,
        &format!("room-{room}"),
        "join-voice-room",
        &Area::Window,
    )?;
    let in_room = a.wait_state("the owner to be in the room", NETWORK, |state| {
        truthy(state.at("me.room"))
    });
    world.report.check(
        "a press on a voice room joins it",
        in_room.is_ok(),
        joined.effect(),
    );
    screen::expect_animated(
        world,
        "the change from the chat to the room is animated",
        &joined.motion,
    );
    join_room(&b)?;
    let a_user = user_of(&a)?;
    let b_user = user_of(&b)?;
    for (client, other) in [(&a, b_user), (&b, a_user)] {
        let seen = client.wait("the other member in the room", NETWORK, |state, layout| {
            room_members(state).len() == 2 && layout.has(&format!("stage-person-{other}"))
        });
        world.report.add(
            &format!("client {} sees the other member in the room", client.name),
            if seen.is_ok() {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "the room lists {} members",
                room_members(&client.state()?).len()
            ),
            None,
            &client.shot_or_none("room-of-two"),
        );
    }

    join_room(&a)?;
    screen::audit_layouts(
        world,
        &a,
        &Screen {
            name: "voice room",
            ..Screen::default()
        },
    )?;

    toggle(world, &a, &b, "mic-button", "me.muted", "Muted", "mute")?;
    toggle(
        world,
        &a,
        &b,
        "sound-button",
        "me.deafened",
        "Deafened",
        "deafen",
    )?;

    // The controls of the room's header, and the own line of the block.
    let in_the_room = |client: &Client| -> Res<()> { join_room(client).map(|_| ()) };
    for (name, root, skip) in [
        ("voice room, header", "room-header", &[][..]),
        (
            "voice room, voice block",
            "voice-block",
            // Pressed above and below.
            &[
                "mic-button",
                "sound-button",
                "leave-button",
                "stream-button",
            ][..],
        ),
    ] {
        join_room(&a)?;
        screen::audit_controls(
            world,
            &a,
            &Screen {
                name,
                root: Some(root),
                skip,
                ..Screen::default()
            },
            &in_the_room,
        )?;
    }

    // The card of the other member: a volume of one's own for them. The left
    // button opens it from the row under the room, not in the members panel.
    join_room(&a)?;
    let ends = format!("-member-{b_user}");
    let member = a
        .layout()?
        .with_prefix("room-")
        .into_iter()
        .filter_map(|node| node.id.clone())
        .find(|id| id.ends_with(&ends))
        .ok_or("the other member has no row under the room")?;
    let card = press::press(&a, &member, "profile-card-opens", &Area::Window)?;
    if truthy(card.after.at("profile_card")) {
        world.report.pass(
            "a press on a member under the room opens their card",
            card.effect(),
        );
        screen::expect_animated(world, "the member's card comes in animated", &card.motion);
        let shot = a.shot_or_none("profile-card");
        let seen: Vec<screen::Seen> = screen::overlay_findings(&card.layout, &Screen::default())
            .into_iter()
            .map(|finding| (finding, Vec::new(), shot.first().cloned()))
            .collect();
        screen::report_findings(world, "layout of the member's card", &seen, &shot);
        if card.layout.has("profile-card-mute") {
            let muted = press::press(&a, "profile-card-mute", "profile-card-mute", &Area::Window)?;
            world.report.check(
                "the card mutes the member for oneself",
                muted.did_something(),
                muted.effect(),
            );
            screen::discard(&muted.motion);
            a.click("profile-card-mute")?;
        }
        a.escape()?;
        world.report.check(
            "Escape closes the member's card",
            !truthy(a.state()?.at("profile_card")),
            "",
        );
    } else {
        world.report.add(
            "a press on a member under the room opens their card",
            Outcome::Fail,
            card.effect(),
            None,
            std::slice::from_ref(&card.motion.sheet),
        );
    }

    card_from_the_members_panel(world, &a, b_user)?;
    join_room(&a)?;
    rename(world, &a)?;

    // What stands at the right edge of the header of a room stays there.
    join_room(&a)?;
    screen::right_edge_holds(
        world,
        &a,
        "the buttons of the header of a room",
        &[("room-members", "room-header")],
    )?;

    // Leaving. The window of the one who stays is recorded where the row
    // of the other stands in the list of the room, while the other
    // leaves: the row fades and its place closes.
    join_room(&a)?;
    calm(&b);
    a.settle();
    let place = other_row(&a.layout()?);
    let (x, y) = b.reach("leave-button")?.rect.center();
    if let Some(place) = place {
        a.record(&Area::Rect(place), 90)?;
    }
    b.click_at(x, y)?;
    let out = b.wait_state("the member to be out of the room", NETWORK, |state| {
        !truthy(state.at("me.room"))
    });
    world
        .report
        .check("\"Leave\" leaves the room", out.is_ok(), "");
    let seen = a.wait_state("the owner to be alone in the room", NETWORK, |state| {
        room_members(state).len() == 1
    });
    let step = "the row of a member who leaves goes from the list of the room animated";
    if place.is_some() {
        let motion = a.sheet(
            "member-row-leaves",
            Duration::from_millis(260),
            LONGEST_MOTION * 5,
        )?;
        screen::expect_animated(world, step, &motion);
    } else {
        world.report.skip(
            step,
            "the row of the other member was not found in the list of the room: it is looked for \
             beside #own-room-row",
        );
    }
    world.report.check(
        "the one who stays sees the other leave",
        seen.is_ok(),
        format!("the room lists {} members", room_members(&a.state()?).len()),
    );
    leave_room(&a)?;
    Ok(())
}

/// Where the row of the other member stands in the list of the room at
/// the left, in a room of two. The place of the user's own row
/// (`own-room-row`) is one of the places of the block of the room, and
/// the place beside it is the other's.
fn other_row(layout: &Layout) -> Option<Rect> {
    let own = layout.by_id("own-room-row")?;
    let own_place = layout.parent(own)?;
    let block = layout.parent(own_place)?;
    let other = layout.children(block).find(|place| {
        place.index != own_place.index
            && place.id.is_none()
            && place.tag == own_place.tag
            && place.rect.area() > 16.0
    })?;
    let seen = layout.visible_part(other);
    (seen.area() > 16.0).then_some(seen)
}

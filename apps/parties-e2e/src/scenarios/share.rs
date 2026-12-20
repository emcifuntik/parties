//! Sharing a screen: the menu, the picker, the stream on both sides, the
//! stream on the whole screen and in a window of its own, the camera
//! menu.
//!
//! The clients run with `--video none`: what they share is a test
//! pattern that moves, and no screen of the machine is captured.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::client::{Area, Client, NETWORK, Res, SOON};
use crate::known;
use crate::press::{self, truthy};
use crate::report::Outcome;
use crate::screen::{self, Screen};
use crate::world::World;

use super::voice::{join_room, leave_room, user_of};
use super::{calm, members};

/// Opens the menu of the "Stream" button.
fn stream_menu(client: &Client) -> Res<()> {
    calm(client);
    client.click("stream-button")?;
    client.wait_id("stream-menu")?;
    Ok(())
}

/// Opens the picker of what to share.
fn open_picker(client: &Client) -> Res<()> {
    if truthy(client.state()?.at("share")) {
        return Ok(());
    }
    join_room(client)?;
    stream_menu(client)?;
    client.click("stream-screen")?;
    client.wait_state("the share picker", SOON, |state| truthy(state.at("share")))?;
    Ok(())
}

/// Starts a share of the test screen, unless one runs.
fn start_share(client: &Client) -> Res<()> {
    if client.state()?.at("me.streams.screen") == true {
        return Ok(());
    }
    open_picker(client)?;
    client.click("share-start")?;
    client.wait_state("the share to run", NETWORK, |state| {
        state.at("me.streams.screen") == true
    })?;
    Ok(())
}

/// Ends the share of the screen when one runs.
fn stop_share(client: &Client) -> Res<()> {
    calm(client);
    if client.state()?.at("me.streams.screen") != true {
        return Ok(());
    }
    stream_menu(client)?;
    client.click("stream-screen")?;
    client.wait_state("the share to end", NETWORK, |state| {
        state.at("me.streams.screen") == false
    })?;
    Ok(())
}

/// Opens the stream of `owner` in the stream view of `viewer`.
fn watch(viewer: &Client, owner: u64) -> Res<()> {
    if truthy(viewer.state()?.at("stream_view")) {
        return Ok(());
    }
    join_room(viewer)?;
    let button = format!("stage-stream-{owner}-watch");
    viewer.wait_layout("the tile of the stream", NETWORK, |layout| {
        layout.has(&button)
    })?;
    viewer.click(&button)?;
    viewer.wait_state("the stream view", NETWORK, |state| {
        truthy(state.at("stream_view"))
    })?;
    viewer.wait_layout("the picture of the stream", NETWORK, |layout| {
        layout.has(&format!("stream-live-{owner}-screen"))
    })?;
    Ok(())
}

/// How a stream moved while it was looked at.
struct Smoothness {
    /// Different pictures a second.
    pictures: f64,
    /// Looks a second: more pictures than this cannot be told.
    looks: f64,
}

/// Looks at a small part of the picture of a stream as often as a
/// screenshot can be taken, for about two seconds, and counts how often
/// it was another picture. The frames of a stream are not frames the
/// window presents by itself, so a recording does not see them.
fn smoothness(client: &Client, element: &str) -> Res<Smoothness> {
    let layout = client.layout()?;
    let node = layout
        .by_id(element)
        .ok_or_else(|| format!("[{}] there is no #{element}", client.name))?;
    // The middle of the picture: small, so that a look is quick.
    let side = (node.rect.w.min(node.rect.h) * 0.3).clamp(32.0, 200.0);
    let (x, y) = node.rect.center();
    let part = crate::tree::Rect::new(x - side / 2.0, y - side / 2.0, side, side);
    let started = std::time::Instant::now();
    let mut last = client.picture_of(part)?;
    let (mut looks, mut changes) = (0_u32, 0_u32);
    while started.elapsed() < Duration::from_millis(2000) {
        let now = client.picture_of(part)?;
        looks += 1;
        if now != last {
            changes += 1;
            last = now;
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    Ok(Smoothness {
        pictures: f64::from(changes) / seconds,
        looks: f64::from(looks) / seconds,
    })
}

fn both_in_room(world: &mut World) -> Res<(Arc<Client>, Arc<Client>)> {
    let (a, b) = members(world)?;
    join_room(&a)?;
    join_room(&b)?;
    Ok((a, b))
}

pub fn share(world: &mut World) -> Res<()> {
    let (a, b) = both_in_room(world)?;
    stop_share(&a)?;
    let a_user = user_of(&a)?;

    // The menu of the "Stream" button.
    let menu = press::press(&a, "stream-button", "stream-menu-opens", &Area::Window)?;
    world.report.check(
        "\"Stream\" opens its menu",
        truthy(menu.after.at("open_menu")) && menu.layout.has("stream-menu"),
        menu.layout.text_in("stream-menu"),
    );
    screen::expect_animated(
        world,
        "the stream menu comes in animated",
        &menu.motion,
        Some(known::OTHER_MOTION),
    );

    // Music.
    if menu.layout.has("stream-music") {
        let music = press::press(&a, "stream-music", "stream-music", &Area::Window)?;
        let started = music.after.at("me.streams.music") == true
            || truthy(music.after.at("share"))
            || music.changed.iter().any(|field| field == "toasts");
        world.report.add(
            "\"Music\" of the stream menu starts a music share, or says why not",
            if started {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            music.effect(),
            Some(known::MUSIC_SHARE),
            std::slice::from_ref(&music.motion.sheet),
        );
        calm(&a);
        if a.state()?.at("me.streams.music") == true {
            stream_menu(&a)?;
            a.click("stream-music")?;
        }
    } else {
        world
            .report
            .fail("the stream menu offers music", "there is no #stream-music");
    }
    calm(&a);

    // The picker.
    stream_menu(&a)?;
    let picker = press::press(&a, "stream-screen", "share-picker-opens", &Area::Window)?;
    world.report.check(
        "\"Screen\" opens the picker of what to share",
        truthy(picker.after.at("share")),
        picker.effect(),
    );
    screen::expect_animated(
        world,
        "the share picker comes in animated",
        &picker.motion,
        Some(known::OTHER_MOTION),
    );
    // Only the tab of screens is pictured: the tab of windows may list
    // what else runs on this machine.
    let shot = a.shot_or_none("share-picker");
    screen::audit_overlay(world, &a, "the share picker")?;
    let sources = picker
        .after
        .at("share.sources")
        .as_array()
        .cloned()
        .unwrap_or_default();
    let with_preview = sources
        .iter()
        .filter(|source| !source["preview"].is_null())
        .count();
    world.report.add(
        "every source of the share picker has a preview",
        if !sources.is_empty() && with_preview == sources.len() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!("{with_preview} of {} sources have a picture", sources.len()),
        Some(known::SHARE_PREVIEWS),
        &shot,
    );
    for tab in ["share-tab-windows", "share-tab-screens"] {
        let pressed = press::press(
            &a,
            tab,
            tab,
            &Area::Element {
                id: "share-tabs".to_owned(),
                margin: 4.0,
            },
        )?;
        world.report.check(
            &format!("the tab #{tab} of the picker can be chosen"),
            pressed
                .layout
                .by_id(tab)
                .is_some_and(|node| node.has_class("current")),
            pressed.effect(),
        );
        screen::discard(&pressed.motion);
    }
    screen::audit_controls(
        world,
        &a,
        &Screen {
            name: "share picker",
            root: Some("share-dialog"),
            // Chosen above and below; the tab of windows is not pictured.
            // A refresh of a list of one test source that stays as it is
            // shows nothing, with or without a fault.
            skip: &[
                "share-start",
                "share-cancel",
                "share-tab-*",
                "share-source-*",
                "share-refresh",
            ],
            ..Screen::default()
        },
        &open_picker,
    )?;
    open_picker(&a)?;
    a.click("share-cancel")?;
    world.report.check(
        "\"Cancel\" closes the picker and shares nothing",
        !truthy(a.state()?.at("share")) && a.state()?.at("me.streams.screen") == false,
        "",
    );

    // The share itself.
    start_share(&a)?;
    world.report.pass("\"Share\" starts the share", "");
    let own = format!("stream-live-{a_user}-screen");
    let own_tile = a.wait_layout("the own preview of the share", NETWORK, |layout| {
        layout.has(&own)
    });
    world.report.add(
        "who shares sees a preview of what they share",
        if own_tile.is_ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        "",
        None,
        &a.shot_or_none("own-preview"),
    );
    watch(&b, a_user)?;
    world.report.add(
        "the other member watches the stream",
        Outcome::Pass,
        format!(
            "the stream view says {}",
            b.state()?.at("stream_view.stats")
        ),
        None,
        &b.shot_or_none("stream-view"),
    );
    let watching = a
        .wait_layout("the count of who watches", NETWORK, |layout| {
            layout
                .text_in(&format!("stage-stream-{a_user}-watching"))
                .starts_with('1')
        })
        .is_ok();
    world.report.check(
        "who shares is told that one member watches",
        watching,
        a.layout()?
            .text_in(&format!("stage-stream-{a_user}-watching")),
    );

    // How smooth each side is.
    std::thread::sleep(Duration::from_millis(1200));
    let remote = smoothness(&b, &own)?;
    world.report.add(
        "the watched stream moves",
        if remote.pictures >= 8.0 {
            Outcome::Pass
        } else {
            Outcome::Fail
        },
        format!(
            "{:.1} different pictures a second, at {:.1} looks a second",
            remote.pictures, remote.looks
        ),
        None,
        &b.shot_or_none("stream-watched"),
    );
    if own_tile.is_ok() {
        let mine = smoothness(&a, &own)?;
        world.report.add(
            "the own preview of a share is as smooth as what the others see",
            if mine.pictures >= remote.pictures * 0.7 && mine.pictures >= 8.0 {
                Outcome::Pass
            } else {
                Outcome::Fail
            },
            format!(
                "the own preview shows {:.1} different pictures a second (at {:.1} looks a second), the watching \
                 side {:.1} (at {:.1}); above the rate of the looks the two cannot be told apart",
                mine.pictures, mine.looks, remote.pictures, remote.looks
            ),
            Some(known::OWN_PREVIEW),
            &a.shot_or_none("stream-own-preview"),
        );
    }

    world.report.skip(
        "the own preview of a captured screen is as smooth as what the others see",
        "a client under test shares a test pattern (--video none), whose preview comes another way than that of \
         a captured screen: the choppy preview of a real capture is not seen here",
    );

    // The controls of the stream view.
    screen::audit_layouts(
        world,
        &b,
        &Screen {
            name: "stream view",
            ..Screen::default()
        },
    )?;
    let has_sound = b.state()?.at("stream_view.has_sound") == true;
    if has_sound {
        let muted = press::press(&b, "stream-mute", "stream-mute", &Area::Window)?;
        world.report.check(
            "the stream can be muted",
            muted.after.at("stream_view.muted") == true,
            muted.effect(),
        );
        screen::discard(&muted.motion);
        b.click("stream-mute")?;
    } else {
        world.report.skip(
            "the sound of a stream: mute and volume",
            "the test share of a client without audio (--audio none) carries no sound",
        );
    }
    let watching_stream = |client: &Client| -> Res<()> { watch(client, a_user) };
    screen::audit_controls(
        world,
        &b,
        &Screen {
            name: "stream view",
            root: Some("stream-view"),
            // The next scenario opens these; the sound row is inert
            // without sound.
            skip: &[
                "stream-pop-out",
                "stream-fullscreen",
                "stream-mute",
                "stream-volume",
            ],
            inert: &["stream-sound"],
            ..Screen::default()
        },
        &watching_stream,
    )?;
    // Back to the room's stage without leaving the room: by Escape, or
    // by a control of the stream view that says so.
    watch(&b, a_user)?;
    b.escape()?;
    let mut closed = b
        .wait_state(
            "the stream view to close",
            Duration::from_millis(1500),
            |state| !truthy(state.at("stream_view")),
        )
        .is_ok();
    let mut ways = Vec::new();
    if !closed {
        let layout = b.layout()?;
        let buttons = b.buttons()?;
        if let Some(view) = layout.by_id("stream-view") {
            ways = layout
                .descendants(view)
                .filter_map(|node| node.id.clone())
                .filter(|id| buttons.contains(id))
                .filter(|id| {
                    ["close", "back", "stop", "leave", "return"]
                        .iter()
                        .any(|word| id.contains(word))
                })
                .collect();
        }
        for id in &ways {
            b.click(id)?;
            if b.wait_state(
                "the stream view to close",
                Duration::from_millis(1500),
                |state| !truthy(state.at("stream_view")),
            )
            .is_ok()
            {
                closed = true;
                break;
            }
        }
    }
    world.report.add(
        "a watched stream can be left again without leaving the room",
        if closed { Outcome::Pass } else { Outcome::Fail },
        if closed {
            String::new()
        } else {
            format!(
                "Escape does not close the stream view, and none of its controls does ({ways:?} were tried): the \
                 stage of the room comes back only when the share ends or the room is left"
            )
        },
        None,
        &b.shot_or_none("stream-view-stays"),
    );

    // The end of the share.
    stop_share(&a)?;
    let gone = b
        .wait_layout("the tile of the stream to go", NETWORK, |layout| {
            !layout.has(&format!("stage-stream-{a_user}"))
        })
        .is_ok();
    world.report.check(
        "when the share ends, its tile goes at the other side",
        gone,
        "",
    );
    Ok(())
}

pub fn stream_windows(world: &mut World) -> Res<()> {
    let (a, b) = both_in_room(world)?;
    let a_user = user_of(&a)?;
    start_share(&a)?;
    watch(&b, a_user)?;

    // A window of its own.
    let popped = press::press(&b, "stream-pop-out", "stream-pop-out", &Area::Window)?;
    let out = b
        .wait_state("the stream to be popped out", SOON, |state| {
            state.at("stream_view.popped_out") == true
        })
        .is_ok();
    world
        .report
        .check("the stream can be popped out", out, popped.effect());
    screen::discard(&popped.motion);
    if out {
        std::thread::sleep(Duration::from_millis(600));
        let windows = b.windows()?;
        let other = windows
            .iter()
            .find(|window| window["id"] != "main")
            .cloned();
        world.report.check(
            "a popped-out stream has a window of its own",
            other.is_some(),
            format!("the client has {} windows", windows.len()),
        );
        if let Some(other) = other {
            let id = other["id"].as_str().unwrap_or_default().to_owned();
            let state = b.state()?;
            world.report.check(
                "the window of the stream does not take the focus",
                other["focused"] == false && state.system["window"]["in_front"] == false,
                format!("focused: {}", other["focused"]),
            );
            match b.call("lurq_screenshot", json!({ "window": id })) {
                Ok(answer) if answer.image.is_some() => {
                    let path = world.report.dir().join("shots").join("pop-out-window.png");
                    std::fs::write(&path, answer.image.unwrap_or_default())?;
                    world.report.add(
                        "the popped-out window draws the stream",
                        Outcome::Pass,
                        "",
                        None,
                        &[path],
                    );
                }
                Ok(_) | Err(_) => world.report.fail(
                    "the popped-out window draws the stream",
                    "no picture of the window could be taken",
                ),
            }
            world.report.check(
                "the main window says where the stream went",
                b.layout()?.has("stream-popped-out"),
                b.layout()?.text_in("stream-popped-out"),
            );
            let _ = b.call(
                "lurq_interact",
                json!({ "action": "request_close", "window": id }),
            );
            let back = b
                .wait_state("the stream to come back", SOON, |state| {
                    state.at("stream_view.popped_out") != true
                })
                .is_ok();
            world
                .report
                .check("closing its window brings the stream back", back, "");
            if !back {
                let _ = b.click_if_there("stream-pop-out");
            }
        }
    }

    // The whole screen.
    watch(&b, a_user)?;
    world.report.check_known(
        "a stream on the whole screen has a cursor parking slot",
        b.layout()?
            .nodes
            .iter()
            .any(|node| node.id.as_deref().is_some_and(|id| id.contains("parking"))),
        "no element of the stream view is named for it",
        Some(known::PARKING_SLOT),
        &[],
    );
    // A window that fills a screen does so on the monitor it is on: it
    // is moved to the one beside the main monitor first.
    let Some((x, y)) = world.side_place(&b) else {
        world.report.skip(
            "a stream on the whole screen",
            "no monitor lies to the left of the main one: the window would fill the screen the person at this \
             machine works on",
        );
        return finish(&a, &b);
    };
    b.move_window(x, y)?;
    let full = press::press(&b, "stream-fullscreen", "stream-fullscreen", &Area::Window)?;
    std::thread::sleep(Duration::from_millis(500));
    let state = b.state()?;
    if let Some(wrong) = b.strayed()? {
        // Not where it may be: back at once.
        b.escape()?;
        b.go_home()?;
        world.report.fail(
            "a stream on the whole screen stays off the main monitor",
            format!("it was put back at once: {wrong}"),
        );
        return finish(&a, &b);
    }
    world.report.check(
        "the stream fills a screen",
        state.at("stream_view.fullscreen") == true && b.main_window()?["full_screen"] == true,
        full.effect(),
    );
    screen::discard(&full.motion);
    // The bar leaves when the pointer rests, and it should fade.
    let layout = b.layout()?;
    if let Some(bar) = layout.by_id("stream-bar") {
        let (x, y) = (layout.width * 0.5, layout.height * 0.4);
        b.hover_at(x, y)?;
        b.hover_at(x + 6.0, y + 6.0)?;
        b.record(&Area::Rect(bar.rect), 200)?;
        let hide = b.sheet(
            "fullscreen-bar-hides",
            Duration::from_millis(5000),
            Duration::from_millis(7000),
        )?;
        let hidden = !b.layout()?.has("stream-bar")
            || b.layout()?
                .by_id("stream-bar")
                .is_some_and(|bar| bar.has_class("hidden"))
            || hide.changed_the_picture();
        world.report.check(
            "the bar of a stream on the whole screen leaves when the pointer rests",
            hidden,
            hide.summary(),
        );
        if hidden {
            screen::expect_animated(
                world,
                "the bar of a stream on the whole screen fades out",
                &hide,
                Some(known::FULLSCREEN_FADE),
            );
        }
    } else {
        world.report.fail(
            "a stream on the whole screen has its bar",
            "there is no #stream-bar",
        );
    }
    b.escape()?;
    let normal = b
        .wait_state("the stream to leave the whole screen", SOON, |state| {
            state.at("stream_view.fullscreen") != true
        })
        .is_ok();
    world
        .report
        .check("Escape leaves the whole screen", normal, "");
    b.go_home()?;
    finish(&a, &b)
}

/// Ends what the stream scenarios started.
fn finish(a: &Client, b: &Client) -> Res<()> {
    calm(b);
    stop_share(a)?;
    leave_room(b)?;
    leave_room(a)?;
    Ok(())
}

/// Opens the camera menu, unless it is open.
fn open_camera_menu(client: &Client) -> Res<()> {
    if truthy(client.state()?.at("camera_menu")) {
        return Ok(());
    }
    join_room(client)?;
    stream_menu(client)?;
    client.click("stream-camera")?;
    client.wait_state("the camera menu", SOON, |state| {
        truthy(state.at("camera_menu"))
    })?;
    Ok(())
}

/// Turns the camera of the test pattern on, looks at it from the other
/// side and turns it off again.
fn camera_on_and_off(world: &World, a: &Client, b: &Client) -> Res<()> {
    let me = user_of(a)?;
    join_room(b)?;
    open_camera_menu(a)?;
    let started = press::press(a, "camera-start", "camera-start", &Area::Window)?;
    screen::discard(&started.motion);
    let on = a
        .wait_state("the camera to run", NETWORK, |state| {
            state.at("me.streams.camera") == true
        })
        .is_ok();
    world.report.add(
        "\"Start camera\" turns the camera on",
        if on { Outcome::Pass } else { Outcome::Fail },
        started.effect(),
        None,
        &a.shot_or_none("camera-on"),
    );
    if !on {
        calm(a);
        return Ok(());
    }
    let tile = format!("stage-stream-{me}");
    for (client, who) in [
        (a, "the one whose camera it is"),
        (b, "the other member of the room"),
    ] {
        let seen = client
            .wait_layout("the tile of the camera", NETWORK, |layout| {
                layout.has(&tile)
            })
            .is_ok();
        world.report.add(
            &format!("{who} sees the camera on the stage"),
            if seen { Outcome::Pass } else { Outcome::Fail },
            if seen {
                String::new()
            } else {
                format!("the stage has no #{tile}")
            },
            None,
            &client.shot_or_none("camera-on-stage"),
        );
    }
    // Off again, the way it went on: "Camera" of the stream menu.
    stream_menu(a)?;
    a.click("stream-camera")?;
    let off = a
        .wait_state("the camera to end", NETWORK, |state| {
            state.at("me.streams.camera") == false
        })
        .is_ok();
    world.report.add(
        "\"Camera\" of the stream menu turns a running camera off",
        if off { Outcome::Pass } else { Outcome::Fail },
        if off {
            String::new()
        } else {
            format!(
                "the camera still runs; the camera menu is {}",
                if truthy(a.state()?.at("camera_menu")) {
                    "open"
                } else {
                    "not open"
                }
            )
        },
        None,
        &a.shot_or_none("camera-off"),
    );
    calm(a);
    if off {
        let gone = b
            .wait_layout("the tile of the camera to go", NETWORK, |layout| {
                !layout.has(&tile)
            })
            .is_ok();
        world.report.check(
            "the camera leaves the stage of the other member when it is turned off",
            gone,
            "",
        );
    }
    leave_room(b)?;
    Ok(())
}

pub fn camera(world: &mut World) -> Res<()> {
    let (a, b) = members(world)?;
    join_room(&a)?;
    stream_menu(&a)?;
    let opened = press::press(&a, "stream-camera", "camera-menu-opens", &Area::Window)?;
    let open =
        truthy(opened.after.at("camera_menu")) || opened.after.at("me.streams.camera") == true;
    world.report.add(
        "\"Camera\" of the stream menu opens the camera menu",
        if open { Outcome::Pass } else { Outcome::Fail },
        opened.effect(),
        Some(known::CAMERA_LIST),
        std::slice::from_ref(&opened.motion.sheet),
    );
    if truthy(opened.after.at("camera_menu")) {
        screen::expect_animated(
            world,
            "the camera menu comes in animated",
            &opened.motion,
            Some(known::OTHER_MOTION),
        );
        screen::audit_overlay(world, &a, "the camera menu")?;
        let cameras = opened
            .layout
            .with_prefix("camera-")
            .iter()
            .filter(|node| {
                node.id
                    .as_deref()
                    .is_some_and(|id| id["camera-".len()..].chars().all(|c| c.is_ascii_digit()))
            })
            .count();
        if cameras == 0 {
            world.report.skip(
                "a camera is chosen and shown",
                "a client without video (--video none) has no camera; the menu says so",
            );
        }
        // Its lists and what else it holds. "Refresh" of a list of one
        // test camera that stays as it is shows nothing, with or
        // without a fault; the two buttons are pressed below.
        screen::audit_controls(
            world,
            &a,
            &Screen {
                name: "camera menu",
                root: Some("camera-menu"),
                skip: &["camera-start", "camera-cancel", "camera-refresh"],
                ..Screen::default()
            },
            &open_camera_menu,
        )?;
        open_camera_menu(&a)?;
        a.escape()?;
        world.report.check(
            "Escape closes the camera menu",
            !truthy(a.state()?.at("camera_menu")),
            "",
        );
        open_camera_menu(&a)?;
        let cancelled = press::press(&a, "camera-cancel", "camera-cancel", &Area::Window)?;
        world.report.check(
            "\"Cancel\" closes the camera menu",
            !truthy(cancelled.after.at("camera_menu")),
            cancelled.effect(),
        );
        screen::discard(&cancelled.motion);
        if cameras > 0 {
            camera_on_and_off(world, &a, &b)?;
        }
    }
    calm(&a);
    leave_room(&a)?;
    Ok(())
}
